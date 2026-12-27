//! The device screen (F4): choose the audio API and output, buffer size, sample rate, MIDI input
//! and MIDI timing delay, then apply them to the running engine.

use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::Line;
use ratatui::widgets::{Paragraph, Wrap};
use ratatui::Frame;

use crate::widgets::{button, panel, panel_with, put_panel, settings, Entry, Setting, Spot};
use crate::{
    theme, Action, DeviceCatalog, DeviceSettings, Hit, Key, Status, Target, AUTO_BUFFER, BUFFERS, MIDI_DELAYS_US, RATES,
};

pub(crate) const VALUE_ROWS: usize = 6;
const APPLY_ROW: usize = VALUE_ROWS;
const REFRESH_ROW: usize = VALUE_ROWS + 1;
pub(crate) const ROWS: usize = VALUE_ROWS + 2;
const LABELS: [&str; VALUE_ROWS] =
    ["Audio API", "Output device", "Buffer", "Sample rate", "MIDI input", "MIDI timing delay"];

/// A selectable value: what is stored in the settings, and what is shown.
type Choice = (String, String);

pub(crate) struct DevicesView {
    catalog: DeviceCatalog,
    applied: DeviceSettings,
    draft: DeviceSettings,
    row: usize,
    /// Where the devices are chosen, if not here: then this screen only tells what is in use.
    pub(crate) elsewhere: Option<&'static str>,
    /// Result of the last apply, or a hint.
    pub(crate) status: String,
}

impl DevicesView {
    pub(crate) fn new() -> Self {
        Self {
            catalog: DeviceCatalog::default(),
            applied: DeviceSettings::default(),
            draft: DeviceSettings::default(),
            row: 0,
            elsewhere: None,
            status: "Choose, then Enter: the engine restarts with the new settings.".into(),
        }
    }

    pub(crate) fn set_catalog(&mut self, catalog: DeviceCatalog) {
        self.catalog = catalog;
    }

    /// The settings the engine runs with now; the draft restarts from them.
    pub(crate) fn set_applied(&mut self, settings: DeviceSettings) {
        self.draft = settings.clone();
        self.applied = settings;
    }

    pub(crate) fn settings(&self) -> &DeviceSettings {
        &self.applied
    }

    pub(crate) fn dirty(&self) -> bool {
        self.draft != self.applied
    }

    pub(crate) fn focus(&mut self, row: usize) {
        self.row = row.min(ROWS - 1);
    }

    fn is_asio(&self) -> bool {
        self.catalog.host(&self.draft.host).is_some_and(|h| h.name.eq_ignore_ascii_case("asio"))
    }

    fn choices(&self, row: usize) -> Vec<Choice> {
        let mut out: Vec<Choice> = match row {
            0 => std::iter::once((String::new(), format!("default ({})", self.catalog.default_host)))
                .chain(self.catalog.hosts.iter().map(|h| (h.name.clone(), h.name.clone())))
                .collect(),
            1 => {
                let devices = self.catalog.host(&self.draft.host).map(|h| h.outputs.clone()).unwrap_or_default();
                // ASIO has no default device: one must be chosen.
                let default = (!self.is_asio()).then(|| (String::new(), "default device".to_string()));
                default.into_iter().chain(devices.into_iter().map(|d| (d.clone(), d))).collect()
            }
            2 => std::iter::once((AUTO_BUFFER.to_string(), "automatic (smallest that works)".to_string()))
                .chain(BUFFERS.iter().map(|&b| (b.to_string(), format!("{b} frames, kept as it is"))))
                .collect(),
            3 => RATES
                .iter()
                .map(|&r| {
                    (
                        r.to_string(),
                        if r == 0 { "automatic (48000 Hz if possible)".to_string() } else { format!("{r} Hz") },
                    )
                })
                .collect(),
            4 => self.catalog.midi_choices(),
            _ => MIDI_DELAYS_US
                .iter()
                .map(|d| match d {
                    None => (String::new(), "automatic (smallest delay that works)".to_string()),
                    Some(us) => (us.to_string(), format!("fixed: one period + {} ms", *us as f32 / 1000.0)),
                })
                .collect(),
        };
        let current = self.value(row);
        if !out.iter().any(|(v, _)| *v == current) {
            let label = match (row, current.strip_prefix("ble:")) {
                (2, _) => format!("{current} frames"),
                (4, Some(name)) => format!("BLE-MIDI \"{name}\""),
                _ => format!("{current} (not found)"),
            };
            out.insert(
                if row == 2 {
                    out.partition_point(|(v, _)| v.parse::<u32>().unwrap_or(0) < current.parse().unwrap_or(0))
                } else {
                    0
                },
                (current, label),
            );
        }
        out
    }

