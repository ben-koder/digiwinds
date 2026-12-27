//! The card of a box with a wireless network of its own: two codes to scan, one to join the network
//! and one to open the controls. As a page to print, or drawn on the box's own screen.

use std::path::Path;

use crate::lan;

/// What the box's settings say about its network. The file has lines such as `WIFI_NAME=…`; the
/// same file sets the network up (see `appliance/`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Card {
    pub name: String,
    pub password: String,
    pub address: String,
}

/// Where a box of ours is found if its settings do not say.
const ADDRESS: &str = "10.77.0.1";

impl Card {
    pub fn read(path: &Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        Self::parse(&text).ok_or_else(|| format!("{}: no WIFI_NAME and WIFI_PASSWORD", path.display()))
    }

    fn parse(text: &str) -> Option<Self> {
        let value = |key: &str| {
            let mut lines = text.lines().filter_map(|line| line.trim().split_once('='));
            // Later lines win, as they do for a shell that reads the file.
            let value = lines.rfind(|(k, _)| k.trim() == key)?.1.trim();
            Some(value.trim_matches(['"', '\'']).to_string()).filter(|v| !v.is_empty())
        };
        Some(Self {
            name: value("WIFI_NAME")?,
            password: value("WIFI_PASSWORD")?,
            address: value("ADDRESS").unwrap_or_else(|| ADDRESS.into()),
        })
    }

    /// The text phones understand as "join this network".
    fn join(&self) -> String {
        let quoted = |text: &str| {
            text.chars().fold(String::new(), |mut out, c| {
                if matches!(c, '\\' | ';' | ',' | ':' | '"') {
                    out.push('\\');
                }
                out.push(c);
                out
            })
        };
        format!("WIFI:T:WPA;S:{};P:{};;", quoted(&self.name), quoted(&self.password))
    }

    fn open(&self) -> String {
        lan::link(&self.address, 80, None)
    }

    /// For a terminal of the box itself: the codes side by side, since large letters leave few lines.
    pub fn drawn(&self) -> String {
        let (join, open) = (lan::drawn(&self.join()), lan::drawn(&self.open()));
        // Every line of a code is as wide as the code is high, two dots to a line.
        let width = 2 * join.lines().count();
        let mut out = format!("1. Join {}\n   password {}\n2. Open {}\n\n", self.name, self.password, self.open());
        let mut open = open.lines();
        for line in join.lines() {
            out += &format!("{line}  {}\n", open.next().unwrap_or_default());
        }
        // The second is the smaller one unless the name and the password are very short.
        for line in open {
            out += &format!("{:width$}  {line}\n", "");
        }
        out
    }

    /// A page to print.
    pub fn page(&self) -> String {
        let text = |text: &str| text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
        let step = |code: &str, title: &str, detail: &str| {
            format!("<section>{}<h2>{title}</h2><p>{detail}</p></section>", lan::svg(code))
        };
        let join = format!("{}<br>Password: <b>{}</b>", text(&self.name), text(&self.password));
        let open = text(&self.open());
        format!(
            "<!doctype html>\n<html lang=\"en\"><meta charset=\"utf-8\"><title>DigiWinds</title>\n<style>\n\
             body {{ font: 12pt sans-serif; width: 140mm; margin: 10mm }}\n\
             main {{ display: flex; gap: 10mm; border: 1px solid; padding: 8mm }}\n\
             section {{ flex: 1; text-align: center }}\nsvg {{ width: 100% }}\nh2 {{ font-size: 14pt }}\n\
             </style>\n<main>{}{}</main>\n<p>The network has no internet. If the phone asks whether to stay \
             connected, say yes.</p>\n</html>\n",
            step(&self.join(), "1. Join", &join),
            step(&self.open(), "2. Play", &open),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_card_comes_from_the_settings_of_the_box() {
        let card = Card::parse("# box\nWIFI_NAME=old\nWIFI_NAME=\"My; box\"\nWIFI_PASSWORD=a:b\n").unwrap();
        assert_eq!(card.join(), "WIFI:T:WPA;S:My\\; box;P:a\\:b;;");
        assert_eq!(card.open(), "http://10.77.0.1/");
        assert!(Card::parse("WIFI_NAME=x\nWIFI_PASSWORD=\n").is_none());
        let page = Card { name: "<b>".into(), ..card }.page();
        assert!(page.matches("<svg").count() == 2 && page.contains("&lt;b&gt;") && !page.contains("<b><"));
    }
}
