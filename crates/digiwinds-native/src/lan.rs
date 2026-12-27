//! Reaching a running `dw-sound` from another device on the same network: this machine's
//! addresses, and the link to its web app as a QR code.

use std::net::{IpAddr, Ipv4Addr};

use qrcodegen::{QrCode, QrCodeEcc};
use serde_json::{json, Value};

/// Networks of virtual machines and containers: no other device is on them.
const VIRTUAL: [&str; 5] = ["docker", "br-", "veth", "virbr", "vmnet"];

/// Whether a peer of this address may be on the user's own network.
pub fn is_near(address: IpAddr) -> bool {
    match address.to_canonical() {
        IpAddr::V4(ip) => ip.is_loopback() || ip.is_private() || ip.is_link_local(),
        IpAddr::V6(ip) => ip.is_loopback() || ip.is_unique_local() || ip.is_unicast_link_local(),
    }
}

/// The addresses of one network, written `10.0.0.0/24`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Network {
    address: u32,
    mask: u32,
}

impl Network {
    pub fn contains(&self, address: IpAddr) -> bool {
        matches!(address.to_canonical(), IpAddr::V4(ip) if u32::from(ip) & self.mask == self.address)
    }
}

impl std::str::FromStr for Network {
    type Err = String;

    /// Only private networks, so that a slip cannot open the instrument to the internet.
    fn from_str(text: &str) -> Result<Self, String> {
        let parsed = text.split_once('/').and_then(|(address, bits)| {
            let (address, bits) = (address.parse::<Ipv4Addr>().ok()?, bits.parse::<u32>().ok()?);
            (8..=32).contains(&bits).then(|| (address, u32::MAX << (32 - bits)))
        });
        match parsed {
            Some((address, mask)) if is_near(address.into()) => Ok(Self { address: u32::from(address) & mask, mask }),
            _ => Err(format!("\"{text}\" is no private network such as 10.0.0.0/24")),
        }
    }
}

/// How well an interface's address suits a link; `None` if no other device could use it.
fn rank(name: &str, ip: Ipv4Addr, mask: Ipv4Addr) -> Option<u8> {
    // A network of one is a tunnel, such as a VPN.
    let alone = u32::from(mask).trailing_zeros() < 2;
    if ip.is_loopback() || alone || !is_near(ip.into()) || VIRTUAL.iter().any(|v| name.starts_with(v)) {
        return None;
    }
    Some(match ip.octets() {
        _ if ip.is_link_local() => 2,
        [192, 168, ..] => 0,
        _ => 1,
    })
}

/// This machine's addresses on the user's own networks, the likeliest first.
pub fn addresses() -> Vec<Ipv4Addr> {
    let mut found: Vec<(u8, Ipv4Addr)> = if_addrs::get_if_addrs()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|interface| match interface.addr {
            if_addrs::IfAddr::V4(v4) => Some((rank(&interface.name, v4.ip, v4.netmask)?, v4.ip)),
            if_addrs::IfAddr::V6(_) => None,
        })
        .collect();
    found.sort();
    found.into_iter().map(|(_, ip)| ip).collect()
}

/// The web app's address. The token goes after `#`, so it is not part of the request.
pub fn link(host: impl std::fmt::Display, port: u16, token: Option<&str>) -> String {
    // The port of the web is left out: the address is short enough to type.
    let port = if port == 80 { String::new() } else { format!(":{port}") };
    format!("http://{host}{port}/{}", token.map(|t| format!("#token={t}")).unwrap_or_default())
}

/// A QR code by rows, true where dark, without the light border it needs around it.
fn code(text: &str) -> Vec<Vec<bool>> {
    // Fails only on texts far longer than a link.
    let Ok(code) = QrCode::encode_text(text, QrCodeEcc::Medium) else { return Vec::new() };
    (0..code.size()).map(|y| (0..code.size()).map(|x| code.get_module(x, y)).collect()).collect()
}

/// The links for other devices, each with its code as rows of `0` and `1`.
pub fn describe(port: u16, token: &str) -> Value {
    let links = addresses().into_iter().map(|address| {
        let url = link(address, port, Some(token));
        let rows = code(&url).into_iter().map(|row| row.into_iter().map(|dark| if dark { '1' } else { '0' }).collect());
        json!({ "address": format!("{address}:{port}"), "url": url, "code": rows.collect::<Vec<String>>() })
    });
    links.collect()
}

