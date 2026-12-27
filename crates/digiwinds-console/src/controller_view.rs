//! The controller screen (F5): the model of the wind controller, glide / bend / breath
//! mapping, the player's calibration, and a monitor of what the controller sends and what becomes of it.

use digiwinds_app::monitor::Row;
use digiwinds_core::perform::{Temperament, Tuning};
use digiwinds_core::{BendSource, BreathSource, ControllerConfig, ControllerProfile, GlideMode};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;

use crate::widgets::{panel_with, put_panel, settings, Entry, Setting, Spot};
use crate::{theme, Action, Hit, Key, Status};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RowKind {
    Profile,
    GlideMode,
    GlideThreshold,
    GlideScale,
    BendEnabled,
    BendSource,
    BendRange,
    BendDeadzone,
    BreathSource,
    BreathFloor,
    BreathMax,
    BreathCurve,
    BreathGain,
    BendFull,
    BendCurve,
    Reference,
    Temperament,
    Root,
}

const ROOTS: [&str; 12] = ["C", "C#", "D", "Eb", "E", "F", "F#", "G", "G#", "A", "Bb", "B"];

const ROWS: [RowKind; 18] = [
    RowKind::Profile,
    RowKind::GlideMode,
    RowKind::GlideThreshold,
    RowKind::GlideScale,
    RowKind::BendEnabled,
    RowKind::BendSource,
    RowKind::BendRange,
    RowKind::BendDeadzone,
    RowKind::BendFull,
    RowKind::BendCurve,
    RowKind::BreathSource,
    RowKind::BreathFloor,
    RowKind::BreathMax,
    RowKind::BreathCurve,
    RowKind::BreathGain,
    RowKind::Reference,
    RowKind::Temperament,
    RowKind::Root,
];

impl RowKind {
    fn label(self) -> &'static str {
        match self {
            RowKind::Profile => "Model",
            RowKind::GlideMode => "Glide",
            RowKind::GlideThreshold => "Threshold",
            RowKind::GlideScale => "Time",
            RowKind::BendEnabled => "Bend",
            RowKind::BendSource => "Source",
            RowKind::BendRange => "Range",
            RowKind::BendDeadzone => "Dead zone",
            RowKind::BendFull => "Full bend at",
            RowKind::BendCurve => "Curve",
            RowKind::BreathSource => "Source",
            RowKind::BreathFloor => "Floor (at rest)",
            RowKind::BreathMax => "Hardest breath",
            RowKind::BreathCurve => "Curve",
            RowKind::BreathGain => "Sensitivity",
            RowKind::Reference => "A4",
            RowKind::Temperament => "Temperament",
            RowKind::Root => "Tempered from",
        }
    }

    /// The heading above this row, if it begins a group.
    fn heading(self) -> Option<&'static str> {
        match self {
            RowKind::Profile => Some("Controller"),
            RowKind::GlideMode => Some("Glide"),
            RowKind::BendEnabled => Some("Pitch bend"),
            RowKind::BreathSource => Some("Breath"),
            RowKind::Reference => Some("Tuning"),
            _ => None,
        }
    }
}

pub(crate) struct ControllerView {
    cfg: ControllerConfig,
    tuning: Tuning,
    row: usize,
}

impl ControllerView {
    pub(crate) fn new(breath_floor: u8) -> Self {
        let mut cfg = ControllerConfig::default();
        cfg.breath_floor = breath_floor.min(100);
        Self { cfg, tuning: Tuning::default(), row: 0 }
    }

    pub(crate) fn config(&self) -> ControllerConfig {
        self.cfg
    }

    pub(crate) fn set_config(&mut self, cfg: ControllerConfig) {
        self.cfg = cfg;
    }

    pub(crate) fn tuning(&self) -> Tuning {
        self.tuning
    }

    pub(crate) fn set_tuning(&mut self, tuning: Tuning) {
        self.tuning = tuning;
    }

    pub(crate) fn set_breath_floor(&mut self, floor: u8) {
        self.cfg.breath_floor = floor.min(100);
    }