    fn value(&self, row: usize) -> String {
        value_of(&self.draft, row)
    }

    fn set_value(&mut self, row: usize, value: &str) {
        match row {
            0 => {
                self.draft.host = value.to_string();
                // The outputs belong to the API: ASIO needs one chosen, the others use their default.
                self.draft.output = if self.is_asio() {
                    self.catalog.host(value).and_then(|h| h.outputs.first().cloned()).unwrap_or_default()
                } else {
                    String::new()
                };
            }
            1 => self.draft.output = value.to_string(),
            2 => self.draft.buffer = value.parse().unwrap_or(self.draft.buffer),
            3 => self.draft.rate = value.parse().unwrap_or(0),
            4 => self.draft.midi = value.to_string(),
            _ => self.draft.midi_delay_us = value.parse().ok(),
        }
    }

    pub(crate) fn cycle(&mut self, row: usize, delta: i32) {
        if row >= VALUE_ROWS {
            return;
        }
        let choices = self.choices(row);
        let current = self.value(row);
        let i = choices.iter().position(|(v, _)| *v == current).unwrap_or(0) as i32;
        let next = (i + delta).clamp(0, choices.len() as i32 - 1) as usize;
        if next as i32 != i {
            let value = choices[next].0.clone();
            self.set_value(row, &value);
        }
    }

    fn label(&self, row: usize) -> String {
        let current = self.value(row);
        self.choices(row).into_iter().find(|(v, _)| *v == current).map(|(_, l)| l).unwrap_or(current)
    }

    pub(crate) fn apply(&mut self) -> Vec<Action> {
        self.status = "Restarting the engine..".into();
        vec![Action::ApplyDevices(self.draft.clone())]
    }

    pub(crate) fn key(&mut self, key: Key) -> Vec<Action> {
        match key {
            Key::Char(' ') => return vec![Action::Audition],
            _ if self.elsewhere.is_some() => {}
            Key::Up => self.row = self.row.saturating_sub(1),
            Key::Down | Key::Tab => self.row = (self.row + 1).min(ROWS - 1),
            Key::Left => self.cycle(self.row, -1),
            Key::Right => self.cycle(self.row, 1),
            Key::Enter if self.row == REFRESH_ROW => return vec![Action::RefreshDevices],
            Key::Enter => return self.apply(),
            Key::Char('r' | 'R') => return vec![Action::RefreshDevices],
            Key::Esc => {
                self.draft = self.applied.clone();
                self.status = "Changes discarded.".into();
            }
            _ => {}
        }
        vec![]
    }

    pub(crate) fn press(&mut self, row: usize, spot: Spot) {
        self.focus(row);
        match spot {
            Spot::Row => {}
            Spot::Less => self.cycle(row, -1),
            Spot::Value | Spot::More => self.cycle(row, 1),
        }
    }

    pub(crate) fn press_apply(&mut self) -> Vec<Action> {
        self.focus(APPLY_ROW);
        self.apply()
    }

    pub(crate) fn press_refresh(&mut self) -> Vec<Action> {
        self.focus(REFRESH_ROW);
        vec![Action::RefreshDevices]
    }

    pub(crate) fn scroll(&mut self, row: usize, delta: i32) {
        self.focus(row);
        self.cycle(row, delta);
    }

