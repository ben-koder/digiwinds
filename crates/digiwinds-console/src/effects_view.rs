//! The effects screen (F2): the stereo effects every engine shares. Chorus, delay and reverb are those
//! of the EWI4000s; the room, ping-pong, drive and tone go beyond it.

use digiwinds_core::{FxMode, FxParams, FX_PRESETS};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::widgets::{Paragraph, Wrap};
use ratatui::Frame;

use crate::widgets::{balance, bar, panel_with, put_panel, settings, Entry, Setting, Spot};
use crate::{theme, Action, Hit, Key};

const STEP_FINE: i32 = 4;
const STEP_COARSE: i32 = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RowKind {
    Mode,
    Preset,
    ChorusOn,
    ChorusRate,
    ChorusDepth,
    ChorusWet,
    ChorusFeedback,
    DelayLevel,
    DelayTime,
    DelayFeedback,
    DelayDamp,
    ReverbLevel,
    ReverbTime,
    ReverbDamp,
    ReverbDensity,
    RoomMix,
    DelayPingPong,
    Drive,
    Tone,
}

const ROWS: [RowKind; 19] = [
    RowKind::Mode,
    RowKind::Preset,
    RowKind::ChorusOn,
    RowKind::ChorusRate,
    RowKind::ChorusDepth,
    RowKind::ChorusWet,
    RowKind::ChorusFeedback,
    RowKind::DelayLevel,
    RowKind::DelayTime,
    RowKind::DelayFeedback,
    RowKind::DelayDamp,
    RowKind::ReverbLevel,
    RowKind::ReverbTime,
    RowKind::ReverbDamp,
    RowKind::ReverbDensity,
    RowKind::RoomMix,
    RowKind::DelayPingPong,
    RowKind::Drive,
    RowKind::Tone,
];

impl RowKind {
    fn label(self) -> &'static str {
        match self {
            RowKind::Mode => "Effects",
            RowKind::Preset => "Style",
            RowKind::ChorusOn => "Chorus",
            RowKind::ChorusRate => "Rate",
            RowKind::ChorusDepth => "Depth",
            RowKind::ChorusWet => "Mix",
            RowKind::ChorusFeedback => "Feedback",
            RowKind::DelayLevel => "Level",
            RowKind::DelayTime => "Time",
            RowKind::DelayFeedback => "Feedback",
            RowKind::DelayDamp => "Damping",
            RowKind::ReverbLevel => "Level",
            RowKind::ReverbTime => "Time",
            RowKind::ReverbDamp => "Damping",
            RowKind::ReverbDensity => "Density",
            RowKind::RoomMix => "Stereo room",
            RowKind::DelayPingPong => "Ping-pong",
            RowKind::Drive => "Warm drive",
            RowKind::Tone => "Tone",
        }
    }

    /// The heading above this row, if it begins a group.
    fn heading(self) -> Option<&'static str> {
        match self {
            RowKind::Mode => Some("Rack"),
            RowKind::ChorusOn => Some("Chorus"),
            RowKind::DelayLevel => Some("Delay"),
            RowKind::ReverbLevel => Some("Reverb"),
            RowKind::RoomMix => Some("Room and colour"),
            _ => None,
        }
    }
}

pub(crate) struct EffectsView {
    params: FxParams,
    preset_idx: usize,
    row: usize,
}

impl EffectsView {
    pub(crate) fn new() -> Self {
        Self { params: FxParams::default(), preset_idx: 0, row: 0 }
    }

    pub(crate) fn params(&self) -> FxParams {
        self.params
    }