    pub(crate) fn focus(&mut self, row: usize) {
        self.row = row.min(ROWS.len() - 1);
    }

    pub(crate) fn key(&mut self, key: Key) -> Vec<Action> {
        match key {
            Key::Up => {
                self.row = self.row.saturating_sub(1);
                vec![]
            }
            Key::Down | Key::Tab => {
                self.row = (self.row + 1).min(ROWS.len() - 1);
                vec![]
            }
            Key::Left => self.adjust(self.row, -1, false),
            Key::Right => self.adjust(self.row, 1, false),
            Key::PageUp => self.adjust(self.row, 1, true),
            Key::PageDown => self.adjust(self.row, -1, true),
            Key::Enter => match ROWS[self.row] {
                RowKind::Profile
                | RowKind::GlideMode
                | RowKind::BendEnabled
                | RowKind::BendSource
                | RowKind::BreathSource
                | RowKind::Temperament
                | RowKind::Root => self.adjust(self.row, 1, false),
                _ => vec![Action::Audition],
            },
            Key::Char(' ') => vec![Action::Audition],
            Key::Char('r' | 'R') => {
                self.cfg = self.cfg.for_profile(self.cfg.profile);
                vec![Action::Controller(self.cfg)]
            }
            Key::Char('c' | 'C') => vec![Action::Calibrate],
            Key::Char('x' | 'X') => vec![Action::CancelCalibration],
            Key::Char('m' | 'M') => vec![Action::ClearMonitor],
            _ => vec![],
        }
    }

    pub(crate) fn press(&mut self, row: usize, spot: Spot) -> Vec<Action> {
        self.focus(row);
        match spot {
            Spot::Row => vec![],
            Spot::Less => self.adjust(row, -1, false),
            Spot::Value | Spot::More => self.adjust(row, 1, false),
        }
    }

    pub(crate) fn scroll(&mut self, row: usize, delta: i32) -> Vec<Action> {
        self.focus(row);
        self.adjust(row, delta.signum(), false)
    }

