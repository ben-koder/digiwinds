//! Who plays which part. A routing file names the MIDI inputs, gives each part one player, and
//! lists the extra controls (a pedal that bends or swells, a footswitch that asks for the next
//! sound). Each extra control keeps its own contribution, so unplugging it removes only that.
//!
//! The router runs on the input threads, not the audio thread, and turns device messages into one
//! message stream per part. Another routing can take over while playing: what it leaves as it was
//! goes on undisturbed.

use std::collections::BTreeSet;

use digiwinds_core::perform::{bend_add_message, gain_message};
use serde::{Deserialize, Serialize};

pub const MAX_PARTS: usize = 2;
/// The pedals' sum is held within this.
pub const MAX_BEND_ADD: f32 = 24.0;
const MAX_SOURCES: usize = 16;

fn yes() -> bool {
    true
}

fn is_true(on: &bool) -> bool {
    *on
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Routing {
    pub version: u32,
    /// Off: kept for later, while one controller plays one part as usual.
    #[serde(default = "yes", skip_serializing_if = "is_true")]
    pub enabled: bool,
    pub sources: Vec<Source>,
    pub parts: Vec<PartRoute>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Source {
    pub id: String,
    /// Part of the MIDI port's name, whatever its case.
    pub port: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct PartRoute {
    /// The source whose keys and breath play this part.
    pub player: String,
    /// The source of the breath, if not the player: one blows, another has the keys.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub breath: Option<String>,
    /// Lets one player sound several parts at once.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub layer: bool,
    /// Sounds by id: the first is selected at start, the footswitch steps through them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sounds: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bend: Vec<BendControl>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gain: Option<Control>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_sound: Option<Control>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BendControl {
    pub source: String,
    pub cc: u8,
    /// Added at full travel; negative bends down.
    pub semitones: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Control {
    pub source: String,
    pub cc: u8,
}

impl Routing {
    pub fn parse(text: &str) -> Result<Self, String> {
        Self::from_value(serde_json::from_str(text).map_err(|e| e.to_string())?)
    }

    pub fn from_value(value: serde_json::Value) -> Result<Self, String> {
        let routing: Routing = serde_json::from_value(value).map_err(|e| e.to_string())?;
        routing.check()?;
        Ok(routing)
    }

    pub fn check(&self) -> Result<(), String> {
        if self.version != 1 {
            return Err("\"version\": 1 is required".into());
        }
        if self.parts.len() > MAX_PARTS || (self.enabled && self.parts.is_empty()) {
            return Err(format!("1 to {MAX_PARTS} parts"));
        }
        if self.sources.len() > MAX_SOURCES {
            return Err(format!("at most {MAX_SOURCES} sources"));
        }
        let mut ids = BTreeSet::new();
        for s in &self.sources {
            // Two sources may name the same port: two controllers of one kind.
            if s.id.trim().is_empty() || s.port.trim().is_empty() || !ids.insert(s.id.as_str()) {
                return Err(format!("source \"{}\": it needs a name of its own and a port", s.id));
            }
        }
        let known = |id: &str| {
            if ids.contains(id) {
                Ok(())
            } else {
                Err(format!("there is no source \"{id}\""))
            }
        };
        for (i, part) in self.parts.iter().enumerate() {
            known(&part.player)?;
            part.breath.iter().try_for_each(|id| known(id))?;
            if self
                .parts
                .iter()
                .enumerate()
                .any(|(j, other)| j != i && other.player == part.player && !(part.layer && other.layer))
            {
                return Err(format!("\"{}\" plays two parts: mark both \"layer\" if that is meant", part.player));
            }
            let mut used = BTreeSet::new();
            let bends = part.bend.iter().map(|b| (&b.source, b.cc));
            let others = part.gain.iter().chain(&part.next_sound).map(|c| (&c.source, c.cc));
            for (source, cc) in bends.chain(others) {
                known(source)?;
                // CC 2 is breath, and 120 and above are channel mode messages.
                if cc >= 120 || (cc == 2 && source == part.blows()) {
                    return Err(format!("part {}: CC {cc} cannot be used here", i + 1));
                }
                if !used.insert((source.as_str(), cc)) {
                    return Err(format!("part {}: CC {cc} of \"{source}\" is used twice", i + 1));
                }
            }
            if part.bend.iter().any(|b| b.semitones.abs() > MAX_BEND_ADD) {
                return Err(format!("part {}: semitones must be within {MAX_BEND_ADD}", i + 1));
            }
        }
        Ok(())
    }

    fn source_index(&self, id: &str) -> usize {
        self.sources.iter().position(|s| s.id == id).unwrap_or(usize::MAX)
    }

    /// What the source (its index) is known by.
    pub fn port(&self, source: usize) -> Port {
        let name = |s: &Source| s.port.trim().to_lowercase();
        let wanted = name(&self.sources[source]);
        let twin = self.sources[..source].iter().filter(|s| name(s) == wanted).count();
        Port { name: wanted, twin }
    }

    /// The same, by the source's id.
    fn port_of(&self, id: &str) -> Option<Port> {
        self.sources.iter().position(|s| s.id == id).map(|i| self.port(i))
    }

    fn control(&self, control: &Option<Control>) -> Option<(Port, u8)> {
        control.as_ref().and_then(|c| Some((self.port_of(&c.source)?, c.cc)))
    }

    fn bends(&self, part: usize) -> Vec<(Option<Port>, u8, f32)> {
        self.parts[part].bend.iter().map(|b| (self.port_of(&b.source), b.cc, b.semitones)).collect()
    }
}

/// The input a source stands for: part of a port's name in lower case, and how many earlier
/// sources ask for the same (two controllers of one kind).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Port {
    pub name: String,
    pub twin: usize,
}

/// Every way controllers send breath: CC 2, 7 and 11, and channel pressure. Which of them counts
/// is the part's controller setting.
fn is_breath(status: u8, cc: u8) -> bool {
    status & 0xf0 == 0xd0 || (status & 0xf0 == 0xb0 && matches!(cc, 2 | 7 | 11))
}

impl PartRoute {
    fn blows(&self) -> &String {
        self.breath.as_ref().unwrap_or(&self.player)
    }
}

/// What to call a MIDI port in a routing: its name without the numbers ALSA adds, which change
/// from one connection to the next (`EWI5000:EWI5000 MIDI 1 28:0`).
pub fn lasting_name(port: &str) -> &str {
    let number = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    match port.rsplit_once(' ') {
        Some((name, address)) if address.split_once(':').is_some_and(|(a, b)| number(a) && number(b)) => {
            name.trim_end()
        }
        _ => port,
    }
}

/// What a device message means for the parts (numbered from 0).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Routed {
    Midi {
        part: usize,
        msg: u32,
    },
    /// The part lost its player: silence it until there is fresh input.
    Silence {
        part: usize,
    },
    NextSound {
        part: usize,
    },
}

#[derive(Debug, Default)]
struct PartState {
    /// Semitones each bend rule contributes now.
    bend: Vec<f32>,
    switch_down: bool,
}

#[derive(Debug)]
pub struct Router {
    routing: Routing,
    state: Vec<PartState>,
}

impl Default for Router {
    /// Routes nothing.
    fn default() -> Self {
        Self::new(Routing { version: 1, enabled: false, sources: Vec::new(), parts: Vec::new() })
    }
}

impl Router {
    pub fn new(routing: Routing) -> Self {
        let state =
            routing.parts.iter().map(|p| PartState { bend: vec![0.0; p.bend.len()], switch_down: false }).collect();
        Self { routing, state }
    }

    /// Another routing takes over. A part that gets another player, or none, is silenced; controls
    /// that change give back what they added. Parts that stay as they were hear nothing of it.
    pub fn replace(&mut self, routing: Routing, mut out: impl FnMut(Routed)) {
        let new = Router::new(routing);
        let old = std::mem::replace(self, new);
        for (part, mut state) in old.state.into_iter().enumerate() {
            let before = &old.routing.parts[part];
            let after = self.routing.parts.get(part);
            let players = |of: &Routing, p: &PartRoute| (of.port_of(&p.player), of.port_of(p.blows()));
            if after.map(|p| players(&self.routing, p)) != Some(players(&old.routing, before)) {
                out(Routed::Silence { part });
            }
            if after.is_some() && self.routing.bends(part) == old.routing.bends(part) {
                self.state[part].bend = std::mem::take(&mut state.bend);
            } else if state.bend.iter().any(|b| *b != 0.0) {
                out(Routed::Midi { part, msg: bend_add_message(0.0) });
            }
            let gain = after.and_then(|p| self.routing.control(&p.gain));
            if before.gain.is_some() && gain != old.routing.control(&before.gain) {
                out(Routed::Midi { part, msg: gain_message(127) });
            }
            let next = after.and_then(|p| self.routing.control(&p.next_sound));
            if next.is_some() && next == old.routing.control(&before.next_sound) {
                self.state[part].switch_down = state.switch_down;
            }
        }
    }

    pub fn routing(&self) -> &Routing {
        &self.routing
    }

    fn bend_total(&self, part: usize) -> u32 {
        bend_add_message(self.state[part].bend.iter().sum::<f32>().clamp(-MAX_BEND_ADD, MAX_BEND_ADD))
    }

    /// A channel message from source `source` (its index in the routing).
    pub fn route(&mut self, source: usize, msg: u32, mut out: impl FnMut(Routed)) {
        let [status, d1, d2] = [msg as u8, (msg >> 8) as u8 & 0x7f, (msg >> 16) as u8 & 0x7f];
        let cc = (status & 0xf0 == 0xb0).then_some(d1);
        for part in 0..self.routing.parts.len() {
            let route = &self.routing.parts[part];
            let is = |name: &str, number: u8| self.routing.source_index(name) == source && cc == Some(number);
            let bend = route.bend.iter().position(|b| is(&b.source, b.cc));
            let gain = route.gain.as_ref().is_some_and(|c| is(&c.source, c.cc));
            let next = route.next_sound.as_ref().is_some_and(|c| is(&c.source, c.cc));
            let plays = match route.breath {
                None => self.routing.source_index(&route.player) == source,
                Some(_) if is_breath(status, d1) => self.routing.source_index(route.blows()) == source,
                Some(_) => self.routing.source_index(&route.player) == source,
            };
            if let Some(rule) = bend {
                self.state[part].bend[rule] = route.bend[rule].semitones * f32::from(d2) / 127.0;
                out(Routed::Midi { part, msg: self.bend_total(part) });
            } else if gain {
                out(Routed::Midi { part, msg: gain_message(d2) });
            } else if next {
                // Once per press.
                let down = d2 >= 64;
                if down && !self.state[part].switch_down {
                    out(Routed::NextSound { part });
                }
                self.state[part].switch_down = down;
            } else if plays {
                out(Routed::Midi { part, msg });
            }
        }
    }

    /// The source is gone: its players' parts fall silent and its contributions are withdrawn.
    pub fn disconnect(&mut self, source: usize, mut out: impl FnMut(Routed)) {
        for part in 0..self.routing.parts.len() {
            let route = &self.routing.parts[part];
            if [&route.player, route.blows()].iter().any(|id| self.routing.source_index(id) == source) {
                out(Routed::Silence { part });
            }
            let mut bent = false;
            for (rule, bend) in route.bend.iter().enumerate() {
                if self.routing.source_index(&bend.source) == source {
                    self.state[part].bend[rule] = 0.0;
                    bent = true;
                }
            }
            if route.gain.as_ref().is_some_and(|c| self.routing.source_index(&c.source) == source) {
                out(Routed::Midi { part, msg: gain_message(127) });
            }
            if route.next_sound.as_ref().is_some_and(|c| self.routing.source_index(&c.source) == source) {
                self.state[part].switch_down = false;
            }
            if bent {
                out(Routed::Midi { part, msg: self.bend_total(part) });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DUET: &str = r#"{
        "version": 1,
        "sources": [
            { "id": "reed", "port": "Wind Synth" },
            { "id": "ewi", "port": "EWI" },
            { "id": "feet", "port": "Pedals" }
        ],
        "parts": [
            { "player": "reed",
              "bend": [{ "source": "feet", "cc": 11, "semitones": 2 }, { "source": "feet", "cc": 4, "semitones": -1 }],
              "gain": { "source": "feet", "cc": 7 },
              "nextSound": { "source": "feet", "cc": 64 } },
            { "player": "ewi" }
        ]
    }"#;

    fn midi(status: u8, d1: u8, d2: u8) -> u32 {
        u32::from(status) | u32::from(d1) << 8 | u32::from(d2) << 16
    }

    fn routed(router: &mut Router, source: usize, msg: u32) -> Vec<Routed> {
        let mut out = Vec::new();
        router.route(source, msg, |r| out.push(r));
        out
    }

    #[test]
    fn players_reach_their_own_part_and_pedals_add_up() {
        let mut router = Router::new(Routing::parse(DUET).unwrap());
        let note = midi(0x90, 60, 100);
        assert_eq!(routed(&mut router, 0, note), [Routed::Midi { part: 0, msg: note }]);
        assert_eq!(routed(&mut router, 1, note), [Routed::Midi { part: 1, msg: note }]);
        assert_eq!(routed(&mut router, 2, note), [], "a pedal plays no notes");
        let bend = |semitones| [Routed::Midi { part: 0, msg: bend_add_message(semitones) }];
        assert_eq!(routed(&mut router, 2, midi(0xb0, 11, 127)), bend(2.0));
        assert_eq!(routed(&mut router, 2, midi(0xb0, 4, 127)), bend(1.0));
        let press = midi(0xb0, 64, 127);
        assert_eq!(routed(&mut router, 2, press), [Routed::NextSound { part: 0 }]);
        assert_eq!(routed(&mut router, 2, press), []);
    }

    #[test]
    fn losing_a_device_removes_only_what_it_gave() {
        let mut router = Router::new(Routing::parse(DUET).unwrap());
        routed(&mut router, 2, midi(0xb0, 11, 127));
        let mut out = Vec::new();
        router.disconnect(2, |r| out.push(r));
        assert_eq!(
            out,
            [Routed::Midi { part: 0, msg: gain_message(127) }, Routed::Midi { part: 0, msg: bend_add_message(0.0) },],
            "the pedals gone, both players carry on"
        );
        out.clear();
        router.disconnect(0, |r| out.push(r));
        assert_eq!(out, [Routed::Silence { part: 0 }]);
    }

    #[test]
    fn another_routing_disturbs_only_the_parts_it_changes() {
        let mut router = Router::new(Routing::parse(DUET).unwrap());
        routed(&mut router, 2, midi(0xb0, 11, 127));
        let mut change = |text: &str| {
            let mut out = Vec::new();
            router.replace(Routing::parse(text).unwrap(), |r| out.push(r));
            out
        };
        // Sources by another name are still the same ports.
        assert_eq!(change(&DUET.replace(r#""ewi""#, r#""reed2""#)), []);
        // The second part goes to the first one's player: only that part falls silent.
        let shared = r#""layer": true, "player": "reed""#;
        let text = DUET.replace(r#""player": "reed""#, shared).replace(r#""player": "ewi""#, shared);
        assert_eq!(change(&text), [Routed::Silence { part: 1 }]);
        // A changed pedal gives back its bend, and one part less is a silent part.
        let mut alone = Routing::parse(&text.replace(r#""semitones": 2"#, r#""semitones": 3"#)).unwrap();
        alone.parts.truncate(1);
        let mut out = Vec::new();
        router.replace(alone, |r| out.push(r));
        assert_eq!(out, [Routed::Midi { part: 0, msg: bend_add_message(0.0) }, Routed::Silence { part: 1 }]);
        out.clear();
        router.replace(Router::default().routing, |r| out.push(r));
        assert_eq!(out, [Routed::Silence { part: 0 }, Routed::Midi { part: 0, msg: gain_message(127) }]);
        assert_eq!(routed(&mut router, 0, midi(0x90, 60, 100)), []);
    }

    #[test]
    fn one_blows_while_another_has_the_keys() {
        let text = DUET.replace(r#"{ "player": "ewi""#, r#"{ "player": "ewi", "breath": "reed""#);
        assert_ne!(text, DUET);
        let mut router = Router::new(Routing::parse(&text).unwrap());
        let (key, breath, bend) = (midi(0x90, 60, 100), midi(0xb0, 2, 90), midi(0xe0, 0, 80));
        let part = |part, msg| Routed::Midi { part, msg };
        // The reed plays its own part, and lends only its breath to the other.
        assert_eq!(routed(&mut router, 0, breath), [part(0, breath), part(1, breath)]);
        assert_eq!(routed(&mut router, 0, key), [part(0, key)]);
        assert_eq!(routed(&mut router, 1, key), [part(1, key)]);
        assert_eq!(routed(&mut router, 1, breath), []);
        assert_eq!(routed(&mut router, 1, bend), [part(1, bend)]);
        // Without either of them the part cannot sound.
        let mut out = Vec::new();
        router.disconnect(0, |r| out.push(r));
        assert!(out.contains(&Routed::Silence { part: 1 }));
        // Back to its own breath: another player as far as the part is concerned.
        out.clear();
        router.replace(Routing::parse(DUET).unwrap(), |r| out.push(r));
        assert_eq!(out, [Routed::Silence { part: 1 }]);
    }

    #[test]
    fn a_routing_is_written_as_it_was_read() {
        let mut routing = Routing::parse(DUET).unwrap();
        let text = serde_json::to_string(&routing).unwrap();
        assert!(!text.contains("null") && !text.contains("enabled") && !text.contains("\"layer\""), "{text}");
        assert_eq!(Routing::parse(&text).unwrap(), routing);
        routing.enabled = false;
        assert_eq!(Routing::parse(&serde_json::to_string(&routing).unwrap()).unwrap(), routing);
        assert_eq!(lasting_name("EWI5000:EWI5000 MIDI 1 28:0"), "EWI5000:EWI5000 MIDI 1");
        assert_eq!(lasting_name("Pedals 2"), "Pedals 2");
    }

    #[test]
    fn ambiguous_routings_are_refused() {
        let broken = |from: &str, to: &str| Routing::parse(&DUET.replace(from, to)).unwrap_err();
        assert!(broken(r#""player": "ewi""#, r#""player": "reed""#).contains("two parts"));
        assert!(broken(r#""cc": 4,"#, r#""cc": 11,"#).contains("twice"));
        assert!(broken(r#""player": "ewi""#, r#""player": "flute""#).contains("no source"));
        assert!(broken(r#""semitones": 2"#, r#""semitones": 99"#).contains("semitones"));
        assert!(broken(r#""port": "Pedals""#, r#""port": " ""#).contains("port"));
        assert!(broken(r#""id": "ewi""#, r#""id": "reed""#).contains("name of its own"));
        let off = Routing::parse(r#"{ "version": 1, "enabled": false, "sources": [], "parts": [] }"#);
        assert!(off.is_ok() && Routing::parse(r#"{ "version": 1, "sources": [], "parts": [] }"#).is_err());
    }
}
