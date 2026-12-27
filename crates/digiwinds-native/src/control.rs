//! The WebSocket control server: several clients observe and change the same sessions. The same
//! port serves the web app to a browser (see [`crate::web`]).
//!
//! Every client has its own thread. A session is locked only to read or change it, never while
//! sending, so a client that reads slowly delays nobody and is dropped. Changes go through the
//! session like the console's do. A client may name the revision it saw, and is refused if the
//! sound has changed since.
//!
//! This machine can connect, and pages only from this machine. Changing anything also takes the
//! token kept in the user's configuration directory, unless the server was opened. A server that
//! listens on the network takes clients from the user's own networks too; they must show the
//! token before they are told anything, and their numbers are limited apart from the local ones.
//! One network can be trusted: a box that runs a wireless network of its own has let in, with that
//! network's password, whoever is on it.
//!
//! The messages are those of [`digiwinds_app::protocol`], plus `auth` with `token`. A command
//! with a `requestId` is answered with an `ack`, after the state it led to.

use std::net::{IpAddr, TcpListener, TcpStream};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use digiwinds_app::protocol::{self, Projection, Shared, Signals};
use serde_json::{json, Value};
use tungstenite::handshake::server::{ErrorResponse, Request, Response};
use tungstenite::protocol::WebSocketConfig;
use tungstenite::{Message, WebSocket};

use crate::web::{self, Assets};
use crate::{lan, say};

const STATUS_EVERY: Duration = Duration::from_millis(200);
/// A client that does not take what it is sent for this long is dropped.
const SEND_TIMEOUT: Duration = Duration::from_secs(2);
/// A client from the network that has not shown the token by then is dropped.
const AUTH_TIMEOUT: Duration = Duration::from_secs(5);
/// From this machine, and as many from the network.
const MAX_CLIENTS: usize = 8;
/// Clients and page requests together, likewise.
const MAX_CONNECTIONS: usize = 40;
/// Longest request head read.
const MAX_HEAD: usize = 8 << 10;

/// What the clients see and control.
pub trait Host: Send + Sync {
    /// One per part. Their number may change.
    fn sessions(&self) -> Vec<Shared>;
    /// Its own signals, such as `meters`. Asked for every client, so it must not reset anything.
    fn signals(&self) -> Signals;
    /// Handles a command of its own; `None` leaves it to the parts.
    fn command(&self, msg: &Value) -> Option<Result<Value, String>>;
}

pub struct Server {
    pub host: Arc<dyn Host>,
    /// What a client must present before changing anything, and from the network before anything.
    pub token: String,
    /// Local clients need no token.
    pub open: bool,
    /// The port, if it listens on the network.
    pub lan: Option<u16>,
    /// Clients on this network need no token.
    pub trusted: Option<lan::Network>,
    /// The web app to serve.
    pub app: Assets,
}

/// Reads the token, or makes one: 128 random bits, readable by the user only.
pub fn load_token(path: &Path) -> std::io::Result<String> {
    if let Ok(token) = std::fs::read_to_string(path) {
        let token = token.trim();
        if token.len() >= 32 {
            return Ok(token.into());
        }
    }
    let mut bytes = [0u8; 16];
    getrandom::getrandom(&mut bytes).map_err(|e| std::io::Error::other(e.to_string()))?;
    let token: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    std::io::Write::write_all(&mut options.open(path)?, format!("{token}\n").as_bytes())?;
    Ok(token)
}

/// Pages served from this machine may connect. To a client from the network, that is a page from
/// the very address it connects to; the token still has to follow.
fn known_origin(origin: &str, host: Option<&str>, local: bool) -> bool {
    let rest = origin.strip_prefix("http://").or_else(|| origin.strip_prefix("https://")).unwrap_or("");
    let name = rest.split(['/', ':']).next().unwrap_or("");
    matches!(name, "localhost" | "127.0.0.1") || rest.starts_with("[::1]") || !local && host == Some(rest)
}

/// Whether a request was made to this machine by its address or a name that only a local network
/// gives out. Any other name could be one that a page on the internet points here.
fn local_name(host: Option<&str>) -> bool {
    let host = host.unwrap_or("");
    let name = host.rsplit_once(':').map_or(host, |(name, _)| name);
    name.parse::<std::net::Ipv4Addr>().is_ok() || name.ends_with(".local") || !name.is_empty() && !name.contains('.')
}