    pub(crate) fn render(&self, frame: &mut Frame, area: Rect, status: &Status, hits: &mut Vec<Hit>) {
        if let Some(place) = self.elsewhere {
            return self.render_info(frame, area, status, place);
        }
        let [list, info] = Layout::vertical([Constraint::Length(ROWS as u16 + 2), Constraint::Min(3)]).areas(area);
        let block = if self.dirty() { panel_with("Devices", "changed, not applied") } else { panel("Devices") };
        let inner = put_panel(frame, list, block);
        let entries = LABELS.iter().enumerate().map(|(row, label)| {
            let changed = self.value(row) != value_of(&self.applied, row);
            Entry::Setting(row, Setting { changed, ..Setting::new(label, self.label(row)) })
        });
        settings(
            frame,
            Rect { height: inner.height.min(VALUE_ROWS as u16), ..inner },
            entries.collect(),
            self.row,
            hits,
        );
        let below = Rect { x: inner.x + 1, y: inner.y + VALUE_ROWS as u16 + 1, height: 1, ..inner };
        if below.y < inner.y + inner.height {
            let style = |row| if self.row == row { theme::CHOSEN } else { theme::ACCENT_STRONG };
            let apply = "[ Apply & restart engine ]";
            let used = button(frame, below, apply, style(APPLY_ROW), Target::Apply, hits) + 2;
            let rest = Rect { x: below.x + used, width: below.width.saturating_sub(used + 1), ..below };
            button(frame, rest, "[ Refresh device list ]", style(REFRESH_ROW), Target::Refresh, hits);
        }

        self.render_info(frame, info, status, &self.status);
    }

    fn render_info(&self, frame: &mut Frame, info: Rect, status: &Status, first: &str) {
        let mut text = vec![Line::styled(first.to_string(), theme::ACCENT)];
        text.extend(self.running_lines(status));
        let inner = put_panel(frame, info, panel("In use"));
        let inner = Rect { x: inner.x + 1, width: inner.width.saturating_sub(2), ..inner };
        frame.render_widget(Paragraph::new(text).wrap(Wrap { trim: true }), inner);
    }

    fn running_lines(&self, status: &Status) -> Vec<Line<'static>> {
        let mut lines = Vec::new();
        if status.sample_rate == 0 {
            lines.push(Line::raw("Audio starting.."));
            return lines;
        }
        let period_ms = status.frames as f32 * 1000.0 / status.sample_rate as f32;
        let mut audio = vec![status.audio_host.clone(), status.audio_device.clone()];
        audio.retain(|name| !name.is_empty());
        audio.push(format!("{} Hz", status.sample_rate));
        audio.push(format!("{} frames ({period_ms:.1} ms)", status.frames));
        // The instrument in a page measures no more than this.
        if status.output_latency_ms > 0.0 {
            audio.push(format!("output latency {:.1} ms", status.output_latency_ms));
        }
        lines.push(Line::raw(format!("Audio  {}", audio.join(" · "))));
        if status.xruns > 0 {
            lines.push(Line::styled(format!("       {} dropouts with this buffer", status.xruns), theme::ALERT));
        }
        lines.push(Line::raw(format!(
            "MIDI   {} · {} events{}",
            if status.midi_port.is_empty() { "none" } else { status.midi_port.as_str() },
            status.midi_events,
            if status.dropped > 0 { format!(" · {} dropped", status.dropped) } else { String::new() }
        )));
        if status.midi_port == "browser" {
            return lines;
        }
        let timing = if !status.timing_locked {
            "Timing  being measured (about a second after the audio starts)".to_string()
        } else if status.midi_delay_auto {
            format!(
                "Timing  events keep their exact spacing, delayed {:.1} ms (found automatically; one {:.1} ms period + the link's jitter)",
                status.midi_delay_ms, period_ms
            )
        } else {
            format!(
                "Timing  events keep their exact spacing, delayed {:.1} ms (fixed: one {:.1} ms period + margin) · {} arrived too late",
                status.midi_delay_ms, period_ms, status.midi_late
            )
        };
        lines.push(Line::raw(timing));
        if status.midi_late > 0 {
            let advice = if status.midi_delay_auto {
                "Some events came later than the delay can follow (a very slow or busy MIDI link); they were played at once."
            } else {
                "Late events: raise the fixed margin (BLE needs 10-15 ms), or choose automatic."
            };
            lines.push(Line::styled(advice, theme::ALERT));
        }
        if status.audio_host.eq_ignore_ascii_case("wasapi") && period_ms >= 5.0 {
            lines.push(Line::styled(
                "WASAPI shared mode works in ~10 ms periods whatever the buffer; choose ASIO for lower latency.",
                theme::QUIET,
            ));
        }
        lines
    }
}

fn value_of(d: &DeviceSettings, row: usize) -> String {
    match row {
        0 => d.host.clone(),
        1 => d.output.clone(),
        2 => d.buffer.to_string(),
        3 => d.rate.to_string(),
        4 => d.midi.clone(),
        _ => d.midi_delay_us.map(|us| us.to_string()).unwrap_or_default(),
    }
}
