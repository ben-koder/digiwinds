//! The presets screen (F3): use, capture and edit presets, and give them keys and MIDI buttons.
//! What a preset holds stands beside the list; `*` is a setting it leaves alone.

use digiwinds_app::presets::SETTINGS;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Wrap};
use ratatui::Frame;
use serde_json::{json, Value};

use crate::widgets::{fill, first_seen, panel, panel_with, put_panel, truncate, width};
use crate::{theme, Action, Hit, Key, Target};

const NAME_LENGTH: usize = 40;
const ANY: &str = "*";
/// Below this width the settings of a preset stand under the list.
const SIDE_BY_SIDE: u16 = 72;

#[derive(Debug, Clone, Default, PartialEq)]
struct Preset {
    id: String,
    name: String,
    key: Option<u64>,
    midi: Option<String>,
    /// In words, as [`SETTINGS`] orders them.
    texts: Vec<Option<String>>,
}

/// What the keys go to.
#[derive(Debug, Clone, Default, PartialEq)]
enum Doing {
    #[default]
    List,
    /// The settings of the chosen preset, by row.
    Settings(usize),
    Naming(String),
    /// The next digit is the preset's key.
    Keying,
}

#[derive(Debug, Default)]
pub(crate) struct PresetsView {
    list: Vec<Preset>,
    next: Option<String>,
    previous: Option<String>,
    learning: Option<String>,
    removed: Option<String>,
    /// The preset used last, and whether something was changed since.
    active: Option<String>,
    changed: bool,
    now: Vec<Option<String>>,
    row: usize,
    doing: Doing,
}

fn word(value: &Value) -> Option<String> {
    value.as_str().map(str::to_string)
}

/// The settings in words, the engine beside its sound.
fn texts(of: &Value) -> Vec<Option<String>> {
    let engine = of["engine"].as_str();
    let text = |name: &str| match (name, engine) {
        ("sound", Some(engine)) => word(&of[name]).map(|sound| format!("{sound} ({engine})")),
        _ => word(&of[name]),
    };
    SETTINGS.iter().map(|(name, _)| text(name)).collect()
}

fn command(value: Value) -> Vec<Action> {
    vec![Action::Command(value)]
}

impl PresetsView {
    /// The signal `presets`.
    pub(crate) fn set(&mut self, view: &Value) {
        let read = |p: &Value| Preset {
            id: word(&p["id"]).unwrap_or_default(),
            name: word(&p["name"]).unwrap_or_default(),
            key: p["key"].as_u64(),
            midi: word(&p["midiText"]),
            texts: texts(&p["texts"]),
        };
        let before = self.list.len();
        self.list = view["presets"].as_array().into_iter().flatten().map(read).collect();
        (self.next, self.previous) = (word(&view["nextText"]), word(&view["previousText"]));
        (self.learning, self.removed) = (word(&view["learning"]), word(&view["removed"]));
        // One just made is the one to go on with.
        if before > 0 && self.list.len() == before + 1 && self.list.iter().any(|p| Some(&p.id) == self.active.as_ref())
        {
            self.follow_active();
        }
        self.row = self.row.min(self.list.len().saturating_sub(1));
    }

    /// The signal `partN.preset`.
    pub(crate) fn set_used(&mut self, view: &Value) {
        let active = word(&view["id"]);
        self.changed = view["changed"] == true;
        self.now = texts(&view["now"]);
        if active != self.active {
            self.active = active;
            self.follow_active();
        }
    }

    fn follow_active(&mut self) {
        if let Some(at) = self.list.iter().position(|p| Some(&p.id) == self.active.as_ref()) {
            self.row = at;
        }
    }

    pub(crate) fn use_key(&self, digit: u8) -> Vec<Action> {
        let preset = self.list.iter().find(|p| p.key == Some(digit.into()));
        preset.map_or(vec![], |p| command(json!({ "type": "preset.use", "id": p.id })))
    }

    fn chosen(&self) -> Option<&Preset> {
        self.list.get(self.row)
    }

    fn with(&self, kind: &str, more: Value) -> Vec<Action> {
        let Some(preset) = self.chosen() else { return vec![] };
        let mut message = json!({ "type": kind, "id": preset.id });
        for (name, value) in more.as_object().into_iter().flatten() {
            message[name] = value.clone();
        }
        command(message)
    }