impl Server {
    /// One command of a client, and what to answer. `open`: this client needs no token.
    fn handle(&self, text: &str, open: bool, authorized: &mut bool) -> Option<Value> {
        let msg: Value = match serde_json::from_str(text) {
            Ok(msg) => msg,
            Err(e) => return Some(json!({ "type": "error", "message": format!("bad json: {e}") })),
        };
        let mut reply = match self.act(&msg, open, authorized) {
            Ok(_) if msg["requestId"].is_null() => return None,
            Ok(Value::Null) => json!({ "type": "ack" }),
            Ok(value) => json!({ "type": "ack", "value": value }),
            Err(message) => json!({ "type": "error", "message": message }),
        };
        if !msg["requestId"].is_null() {
            reply["requestId"] = msg["requestId"].clone();
        }
        Some(reply)
    }

    fn act(&self, msg: &Value, open: bool, authorized: &mut bool) -> Result<Value, String> {
        if msg["type"] == "auth" {
            // Compared in full whatever differs, so timing tells nothing.
            let given = msg["token"].as_str().unwrap_or("").as_bytes();
            let right = !given.is_empty()
                && given.len() == self.token.len()
                && given.iter().zip(self.token.bytes()).fold(0, |d, (a, b)| d | (a ^ b)) == 0;
            *authorized = right || open;
            return if *authorized { Ok(Value::Null) } else { Err("wrong token".into()) };
        }
        if !*authorized && !open {
            return Err("not authorized: send auth with the token from the control-token file first".into());
        }
        // Carries the token, so it is an answer to the one who asks and no signal.
        if msg["type"] == "network.links" {
            return Ok(self.lan.map_or(Value::Null, |port| lan::describe(port, &self.token)));
        }
        self.host.command(msg).unwrap_or_else(|| protocol::apply(&self.host.sessions(), msg))
    }

    /// Accepts connections until the listener fails.
    pub fn serve(self: Arc<Self>, listener: TcpListener) {
        // The network's first, then this machine's: one cannot take the other's places.
        let connections: [Arc<AtomicUsize>; 2] = Default::default();
        let clients: [Arc<AtomicUsize>; 2] = Default::default();
        for stream in listener.incoming() {
            let Ok(stream) = stream else { continue };
            let Ok(peer) = stream.peer_addr().map(|a| a.ip().to_canonical()) else { continue };
            if !lan::is_near(peer) {
                continue;
            }
            let from = usize::from(peer.is_loopback());
            let Some(connection) = Slot::take(&connections[from], MAX_CONNECTIONS) else { continue };
            let (server, clients) = (self.clone(), clients[from].clone());
            std::thread::spawn(move || {
                server.connection(stream, peer, &clients);
                drop(connection);
            });
        }
    }

    /// A WebSocket client, or one request for a file of the app.
    fn connection(&self, stream: TcpStream, peer: IpAddr, clients: &Arc<AtomicUsize>) {
        stream.set_nodelay(true).ok();
        if stream.set_read_timeout(Some(SEND_TIMEOUT)).is_err() || stream.set_write_timeout(Some(SEND_TIMEOUT)).is_err()
        {
            return;
        }
        // A browser opens connections it may never use: silence is not worth a line in the log.
        let Some(head) = peek_head(&stream) else { return };
        if !head.to_ascii_lowercase().contains("\r\nupgrade: websocket") {
            web::serve(stream, &head, self.app).ok();
            return;
        }
        let Some(client) = Slot::take(clients, MAX_CLIENTS) else {
            say!("client: refused, {MAX_CLIENTS} are connected");
            return;
        };
        if let Err(e) = self.client(stream, peer) {
            say!("client: {e}");
        }
        drop(client);
    }

