//! The web app, served by `dw-sound` on the port of its control WebSocket. The files are part of
//! the program (the `web` feature): nothing is read from disk, so no request can reach a file.

use std::io::{Read, Write};
use std::net::{Shutdown, TcpStream};

/// The files of the app, by path.
pub type Assets = &'static [(&'static str, &'static [u8])];

/// The app this build carries; empty without the `web` feature.
#[cfg(feature = "web")]
pub const APP: Assets = include!(concat!(env!("OUT_DIR"), "/web.rs"));
#[cfg(not(feature = "web"))]
pub const APP: Assets = &[];

/// Tells the page that the program serving it can be controlled.
const HELLO: &str = "dw-sound.json";

fn content_type(path: &str) -> &'static str {
    match path.rsplit_once('.').map_or("", |(_, extension)| extension) {
        "html" => "text/html; charset=utf-8",
        "js" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "wasm" => "application/wasm",
        "json" => "application/json",
        "txt" => "text/plain; charset=utf-8",
        "woff2" => "font/woff2",
        _ => "application/octet-stream",
    }
}

/// The status, type and body for a request line such as `GET /index.html HTTP/1.1`.
fn find(assets: Assets, request: &str) -> (&'static str, &'static str, &'static [u8]) {
    let mut words = request.split_whitespace();
    let (method, target) = (words.next().unwrap_or(""), words.next().unwrap_or(""));
    let missing = |body: &'static str| ("404 Not Found", content_type(".txt"), body.as_bytes());
    if method != "GET" && method != "HEAD" {
        return ("405 Method Not Allowed", content_type(".txt"), b"");
    }
    if assets.is_empty() {
        return missing("This dw-sound was built without the web app.\n");
    }
    let path = target.split(['?', '#']).next().unwrap_or("").strip_prefix('/').unwrap_or("");
    let path = if path.is_empty() { "index.html" } else { path };
    if path == HELLO {
        return ("200 OK", content_type(HELLO), br#"{"control":true}"#);
    }
    match assets.iter().find(|a| a.0 == path) {
        Some(&(name, body)) => ("200 OK", content_type(name), body),
        None => missing("Not found.\n"),
    }
}

/// Answers the one request whose `head` is waiting on the stream, and closes.
pub(crate) fn serve(mut stream: TcpStream, head: &str, assets: Assets) -> std::io::Result<()> {
    // Taken off the stream before answering: closing with unread input would reset the connection.
    stream.read_exact(&mut vec![0; head.len()])?;
    let (status, kind, body) = find(assets, head.lines().next().unwrap_or(""));
    // The page holds the right to control the instrument, so no other page may frame it.
    write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nCache-Control: no-cache\r\n\
         X-Content-Type-Options: nosniff\r\nContent-Security-Policy: frame-ancestors 'none'\r\n\
         Referrer-Policy: no-referrer\r\nConnection: close\r\n\r\n",
        body.len()
    )?;
    if !head.starts_with("HEAD ") {
        stream.write_all(body)?;
    }
    stream.shutdown(Shutdown::Write)
}

#[cfg(test)]
mod tests {
    use super::*;

    const APP: Assets = &[("index.html", b"<p>"), ("a/b.wasm", b"\0asm")];

    #[test]
    fn only_the_files_of_the_app_are_served() {
        assert_eq!(find(APP, "GET / HTTP/1.1"), ("200 OK", "text/html; charset=utf-8", &b"<p>"[..]));
        assert_eq!(find(APP, "GET /a/b.wasm?v=1 HTTP/1.1").1, "application/wasm");
        assert_eq!(find(APP, "GET /dw-sound.json HTTP/1.1").0, "200 OK");
        for path in ["/../Cargo.toml", "/a/../index.html", "//index.html", "/etc/passwd", "index.html"] {
            let status = find(APP, &format!("GET {path} HTTP/1.1")).0;
            // A target without a slash is no path at all, and gets the front page.
            assert_eq!(status, if path == "index.html" { "200 OK" } else { "404 Not Found" }, "{path}");
        }
        assert_eq!(find(APP, "POST / HTTP/1.1").0, "405 Method Not Allowed");
        assert_eq!(find(&[], "GET /dw-sound.json HTTP/1.1").0, "404 Not Found");
    }
}