    fn toggle(&self, row: usize) -> Vec<Action> {
        let Some(preset) = self.chosen() else { return vec![] };
        let on = preset.texts.get(row).is_none_or(Option::is_none);
        self.with("preset.keep", json!({ "setting": SETTINGS[row].0, "on": on }))
    }

    /// Whether Esc has something to give up here, before it leaves the screen.
    pub(crate) fn busy(&self) -> bool {
        self.doing != Doing::List || self.learning.is_some()
    }

    pub(crate) fn key(&mut self, key: Key) -> Vec<Action> {
        if key == Key::Esc {
            self.doing = Doing::List;
            return match self.learning {
                Some(_) => command(json!({ "type": "preset.learn", "id": null })),
                None => vec![],
            };
        }
        match (std::mem::take(&mut self.doing), key) {
            (Doing::Naming(name), Key::Enter) => self.with("preset.edit", json!({ "values": { "name": name } })),
            (Doing::Naming(mut name), key) => {
                match key {
                    Key::Backspace => drop(name.pop()),
                    Key::Char(c) if !c.is_control() && name.chars().count() < NAME_LENGTH => name.push(c),
                    _ => {}
                }
                self.doing = Doing::Naming(name);
                vec![]
            }
            (Doing::Keying, Key::Char(c)) if c.is_ascii_digit() => {
                self.with("preset.edit", json!({ "values": { "key": c.to_digit(10) } }))
            }
            (Doing::Keying, Key::Backspace) => self.with("preset.edit", json!({ "values": { "key": null } })),
            (Doing::Settings(at), Key::Up) => {
                self.doing = Doing::Settings(at.saturating_sub(1));
                vec![]
            }
            (Doing::Settings(at), Key::Down) => {
                self.doing = Doing::Settings((at + 1).min(SETTINGS.len() - 1));
                vec![]
            }
            (Doing::Settings(at), Key::Enter | Key::Char(' ' | '*')) => {
                self.doing = Doing::Settings(at);
                self.toggle(at)
            }
            (Doing::Settings(_), Key::Left | Key::Tab) => vec![],
            (before, key) => {
                if matches!(before, Doing::Settings(_)) {
                    self.doing = before;
                }
                self.list_key(key)
            }
        }
    }

    fn list_key(&mut self, key: Key) -> Vec<Action> {
        let last = self.list.len().saturating_sub(1);
        match key {
            Key::Up => self.row = self.row.saturating_sub(1),
            Key::Down => self.row = (self.row + 1).min(last),
            Key::PageUp => self.row = 0,
            Key::PageDown => self.row = last,
            Key::Enter => return self.with("preset.use", Value::Null),
            Key::Right | Key::Tab if self.chosen().is_some() => self.doing = Doing::Settings(0),
            Key::Char(c) if c.is_ascii_digit() => return self.use_key(c as u8 - b'0'),
            Key::Char(' ') => return vec![Action::Audition],
            Key::Char('c') => return command(json!({ "type": "preset.capture" })),
            Key::Char('u') => return self.with("preset.update", Value::Null),
            Key::Char('n') => {
                self.doing = self.chosen().map_or(Doing::List, |p| Doing::Naming(p.name.clone()));
            }
            Key::Char('k') if self.chosen().is_some() => self.doing = Doing::Keying,
            Key::Char('m') => return self.with("preset.learn", Value::Null),
            Key::Char('>') => return command(json!({ "type": "preset.learn", "id": "next" })),
            Key::Char('<') => return command(json!({ "type": "preset.learn", "id": "previous" })),
            Key::Char('d') => return self.with("preset.remove", Value::Null),
            Key::Char('z') if self.removed.is_some() => return command(json!({ "type": "preset.restore" })),
            Key::Char(c @ ('[' | ']')) => {
                let to = if c == '[' { self.row.saturating_sub(1) } else { (self.row + 1).min(last) };
                let actions = self.with("preset.move", json!({ "to": to }));
                self.row = to;
                return actions;
            }
            _ => {}
        }
        vec![]
    }