    fn client(&self, stream: TcpStream, peer: IpAddr) -> Result<(), String> {
        let local = peer.is_loopback();
        let trusted = !local && self.trusted.is_some_and(|network| network.contains(peer));
        // The handshake's error type is the library's.
        #[allow(clippy::result_large_err)]
        let check_origin = |req: &Request, resp: Response| -> Result<Response, ErrorResponse> {
            let header = |name: &str| req.headers().get(name).map(|value| value.to_str().unwrap_or(""));
            match header("origin") {
                Some(origin)
                    if !known_origin(origin, header("host"), local) || trusted && !local_name(header("host")) =>
                {
                    let mut deny = ErrorResponse::new(Some("origin not allowed".into()));
                    *deny.status_mut() = tungstenite::http::StatusCode::FORBIDDEN;
                    Err(deny)
                }
                _ => Ok(resp),
            }
        };
        let config = WebSocketConfig {
            max_message_size: Some(64 << 10),
            max_frame_size: Some(64 << 10),
            ..WebSocketConfig::default()
        };
        let mut ws =
            tungstenite::accept_hdr_with_config(stream, check_origin, Some(config)).map_err(|e| e.to_string())?;
        ws.get_ref().set_read_timeout(Some(STATUS_EVERY)).map_err(|e| e.to_string())?;
        let open = local && self.open || trusted;
        let mut authorized = trusted;
        let mut told = Projection::default();
        let mut last_status: Option<Instant> = None;
        let started = Instant::now();
        loop {
            let waited_for = !local && !authorized;
            match ws.read() {
                Ok(Message::Text(text)) => {
                    // A refused request is reported, not fatal.
                    if let Some(reply) = self.handle(&text, open, &mut authorized) {
                        // State first: whoever gets the reply already has what the command did.
                        if waited_for && authorized {
                            say!("client: {peer} may control this dw-sound");
                        }
                        if reply["type"] == "ack" {
                            if let Some(state) = told.update(&self.host.sessions(), self.host.signals()) {
                                send(&mut ws, &state)?;
                            }
                        }
                        send(&mut ws, &reply)?;
                    }
                }
                Ok(Message::Close(_)) => return Ok(()),
                Ok(_) => {}
                Err(tungstenite::Error::Io(e))
                    if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {}
                Err(tungstenite::Error::ConnectionClosed | tungstenite::Error::AlreadyClosed) => return Ok(()),
                Err(e) => return Err(e.to_string()),
            }
            if !local && !authorized {
                if started.elapsed() > AUTH_TIMEOUT {
                    return Err(format!("{peer} showed no token"));
                }
            } else if last_status.is_none_or(|t| t.elapsed() >= STATUS_EVERY) {
                last_status = Some(Instant::now());
                if let Some(state) = told.update(&self.host.sessions(), self.host.signals()) {
                    send(&mut ws, &state)?;
                }
            }
        }
    }
}

/// One of a limited number of places, given back when dropped.
struct Slot(Arc<AtomicUsize>);