    fn adjust(&mut self, row: usize, dir: i32, coarse: bool) -> Vec<Action> {
        if dir == 0 || row >= ROWS.len() {
            return vec![];
        }
        let d = dir.signum();
        let before = (self.cfg, self.tuning);
        match ROWS[row] {
            RowKind::Profile => {
                let cur = ControllerProfile::ALL.iter().position(|&p| p == self.cfg.profile).unwrap_or(0) as i32;
                let next = (cur + d).rem_euclid(ControllerProfile::ALL.len() as i32) as usize;
                self.cfg = self.cfg.for_profile(ControllerProfile::ALL[next]);
            }
            RowKind::GlideMode => {
                let cur = GlideMode::ALL.iter().position(|&m| m == self.cfg.glide_mode).unwrap_or(0) as i32;
                let next = (cur + d).rem_euclid(GlideMode::ALL.len() as i32) as usize;
                self.cfg.glide_mode = GlideMode::ALL[next];
            }
            RowKind::GlideThreshold => {
                let step = if coarse { 10 } else { 2 } * d;
                self.cfg.glide_threshold = (self.cfg.glide_threshold as i32 + step).clamp(0, 127) as u8;
            }
            RowKind::GlideScale => {
                let step = if coarse { 25 } else { 10 } * d;
                self.cfg.glide_scale = (self.cfg.glide_scale as i32 + step).clamp(10, 200) as u8;
            }
            RowKind::BendEnabled => {
                self.cfg.bend_enabled = !self.cfg.bend_enabled;
            }
            RowKind::BendSource => {
                let cur = BendSource::ALL.iter().position(|&s| s == self.cfg.bend_source).unwrap_or(0) as i32;
                let next = (cur + d).rem_euclid(BendSource::ALL.len() as i32) as usize;
                self.cfg.bend_source = BendSource::ALL[next];
            }
            RowKind::BendRange => {
                let step = if coarse { 2 } else { 1 } * d;
                self.cfg.bend_range_override = (self.cfg.bend_range_override as i32 + step).clamp(0, 12) as u8;
            }
            RowKind::BendDeadzone => {
                let step = if coarse { 5 } else { 1 } * d;
                self.cfg.bend_deadzone = (self.cfg.bend_deadzone as i32 + step).clamp(0, 30) as u8;
            }
            RowKind::BreathSource => {
                let cur = BreathSource::ALL.iter().position(|&s| s == self.cfg.breath_source).unwrap_or(0) as i32;
                let next = (cur + d).rem_euclid(BreathSource::ALL.len() as i32) as usize;
                self.cfg.breath_source = BreathSource::ALL[next];
            }
            RowKind::BreathFloor => {
                let step = if coarse { 10 } else { 1 } * d;
                self.cfg.breath_floor = (self.cfg.breath_floor as i32 + step).clamp(0, 100) as u8;
            }
            RowKind::BreathGain => {
                let step = if coarse { 20 } else { 5 } * d;
                self.cfg.breath_gain = (self.cfg.breath_gain as i32 + step).clamp(50, 200) as u8;
            }
            RowKind::BreathMax => {
                let step = if coarse { 10 } else { 1 } * d;
                self.cfg.breath_max = (self.cfg.breath_max as i32 + step).clamp(0, 127) as u8;
            }
            RowKind::BreathCurve => {
                let step = if coarse { 25 } else { 5 } * d;
                self.cfg.breath_curve = (self.cfg.breath_curve as i32 + step).clamp(-100, 100) as i8;
            }
            RowKind::BendFull => {
                let step = if coarse { 10 } else { 1 } * d;
                self.cfg.bend_full = (self.cfg.bend_full as i32 + step).clamp(40, 100) as u8;
            }
            RowKind::BendCurve => {
                let step = if coarse { 25 } else { 5 } * d;
                self.cfg.bend_curve = (self.cfg.bend_curve as i32 + step).clamp(-100, 100) as i8;
            }
            RowKind::Reference => {
                let step = if coarse { 5 } else { 1 } * d;
                self.tuning.a4 = (i32::from(self.tuning.a4) + step) as u16;
            }
            RowKind::Temperament => {
                let cur = Temperament::ALL.iter().position(|&t| t == self.tuning.temperament).unwrap_or(0) as i32;
                let next = (cur + d).rem_euclid(Temperament::ALL.len() as i32) as usize;
                self.tuning.temperament = Temperament::ALL[next];
            }
            RowKind::Root => self.tuning.root = (i32::from(self.tuning.root) + d).rem_euclid(12) as u8,
        }
        self.cfg = self.cfg.clamped();
        self.tuning = self.tuning.clamped();
        if self.cfg != before.0 {
            vec![Action::Controller(self.cfg)]
        } else if self.tuning != before.1 {
            vec![Action::Tuning(self.tuning)]
        } else {
            vec![]
        }
    }

    fn value_text(&self, kind: RowKind) -> String {
        let c = self.cfg;
        match kind {
            RowKind::Profile => c.profile.label().to_string(),
            RowKind::GlideMode => c.glide_mode.label().to_string(),
            RowKind::GlideThreshold => format!("CC 5 > {:>3}", c.glide_threshold),
            RowKind::GlideScale => format!("{}%", c.glide_scale),
            RowKind::BendEnabled => {
                if c.bend_enabled {
                    "On".into()
                } else {
                    "Off".into()
                }
            }
            RowKind::BendSource => c.bend_source.label().to_string(),
            RowKind::BendRange => {
                if c.bend_range_override == 0 {
                    "the sound's own".into()
                } else {
                    format!("±{} semitones", c.bend_range_override)
                }
            }
            RowKind::BendDeadzone => {
                if c.bend_deadzone == 0 {
                    "off".into()
                } else {
                    format!("{}%", c.bend_deadzone)
                }
            }
            RowKind::BreathSource => c.breath_source.label().to_string(),
            RowKind::BreathFloor => format!("{:>3} / 127", c.breath_floor),
            RowKind::BreathGain => format!("{}%", c.breath_gain),
            RowKind::BreathMax => format!("{:>3} / 127", c.breath_max),
            RowKind::BreathCurve => curve_text(c.breath_curve),
            RowKind::BendFull => format!("{}% of full travel", c.bend_full),
            RowKind::BendCurve => curve_text(c.bend_curve),
            RowKind::Reference => format!("{} Hz", self.tuning.a4),
            RowKind::Temperament => self.tuning.temperament.label().into(),
            RowKind::Root => ROOTS[usize::from(self.tuning.root % 12)].into(),
        }
    }