/// The code as a picture for a page, with its border.
pub fn svg(text: &str) -> String {
    let code = code(text);
    let size = code.len() + 8;
    let mut path = String::new();
    for (y, row) in code.iter().enumerate() {
        for x in (0..row.len()).filter(|&x| row[x]) {
            path.push_str(&format!("M{} {}h1v1h-1z", x + 4, y + 4));
        }
    }
    format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 {size} {size}\" shape-rendering=\"crispEdges\">\
         <path fill=\"#fff\" d=\"M0 0h{size}v{size}h-{size}z\"/><path d=\"{path}\"/></svg>"
    )
}

/// The code for a terminal, two rows to a line, dark on light whatever the terminal's colours.
pub fn drawn(text: &str) -> String {
    const BORDER: usize = 4;
    let code = code(text);
    let size = code.len() + 2 * BORDER;
    let dark = |x: usize, y: usize| {
        let at = |n: usize| n.checked_sub(BORDER);
        at(y).zip(at(x)).is_some_and(|(y, x)| code.get(y).and_then(|row| row.get(x)) == Some(&true))
    };
    let line = |y: usize| -> String {
        let cells = (0..size).map(|x| match (dark(x, y), dark(x, y + 1)) {
            (true, true) => '█',
            (true, false) => '▀',
            (false, true) => '▄',
            (false, false) => ' ',
        });
        format!("\x1b[38;5;16;48;5;231m{}\x1b[0m\n", cells.collect::<String>())
    };
    (0..size).step_by(2).map(line).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_addresses_other_devices_can_reach_are_offered() {
        let rank = |name, ip: &str, mask: &str| rank(name, ip.parse().unwrap(), mask.parse().unwrap());
        assert_eq!(rank("wlan0", "192.168.1.20", "255.255.255.0"), Some(0));
        assert_eq!(rank("eth0", "10.0.0.5", "255.0.0.0"), Some(1));
        assert_eq!(rank("lo", "127.0.0.1", "255.0.0.0"), None);
        assert_eq!(rank("vpn0", "10.2.0.2", "255.255.255.255"), None);
        assert_eq!(rank("docker0", "172.17.0.1", "255.255.0.0"), None);
        assert_eq!(rank("eth0", "203.0.113.7", "255.255.255.0"), None);
    }

    #[test]
    fn a_network_is_private_and_knows_its_own() {
        let network: Network = "10.77.0.1/24".parse().unwrap();
        for (address, inside) in [("10.77.0.9", true), ("::ffff:10.77.0.9", true), ("10.77.1.9", false), ("::1", false)]
        {
            assert_eq!(network.contains(address.parse().unwrap()), inside, "{address}");
        }
        for wrong in ["0.0.0.0/0", "8.8.8.0/24", "10.0.0.0/4", "10.0.0.0", "10.0.0.0/33", "here/24"] {
            assert!(wrong.parse::<Network>().is_err(), "{wrong}");
        }
        assert_eq!(link("10.77.0.1", 80, None), "http://10.77.0.1/");
    }

    #[test]
    fn peers_from_the_internet_are_not_near() {
        for near in ["127.0.0.1", "::1", "192.168.1.2", "::ffff:10.1.1.1", "fe80::1", "fd00::1"] {
            assert!(is_near(near.parse().unwrap()), "{near}");
        }
        for far in ["203.0.113.7", "::ffff:203.0.113.7", "2001:db8::1", "172.32.0.1"] {
            assert!(!is_near(far.parse().unwrap()), "{far}");
        }
    }

    #[test]
    fn a_code_is_square_and_drawn_with_its_border() {
        let url = link("192.168.1.20", 7878, Some(&"0".repeat(32)));
        assert_eq!(url, format!("http://192.168.1.20:7878/#token={}", "0".repeat(32)));
        let code = code(&url);
        assert!(code.len() > 20 && code.iter().all(|row| row.len() == code.len()));
        // The corner of the finder pattern.
        assert!(code[0][..7].iter().all(|&dark| dark) && !code[0][7]);
        let drawn = drawn(&url);
        assert_eq!(drawn.lines().count(), (code.len() + 8).div_ceil(2));
        assert!(drawn.lines().all(|l| l.matches(['█', '▀', '▄', ' ']).count() == code.len() + 8));
    }
}