    pub(crate) fn press(&mut self, target: Target) -> Vec<Action> {
        match target {
            // The first press shows what it holds, and it is on stage at once.
            Target::Preset(at) if at < self.list.len() => {
                self.row = at;
                self.doing = Doing::List;
                self.with("preset.use", Value::Null)
            }
            Target::PresetSetting(at) => {
                self.doing = Doing::Settings(at);
                self.toggle(at)
            }
            Target::Capture => command(json!({ "type": "preset.capture" })),
            _ => vec![],
        }
    }

    pub(crate) fn hints(&self) -> &'static [(&'static str, &'static str)] {
        match (&self.doing, &self.learning) {
            (_, Some(_)) => &[("Esc", "stop waiting for a MIDI button")],
            (Doing::Naming(_), _) => &[("Enter", "keep the name"), ("Esc", "leave it")],
            (Doing::Keying, _) => &[("0-9", "its key"), ("Backspace", "no key"), ("Esc", "leave it")],
            (Doing::Settings(_), _) => {
                &[("↑↓", "setting"), ("Enter", "take in or leave alone (*)"), ("←", "back"), ("u", "update to now")]
            }
            (Doing::List, _) => &[
                ("Enter", "use"),
                ("0-9", "use by key"),
                ("c", "capture"),
                ("→", "settings"),
                ("u", "update"),
                ("n", "name"),
                ("k", "key"),
                ("m", "MIDI"),
                ("d", "delete"),
                ("z", "undo"),
                ("[ ]", "move"),
                ("< >", "MIDI to step"),
            ],
        }
    }

    /// The list for the play screen, with the preset in use.
    pub(crate) fn render_list(&self, frame: &mut Frame, area: Rect, focus: bool, hits: &mut Vec<Hit>) {
        let block = if focus { panel("Presets") } else { panel_with("Presets", "Alt+digit") };
        let inner = put_panel(frame, area, block);
        if self.list.is_empty() {
            let text = "None yet: set up a sound, then press c here to capture it.";
            frame.render_widget(Paragraph::new(text).style(theme::QUIET).wrap(Wrap { trim: true }), inner);
            return;
        }
        let wide = usize::from(inner.width);
        let used = self.list.iter().position(|p| Some(&p.id) == self.active.as_ref());
        let at = if focus { self.row } else { used.unwrap_or(0) };
        let start = first_seen(at, self.list.len(), inner.height.into());
        for (line, (n, preset)) in self.list.iter().enumerate().skip(start).take(inner.height.into()).enumerate() {
            let area = Rect { y: inner.y + line as u16, height: 1, ..inner };
            hits.push(Hit { rect: area, target: Target::Preset(n) });
            let key = preset.key.map_or(" ".into(), |k| k.to_string());
            let mark = if used == Some(n) { "▶" } else { " " };
            let state = if used == Some(n) && self.changed { "changed" } else { "" };
            let name = fill(&format!(" {mark} {key}  {}", preset.name), wide.saturating_sub(state.len() + 1));
            let (style, side) = match (focus && n == self.row, used == Some(n)) {
                (true, _) => (theme::CHOSEN, theme::CHOSEN),
                (false, true) => (theme::ACCENT_STRONG, theme::QUIET),
                (false, false) => (theme::TEXT, theme::QUIET),
            };
            let side = Span::styled(format!("{state} "), side);
            frame.render_widget(Paragraph::new(Line::from(vec![Span::styled(name, style), side])), area);
        }
    }

    pub(crate) fn render(&self, frame: &mut Frame, area: Rect, hits: &mut Vec<Hit>) {
        let [body, now] = Layout::vertical([Constraint::Min(5), Constraint::Length(4)]).areas(area);
        let details = SETTINGS.len() as u16 + 6;
        let [list, one] = if area.width >= SIDE_BY_SIDE {
            Layout::horizontal([Constraint::Percentage(45), Constraint::Min(38)]).areas(body)
        } else {
            Layout::vertical([Constraint::Min(4), Constraint::Max(details)]).areas(body)
        };
        self.render_list(frame, list, true, hits);
        self.render_one(frame, one, hits);
        self.render_now(frame, now, hits);
    }

    fn render_one(&self, frame: &mut Frame, area: Rect, hits: &mut Vec<Hit>) {
        let Some(preset) = self.chosen() else {
            put_panel(frame, area, panel("Settings"));
            return;
        };
        let title = match &self.doing {
            Doing::Naming(name) => format!("Name: {name}_"),
            _ => preset.name.clone(),
        };
        let inner = put_panel(frame, area, panel(truncate(&title, area.width.saturating_sub(6).into())));
        let wide = usize::from(inner.width);
        let mut lines = Vec::new();
        for (n, (_, label)) in SETTINGS.iter().enumerate() {
            let y = inner.y + n as u16;
            if n < usize::from(inner.height) {
                hits.push(Hit { rect: Rect { y, height: 1, ..inner }, target: Target::PresetSetting(n) });
            }
            let value = preset.texts.get(n).cloned().flatten();
            let label = format!(" {} ", fill(label, 12));
            let kept = value.is_some();
            let value = truncate(value.as_deref().unwrap_or(ANY), wide.saturating_sub(16));
            let (name, shown) = match (&self.doing, kept) {
                (Doing::Settings(at), _) if *at == n => (theme::CHOSEN, theme::ACCENT_STRONG),
                (_, true) => (theme::TEXT, theme::STRONG),
                (_, false) => (theme::FAINT, theme::FAINT),
            };
            lines.push(Line::from(vec![Span::styled(label, name), Span::styled(format!(" {value}"), shown)]));
        }
        lines.push(Line::raw(""));
        let key = match (&self.doing, preset.key) {
            (Doing::Keying, _) => Span::styled("press a digit", theme::LIVE),
            (_, Some(key)) => Span::styled(key.to_string(), theme::ACCENT_STRONG),
            (_, None) => Span::styled("none", theme::FAINT),
        };
        let midi = match (&self.learning, &preset.midi) {
            (Some(id), _) if *id == preset.id => Span::styled("press a button or pedal now", theme::LIVE),
            (_, Some(midi)) => Span::styled(midi.clone(), theme::ACCENT_STRONG),
            (_, None) => Span::styled("none", theme::FAINT),
        };
        lines.push(Line::from(vec![Span::raw(" Key           "), key]));
        lines.push(Line::from(vec![Span::raw(" MIDI button   "), midi]));
        frame.render_widget(Paragraph::new(lines), inner);
    }

    fn render_now(&self, frame: &mut Frame, area: Rect, hits: &mut Vec<Hit>) {
        let used = self.list.iter().find(|p| Some(&p.id) == self.active.as_ref());
        let state = match used {
            Some(p) if self.changed => format!("changed since \"{}\"", p.name),
            Some(p) => format!("as in \"{}\"", p.name),
            None => String::new(),
        };
        let inner = put_panel(frame, area, panel_with("Now", state));
        let mut spans = vec![Span::raw(" ")];
        for ((_, label), text) in SETTINGS.iter().zip(&self.now) {
            let Some(text) = text else { continue };
            spans.push(Span::styled(format!("{label} "), theme::QUIET));
            spans.push(Span::styled(format!("{text}   "), theme::STRONG));
        }
        frame.render_widget(Paragraph::new(Line::from(spans)), Rect { height: 1.min(inner.height), ..inner });
        if inner.height < 2 {
            return;
        }
        let below = Rect { x: inner.x + 1, y: inner.y + 1, width: inner.width.saturating_sub(1), height: 1 };
        let capture = "[ c  Capture as a preset ]";
        hits.push(Hit { rect: Rect { width: width(capture).min(below.width), ..below }, target: Target::Capture });
        let step = |what: &str, midi: &Option<String>, id: &str| match (&self.learning, midi) {
            (Some(learning), _) if learning == id => format!("{what}: press a button now"),
            (_, midi) => format!("{what}: {}", midi.as_deref().unwrap_or("none")),
        };
        let steps = format!(
            "   MIDI to step   {}   {}",
            step("next", &self.next, "next"),
            step("previous", &self.previous, "previous")
        );
        let undo = self.removed.as_ref().map_or(String::new(), |name| format!("   z brings back \"{name}\""));
        let line = vec![
            Span::styled(capture, theme::ACCENT_STRONG),
            Span::styled(steps, theme::QUIET),
            Span::styled(undo, theme::ACCENT),
        ];
        frame.render_widget(Paragraph::new(Line::from(line)), below);
    }
}