    /// Whether the setting does nothing as things are.
    fn idle(&self, kind: RowKind) -> bool {
        match kind {
            RowKind::BendSource
            | RowKind::BendRange
            | RowKind::BendDeadzone
            | RowKind::BendFull
            | RowKind::BendCurve => !self.cfg.bend_enabled,
            RowKind::GlideThreshold | RowKind::GlideScale => self.cfg.glide_mode == GlideMode::Off,
            RowKind::Root => self.tuning.temperament == Temperament::Equal,
            _ => false,
        }
    }

    pub(crate) fn render(&self, frame: &mut Frame, area: Rect, status: &Status, hits: &mut Vec<Hit>) {
        // The monitor takes what it needs, up to half the screen.
        let monitor_height = (status.inputs.len().max(1) as u16 + 4).min((area.height / 2).max(5));
        let [settings_area, monitor_area] =
            Layout::vertical([Constraint::Min(5), Constraint::Length(monitor_height)]).areas(area);
        let inner = put_panel(frame, settings_area, panel_with("Controller", self.cfg.profile.label()));
        let mut entries = Vec::new();
        for (row, kind) in ROWS.into_iter().enumerate() {
            entries.extend(kind.heading().map(Entry::Heading));
            let setting = Setting::new(kind.label(), self.value_text(kind));
            entries.push(Entry::Setting(row, Setting { idle: self.idle(kind), ..setting }));
        }
        settings(frame, inner, entries, self.row, hits);

        let first = match status.calibration.as_deref() {
            Some("rest") => Line::styled(
                " CALIBRATING 1/2: rest, hold the instrument as when playing, then press c (x cancels)",
                theme::ACCENT_STRONG,
            ),
            Some(_) => Line::styled(
                " CALIBRATING 2/2: blow as hard as you ever do, bend fully both ways, then press c (x cancels)",
                theme::ACCENT_STRONG,
            ),
            None => Line::styled(format!(" {}", self.cfg.profile.note()), theme::QUIET),
        };
        let mut lines = vec![first];
        // What is used comes first, so that a small screen shows it.
        let (used, ignored): (Vec<&Row>, Vec<&Row>) = status.inputs.iter().partition(|r| r.used);
        for row in used.into_iter().chain(ignored) {
            let raw = format!(" {:<18} {:>6}  {:>13}  ", row.input, row.raw, format!("{}..{}", row.low, row.high));
            let (style, outcome) = match row.used {
                true => (theme::LIVE, format!("{} {}", row.route, row.mapped)),
                false => (theme::FAINT, row.route.clone()),
            };
            let raw_style = if row.used { theme::TEXT } else { theme::FAINT };
            lines.push(Line::from(vec![Span::styled(raw, raw_style), Span::styled(outcome, style)]));
        }
        if status.inputs.is_empty() {
            lines.push(Line::styled(" Nothing has arrived yet: play a note.", theme::QUIET));
        }
        let more = format!("what arrives, its range, what becomes of it · {} events", status.midi_events);
        let inner = put_panel(frame, monitor_area, panel_with("Signal", more));
        frame.render_widget(Paragraph::new(lines), inner);
    }
}

fn curve_text(curve: i8) -> String {
    match curve {
        0 => "linear".into(),
        c => format!("{c:+} ({})", if c > 0 { "easier" } else { "finer at the start" }),
    }
}