impl Slot {
    fn take(taken: &Arc<AtomicUsize>, limit: usize) -> Option<Slot> {
        if taken.fetch_add(1, Ordering::AcqRel) >= limit {
            taken.fetch_sub(1, Ordering::AcqRel);
            return None;
        }
        Some(Slot(taken.clone()))
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

/// The request's head, left on the stream for whoever handles it.
fn peek_head(stream: &TcpStream) -> Option<String> {
    let mut buffer = vec![0; MAX_HEAD];
    let started = Instant::now();
    loop {
        let n = stream.peek(&mut buffer).ok().filter(|&n| n > 0)?;
        if let Some(end) = buffer[..n].windows(4).position(|w| w == b"\r\n\r\n") {
            return String::from_utf8(buffer[..end + 4].to_vec()).ok();
        }
        if n == buffer.len() || started.elapsed() > SEND_TIMEOUT {
            return None;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn send(ws: &mut WebSocket<TcpStream>, value: &Value) -> Result<(), String> {
    ws.send(Message::Text(value.to_string())).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use digiwinds_app::library::Library;
    use digiwinds_app::session::{Session, Setup};
    use digiwinds_core::EngineKind;
    use std::sync::Mutex;
    use tungstenite::stream::MaybeTlsStream;

    use super::*;

    const TOKEN: &str = "0123456789abcdef0123456789abcdef";
    const APP: Assets = &[("index.html", b"<title>app</title>")];

    fn server(token: Option<&str>) -> (Arc<Server>, digiwinds_app::stage::Stage) {
        let setup = Setup { engine: EngineKind::Spectral, instrument: "flute".into(), ..Setup::default() };
        let (session, stage, _) = Session::new(Library::factory(), setup, 48_000.0);
        let host = Arc::new(Desk(Arc::new(Mutex::new(session))));
        let (open, token) = (token.is_none(), token.unwrap_or(TOKEN).to_string());
        (Arc::new(Server { host, token, open, lan: None, trusted: None, app: APP }), stage)
    }

    struct Desk(Shared);

    impl Host for Desk {
        fn sessions(&self) -> Vec<Shared> {
            vec![self.0.clone()]
        }

        fn signals(&self) -> Signals {
            vec![("meters".into(), json!({ "sampleRate": 48_000 }))]
        }

        fn command(&self, msg: &Value) -> Option<Result<Value, String>> {
            (msg["type"] == "host").then(|| Ok(json!("own")))
        }
    }

    type Client = WebSocket<MaybeTlsStream<TcpStream>>;

    fn connect(address: std::net::SocketAddr) -> Client {
        tungstenite::connect(format!("ws://{address}")).unwrap().0
    }

    /// The next message of the given type.
    fn next(client: &mut Client, kind: &str) -> Value {
        loop {
            let message = client.read().unwrap();
            let Message::Text(text) = message else { continue };
            let value: Value = serde_json::from_str(&text).unwrap();
            if value["type"] == kind {
                return value;
            }
        }
    }

    /// Reads state until the signal is there.
    fn signal(client: &mut Client, name: &str) -> Value {
        loop {
            let state = next(client, "state");
            if let Some(value) = state["signals"].get(name) {
                return value.clone();
            }
        }
    }

    fn ask(client: &mut Client, message: Value, answer: &str) -> Value {
        client.send(Message::Text(message.to_string())).unwrap();
        next(client, answer)
    }

    fn start(server: Arc<Server>) -> std::net::SocketAddr {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        std::thread::spawn(move || server.serve(listener));
        address
    }

    #[test]
    fn two_clients_share_a_session_and_a_stale_change_is_refused() {
        let (server, _stage) = server(Some(TOKEN));
        let address = start(server);
        let (mut first, mut second) = (connect(address), connect(address));
        let seen = signal(&mut second, "part1.sound")["revision"].clone();

        let clarinet = json!({ "type": "instrument", "id": "clarinet", "requestId": 1 });
        assert!(ask(&mut first, clarinet.clone(), "error")["message"].as_str().unwrap().contains("not authorized"));
        ask(&mut first, json!({ "type": "auth", "token": "0".repeat(32) }), "error");
        for client in [&mut first, &mut second] {
            ask(client, json!({ "type": "auth", "token": TOKEN, "requestId": 0 }), "ack");
        }
        assert_eq!(ask(&mut first, clarinet, "ack")["requestId"], 1);

        // The second client hears of it, and still works from what it saw before.
        assert_eq!(signal(&mut second, "part1.sound")["instrument"], "clarinet");
        let stale = json!({ "type": "instrument", "id": "oboe", "revision": seen, "requestId": 2 });
        assert!(ask(&mut second, stale, "error")["message"].as_str().unwrap().contains("meantime"));
        let stale = json!({ "type": "volume", "value": 3, "revision": seen });
        ask(&mut second, stale, "error");
        // What a command did is published before it is acknowledged.
        second.send(Message::Text(json!({ "type": "volume", "value": 41, "requestId": 3 }).to_string())).unwrap();
        assert_eq!(signal(&mut second, "part1.settings")["volume"], 41);
        next(&mut second, "ack");
        ask(&mut second, json!({ "type": "volume", "value": 300 }), "error");
        ask(&mut second, json!({ "type": "dance" }), "error");
        ask(&mut second, json!({ "type": "reset", "part": 2 }), "error");
        assert_eq!(ask(&mut second, json!({ "type": "host", "requestId": 4 }), "ack")["value"], "own");

        // A reconnecting client starts from the current state and has to authorize again.
        drop(first);
        let mut again = connect(address);
        let all = next(&mut again, "state");
        assert_eq!(all["signals"]["part1.sound"]["instrument"], "clarinet");
        assert!(all["signals"]["library"].as_array().unwrap().len() > 30);
        ask(&mut again, json!({ "type": "reset" }), "error");
    }

    #[test]
    fn a_client_that_never_reads_holds_nobody_up() {
        let (server, mut stage) = server(None);
        let address = start(server.clone());
        let mut deaf = connect(address);
        let request = Message::Text(json!({ "type": "dance" }).to_string());
        // Ask for far more answers than the connection buffers and read none of them.
        for _ in 0..200_000 {
            if deaf.send(request.clone()).is_err() {
                break;
            }
        }
        let started = Instant::now();
        let mut other = connect(address);
        for _ in 0..5 {
            ask(&mut other, json!({ "type": "instrument", "id": "oboe", "requestId": 1 }), "ack");
        }
        // Sound goes on: the audio side never takes the session's lock.
        stage.begin_callback();
        let (mut left, mut right) = ([0.0; 64], [0.0; 64]);
        stage.render(&mut left, &mut right);
        assert!(started.elapsed() < SEND_TIMEOUT * 2, "{:?}", started.elapsed());
    }

    #[test]
    fn the_same_port_serves_the_app() {
        use std::io::{Read, Write};
        let (server, _stage) = server(Some(TOKEN));
        let address = start(server);
        // A connection that says nothing holds nobody up.
        let _idle = TcpStream::connect(address).unwrap();
        let mut browser = TcpStream::connect(address).unwrap();
        browser.write_all(b"GET / HTTP/1.1\r\nHost: localhost\r\n\r\n").unwrap();
        let mut page = String::new();
        browser.read_to_string(&mut page).unwrap();
        assert!(page.starts_with("HTTP/1.1 200 OK") && page.ends_with("<title>app</title>"), "{page}");
        assert!(signal(&mut connect(address), "part1.sound")["instrument"] == "flute");
    }

    #[test]
    fn a_token_is_made_once_and_is_private() {
        let dir = std::env::temp_dir().join(format!("digiwinds-token-{}", std::process::id()));
        let path = dir.join("control-token");
        let token = load_token(&path).unwrap();
        assert_eq!(token.len(), 32);
        assert_eq!(load_token(&path).unwrap(), token);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn only_pages_of_this_machine_are_allowed() {
        for (host, local) in [(None, true), (Some("127.0.0.1:7878"), true), (Some("192.168.1.20:7878"), false)] {
            assert!(known_origin("http://localhost:4200", host, local));
            assert!(known_origin("http://127.0.0.1:4200", host, local));
            assert!(known_origin("http://[::1]:4200", host, local));
            assert!(!known_origin("https://evil.example", host, local));
            assert!(!known_origin("http://localhost.evil.example", host, local));
            assert!(!known_origin("null", host, local));
        }
        assert!(known_origin("http://192.168.1.20:7878", Some("192.168.1.20:7878"), false));
        assert!(!known_origin("http://192.168.1.9:7878", Some("192.168.1.20:7878"), false));
        // A name that an attacker points at this machine is no page of it.
        assert!(!known_origin("http://evil.example:7878", Some("evil.example:7878"), true));
    }

    /// Needs an address besides the loopback one; without a network there is nothing to test.
    #[test]
    fn a_client_from_the_network_is_told_nothing_without_the_token() {
        let Some(address) = lan::addresses().first().copied() else { return };
        let (server, _stage) = server(None);
        let Ok(listener) = TcpListener::bind((address, 0)) else { return };
        let at = listener.local_addr().unwrap();
        let mut server = Arc::into_inner(server).unwrap();
        server.lan = Some(at.port());
        std::thread::spawn(move || Arc::new(server).serve(listener));
        let mut client = connect(at);
        // Open to local clients is not open to the network.
        let reset = json!({ "type": "reset", "requestId": 1 });
        client.send(Message::Text(reset.to_string())).unwrap();
        let Message::Text(first) = client.read().unwrap() else { panic!("no text") };
        assert!(first.contains("not authorized"), "{first}");
        client.send(Message::Text(json!({ "type": "auth", "token": "" }).to_string())).unwrap();
        let Message::Text(second) = client.read().unwrap() else { panic!("no text") };
        assert!(second.contains("wrong token"), "{second}");
        client.send(Message::Text(json!({ "type": "auth", "token": TOKEN, "requestId": 2 }).to_string())).unwrap();
        assert_eq!(signal(&mut client, "part1.sound")["instrument"], "flute");
        next(&mut client, "ack");
        let links = ask(&mut client, json!({ "type": "network.links", "requestId": 3 }), "ack")["value"].clone();
        assert!(links[0]["url"].as_str().unwrap().ends_with(TOKEN) && links[0]["code"][0].is_string());
        // One that never shows it is dropped.
        let mut silent = connect(at);
        assert!(silent.read().is_err());
    }

    #[test]
    fn a_trusted_network_needs_no_token() {
        let Some(address) = lan::addresses().first().copied() else { return };
        let (server, _stage) = server(Some(TOKEN));
        let Ok(listener) = TcpListener::bind((address, 0)) else { return };
        let at = listener.local_addr().unwrap();
        let mut server = Arc::into_inner(server).unwrap();
        server.lan = Some(at.port());
        server.trusted = Some(format!("{address}/32").parse().unwrap());
        std::thread::spawn(move || Arc::new(server).serve(listener));
        let mut client = connect(at);
        assert_eq!(signal(&mut client, "part1.sound")["instrument"], "flute");
        // As the web app does when it was opened without a token.
        ask(&mut client, json!({ "type": "auth", "token": "", "requestId": 1 }), "ack");
        ask(&mut client, json!({ "type": "instrument", "id": "oboe", "requestId": 2 }), "ack");
    }

    #[test]
    fn a_name_from_the_internet_is_not_a_local_one() {
        for (host, local) in [
            ("10.77.0.1", true),
            ("10.77.0.1:7878", true),
            ("digiwinds.local", true),
            ("digiwinds", true),
            ("evil.example", false),
            ("evil.example:80", false),
            ("", false),
        ] {
            assert_eq!(local_name(Some(host)), local, "{host}");
        }
    }
}