    pub(crate) fn set_params(&mut self, params: FxParams) {
        self.params = params;
        if let Some(i) = FX_PRESETS.iter().position(|p| p.params == params) {
            self.preset_idx = i;
        }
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
                RowKind::ChorusOn | RowKind::Mode | RowKind::Preset => self.adjust(self.row, 1, false),
                _ => vec![Action::Audition],
            },
            Key::Char(' ') => vec![Action::Audition],
            Key::Char('r' | 'R') => {
                self.preset_idx = 0;
                self.params = FX_PRESETS[0].params;
                vec![Action::Fx(self.params)]
            }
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
        let step = if coarse { STEP_COARSE } else { STEP_FINE } * dir.signum();
        let before = self.params;
        match ROWS[row] {
            RowKind::Mode => {
                let cur = FxMode::ALL.iter().position(|&m| m == self.params.mode).unwrap_or(0) as i32;
                let next = (cur + dir.signum()).rem_euclid(FxMode::ALL.len() as i32) as usize;
                self.params.mode = FxMode::ALL[next];
            }
            RowKind::Preset => {
                let len = FX_PRESETS.len() as i32;
                self.preset_idx = (self.preset_idx as i32 + dir.signum()).rem_euclid(len) as usize;
                self.params = FX_PRESETS[self.preset_idx].params;
            }
            kind => {
                // Editing any individual effect automatically engages the shared Custom rack.
                self.params.mode = FxMode::Custom;
                match kind {
                    RowKind::ChorusOn => self.params.chorus_on = !self.params.chorus_on,
                    RowKind::ChorusRate => self.params.chorus_rate = add_u8(self.params.chorus_rate, step),
                    RowKind::ChorusDepth => self.params.chorus_depth = add_u8(self.params.chorus_depth, step),
                    RowKind::ChorusWet => self.params.chorus_wet = add_u8(self.params.chorus_wet, step),
                    RowKind::ChorusFeedback => self.params.chorus_feedback = add_u8(self.params.chorus_feedback, step),
                    RowKind::DelayLevel => self.params.delay_level = add_u8(self.params.delay_level, step),
                    RowKind::DelayTime => self.params.delay_time = add_u8(self.params.delay_time, step),
                    RowKind::DelayFeedback => self.params.delay_feedback = add_u8(self.params.delay_feedback, step),
                    RowKind::DelayDamp => self.params.delay_damp = add_u8(self.params.delay_damp, step),
                    RowKind::ReverbLevel => self.params.reverb_level = add_u8(self.params.reverb_level, step),
                    RowKind::ReverbTime => self.params.reverb_time = add_u8(self.params.reverb_time, step),
                    RowKind::ReverbDamp => self.params.reverb_damp = add_u8(self.params.reverb_damp, step),
                    RowKind::ReverbDensity => self.params.reverb_density = add_u8(self.params.reverb_density, step),
                    RowKind::RoomMix => self.params.room_mix = add_u8(self.params.room_mix, step),
                    RowKind::DelayPingPong => self.params.delay_ping_pong = add_u8(self.params.delay_ping_pong, step),
                    RowKind::Drive => self.params.drive = add_u8(self.params.drive, step),
                    RowKind::Tone => {
                        self.params.tone = (self.params.tone as i32 + step).clamp(-64, 63) as i8;
                    }
                    RowKind::Mode | RowKind::Preset => {}
                }
            }
        }
        if self.params != before {
            vec![Action::Fx(self.params)]
        } else {
            vec![]
        }
    }

    fn value_text(&self, kind: RowKind) -> String {
        let p = &self.params;
        let level = |v: u8| match v {
            0 => format!("{}  off", bar(0, 127)),
            v => format!("{}  {v:>3}", bar(v, 127)),
        };
        let value = |v: u8| format!("{}  {v:>3}", bar(v, 127));
        match kind {
            RowKind::Mode => p.mode.label().to_string(),
            RowKind::Preset => match FX_PRESETS.iter().find(|pr| pr.params == *p) {
                Some(found) => found.name.to_string(),
                None => format!("{} (changed)", FX_PRESETS[self.preset_idx].name),
            },
            RowKind::ChorusOn => if p.chorus_on { "On" } else { "Off" }.into(),
            RowKind::ChorusRate => value(p.chorus_rate),
            RowKind::ChorusDepth => value(p.chorus_depth),
            RowKind::ChorusWet => value(p.chorus_wet),
            RowKind::ChorusFeedback => value(p.chorus_feedback),
            RowKind::DelayLevel => level(p.delay_level),
            RowKind::DelayTime => {
                let ms = (20.0 + (p.delay_time as f32 / 127.0) * 750.0).round() as u32;
                format!("{} ({ms} ms)", value(p.delay_time))
            }
            RowKind::DelayFeedback => value(p.delay_feedback),
            RowKind::DelayDamp => value(p.delay_damp),
            RowKind::ReverbLevel => level(p.reverb_level),
            RowKind::ReverbTime => value(p.reverb_time),
            RowKind::ReverbDamp => value(p.reverb_damp),
            RowKind::ReverbDensity => value(p.reverb_density),
            RowKind::RoomMix => level(p.room_mix),
            RowKind::DelayPingPong => level(p.delay_ping_pong),
            RowKind::Drive => level(p.drive),
            RowKind::Tone => format!("{} {:+}", balance(p.tone), p.tone),
        }
    }

    pub(crate) fn render(&self, frame: &mut Frame, area: Rect, hits: &mut Vec<Hit>) {
        let [list, note] = Layout::vertical([Constraint::Min(4), Constraint::Length(2)]).areas(area);
        let inner = put_panel(frame, list, panel_with("Effects", self.value_text(RowKind::Mode)));
        let idle = self.params.mode != FxMode::Custom;
        let mut entries = Vec::new();
        for (row, kind) in ROWS.into_iter().enumerate() {
            entries.extend(kind.heading().map(Entry::Heading));
            let idle = idle && !matches!(kind, RowKind::Mode | RowKind::Preset);
            entries.push(Entry::Setting(row, Setting { idle, ..Setting::new(kind.label(), self.value_text(kind)) }));
        }
        settings(frame, inner, entries, self.row, hits);
        let text = match self.params.mode {
            FxMode::Default => {
                " The effects that belong to each sound. Change any value, or the style, for effects of your own."
            }
            FxMode::Dry => " No effects at all, neither the sound's nor these.",
            FxMode::Custom => " These effects are used with every sound, in place of the sound's own.",
        };
        frame.render_widget(Paragraph::new(text).style(theme::QUIET).wrap(Wrap { trim: false }), note);
    }
}

fn add_u8(v: u8, delta: i32) -> u8 {
    (v as i32 + delta).clamp(0, 127) as u8
}
