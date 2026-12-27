//! What every screen has around it, and the play screen (F1): engines, sounds, presets, the live
//! values and the command line.

use digiwinds_core::EngineKind;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph, Wrap};
use ratatui::Frame;

use crate::widgets::{fill, first_seen, hints, meter, panel, panel_with, put_panel, truncate, width};
use crate::{note_name, short_engine_name, theme, Console, Hit, Item, Screen, Status, Target};

/// Narrower, the play screen shows no presets and no messages.
const THREE_COLUMNS: u16 = 86;
/// Lines of messages under the presets, if there is room.
const MESSAGES: u16 = 7;

impl Console {
    /// Draw the whole console into the frame. Also records what the pointer can press
    /// ([`Console::mouse`]).
    pub fn render(&mut self, frame: &mut Frame, status: &Status) {
        let area = frame.area();
        let mut hits = Vec::new();
        let [top, tabs, body, footer] =
            Layout::vertical([Constraint::Length(1), Constraint::Length(1), Constraint::Min(6), Constraint::Length(1)])
                .areas(area);
        self.render_header(frame, top, status);
        self.render_tabs(frame, tabs, &mut hits);
        match self.screen {
            Screen::Play => self.render_play(frame, body, status, &mut hits),
            Screen::Effects => self.effects.render(frame, body, &mut hits),
            Screen::Presets => self.presets.render(frame, body, &mut hits),
            Screen::Devices => self.devices.render(frame, body, status, &mut hits),
            Screen::Controller => self.controller.render(frame, body, status, &mut hits),
        }
        hints(
            frame,
            footer,
            match self.screen {
                Screen::Play => &[
                    ("↑↓", "sound"),
                    ("←→", "engine"),
                    ("Alt+1-9", "preset"),
                    ("Space", "hear"),
                    ("+ -", "volume"),
                    ("/", "version"),
                    ("Esc", "silence"),
                    ("?", "help"),
                ],
                Screen::Effects => &[
                    ("↑↓", "setting"),
                    ("←→", "change"),
                    ("PgUp PgDn", "more"),
                    ("r", "the sound's own"),
                    ("Space", "hear"),
                    ("Esc", "play"),
                ],
                Screen::Presets => self.presets.hints(),
                Screen::Devices if self.devices.elsewhere.is_some() => &[("Space", "hear"), ("F1", "play")],
                Screen::Devices => &[
                    ("↑↓", "setting"),
                    ("←→", "change"),
                    ("Enter", "apply"),
                    ("Esc", "discard"),
                    ("r", "look again"),
                    ("Space", "hear"),
                ],
                Screen::Controller => &[
                    ("↑↓", "setting"),
                    ("←→", "change"),
                    ("c", "calibrate"),
                    ("r", "model's defaults"),
                    ("m", "clear signal"),
                    ("Space", "hear"),
                    ("Esc", "play"),
                ],
            },
        );
        if self.help && self.screen == Screen::Play {
            render_help(frame, area);
        }
        self.hits = hits;
    }

    fn render_header(&self, frame: &mut Frame, area: Rect, status: &Status) {
        let mut right = Vec::new();
        if self.recording {
            right.push(Span::styled("■ REC  ", theme::ALERT));
        }
        if self.pending {
            right.push(Span::styled("waiting to switch  ", theme::LIVE));
        }
        let audio = match status.sample_rate {
            0 => "audio starting.. ".into(),
            // The instrument in a page measures no more than this.
            rate if status.output_latency_ms == 0.0 => format!("{:.0} kHz ", rate as f32 / 1000.0),
            rate => format!(
                "{:.0} kHz · {} frames · {:.1} ms · load {:.0} % ",
                rate as f32 / 1000.0,
                status.frames,
                status.output_latency_ms,
                status.load_percent
            ),
        };
        let name = self.selection_name();
        let room = usize::from(area.width);
        let before = right.iter().map(|s| s.content.chars().count()).sum::<usize>() + name.chars().count() + 15;
        if before + audio.chars().count() < room {
            right.push(Span::styled(audio, theme::QUIET));
        }
        let used: usize = right.iter().map(|s| s.content.chars().count()).sum();
        let left = vec![
            Span::styled(" DigiWinds  ", theme::ACCENT_STRONG),
            Span::styled(truncate(&name, room.saturating_sub(used + 13)), theme::STRONG),
        ];
        frame.render_widget(Paragraph::new(Line::from(left)), area);
        frame.render_widget(Paragraph::new(Line::from(right).right_aligned()), area);
    }

    fn render_tabs(&self, frame: &mut Frame, area: Rect, hits: &mut Vec<Hit>) {
        let mut x = area.x;
        let mut spans = Vec::new();
        for (n, screen) in Screen::ALL.into_iter().enumerate() {
            let text = format!(" F{} {} ", n + 1, screen.label());
            let wide = width(&text);
            if x + wide > area.x + area.width {
                break;
            }
            hits.push(Hit { rect: Rect::new(x, area.y, wide, 1), target: Target::Tab(screen) });
            spans.push(Span::styled(text, if screen == self.screen { theme::CHOSEN } else { theme::QUIET }));
            spans.push(Span::raw(" "));
            x += wide + 1;
        }
        if self.parts > 1 {
            let text = format!(" Part {} of {} (p) ", self.part, self.parts);
            let wide = width(&text);
            if x + wide <= area.x + area.width {
                hits.push(Hit { rect: Rect::new(x, area.y, wide, 1), target: Target::Part });
                spans.push(Span::styled(text, theme::ACCENT_STRONG));
            }
        }
        frame.render_widget(Paragraph::new(Line::from(spans)), area);
    }

    fn render_play(&self, frame: &mut Frame, area: Rect, status: &Status, hits: &mut Vec<Hit>) {
        let [lists, meters, input] =
            Layout::vertical([Constraint::Min(3), Constraint::Length(3), Constraint::Length(3)]).areas(area);
        if area.width >= THREE_COLUMNS {
            let [engines, sounds, side] =
                Layout::horizontal([Constraint::Length(20), Constraint::Min(28), Constraint::Percentage(38)])
                    .areas(lists);
            self.render_engines(frame, engines, hits);
            self.render_sounds(frame, sounds, hits);
            let messages = if side.height >= MESSAGES * 2 { MESSAGES } else { 0 };
            let [presets, log] = Layout::vertical([Constraint::Min(3), Constraint::Length(messages)]).areas(side);
            self.presets.render_list(frame, presets, false, hits);
            if messages > 0 {
                self.render_messages(frame, log);
            }
        } else {
            let [engines, sounds] = Layout::horizontal([Constraint::Length(20), Constraint::Min(20)]).areas(lists);
            self.render_engines(frame, engines, hits);
            self.render_sounds(frame, sounds, hits);
        }
        self.render_live(frame, meters, status, hits);

        let inner = put_panel(frame, input, panel(truncate(&self.message, area.width.saturating_sub(6).into())));
        let mut prompt = vec![Span::styled(" ▶ ", theme::ACCENT_STRONG), Span::raw(self.input.as_str())];
        prompt.push(Span::styled("_", theme::ACCENT));
        if self.input.is_empty() {
            prompt.push(Span::styled(" a number or a name chooses a sound", theme::FAINT));
        }
        frame.render_widget(Paragraph::new(Line::from(prompt)), inner);
    }

    fn render_engines(&self, frame: &mut Frame, area: Rect, hits: &mut Vec<Hit>) {
        let inner = put_panel(frame, area, panel_with("Engine", "e n"));
        for (i, engine) in EngineKind::ALL.into_iter().enumerate().take(inner.height.into()) {
            let rect = Rect { y: inner.y + i as u16, height: 1, ..inner };
            hits.push(Hit { rect, target: Target::Engine(i) });
            put_row(frame, rect, i as u16 + 1, short_engine_name(engine), engine == self.settings.engine);
        }
    }

    fn render_sounds(&self, frame: &mut Frame, area: Rect, hits: &mut Vec<Hit>) {
        let items = self.items();
        let block = match self.settings.engine {
            EngineKind::Ewi => panel_with("Programs", "n"),
            e => panel_with(format!("{} sounds", e.name()), "n"),
        };
        let inner = put_panel(frame, area, block);
        if items.is_empty() {
            let text = "No bank is loaded: start with --bank, or send a patch from the editor.";
            frame.render_widget(Paragraph::new(text).style(theme::QUIET).wrap(Wrap { trim: true }), inner);
        }
        let selected = items.iter().position(|i| i.selected).unwrap_or(0);
        let start = first_seen(selected, items.len(), inner.height.into());
        for (n, Item { number, name, selected }) in items.iter().skip(start).take(inner.height.into()).enumerate() {
            let rect = Rect { y: inner.y + n as u16, height: 1, ..inner };
            hits.push(Hit { rect, target: Target::Item(*number) });
            put_row(frame, rect, *number, name, *selected);
        }
    }

    fn render_messages(&self, frame: &mut Frame, area: Rect) {
        let inner = put_panel(frame, area, panel("Messages"));
        let first = self.log.len().saturating_sub(inner.height.into());
        let lines: Vec<Line> = self
            .log
            .iter()
            .skip(first)
            .map(|line| Line::raw(format!(" {}", truncate(line, usize::from(inner.width).saturating_sub(2)))))
            .collect();
        frame.render_widget(Paragraph::new(lines).style(theme::QUIET), inner);
    }

    fn render_live(&self, frame: &mut Frame, area: Rect, status: &Status, hits: &mut Vec<Hit>) {
        let mut more = vec![if status.midi_port.is_empty() { "no input" } else { &status.midi_port }.to_string()];
        more.push(format!("{} events", status.midi_events));
        if status.timing_locked {
            more.push(format!("+{:.1} ms", status.midi_delay_ms));
        }
        for (count, what) in
            [(status.midi_late, "late"), (status.dropped, "dropped"), (status.restarts.into(), "audio restarts")]
        {
            if count > 0 {
                more.push(format!("{count} {what}"));
            }
        }
        let inner = put_panel(frame, area, panel_with("MIDI", more.join(" · ")));
        let [breath, note, hear, volume] = Layout::horizontal([
            Constraint::Percentage(40),
            Constraint::Length(12),
            Constraint::Length(10),
            Constraint::Min(18),
        ])
        .areas(inner);
        // A gauge with its name before it; returns where the gauge is.
        let gauge = |frame: &mut Frame, area: Rect, name: String, share: f32, lit| {
            let [label, bar] =
                Layout::horizontal([Constraint::Length(width(&name) + 1), Constraint::Min(4)]).areas(area);
            frame.render_widget(Paragraph::new(name), label);
            let squares = bar.width.saturating_sub(1);
            frame.render_widget(Paragraph::new(meter(share, squares.into(), lit)), bar);
            Rect { width: squares, ..bar }
        };
        let lit = if status.breath <= self.settings.floor { theme::FAINT } else { theme::LIVE };
        gauge(frame, breath, format!(" Breath {:>3}", status.breath), f32::from(status.breath) / 127.0, lit);
        let (name, style) = match status.note {
            Some(note) => (note_name(note), theme::LIVE),
            None => ("-".into(), theme::FAINT),
        };
        let name = vec![Span::raw(" Note "), Span::styled(name, style)];
        frame.render_widget(Paragraph::new(Line::from(name)), note);
        hits.push(Hit { rect: hear, target: Target::Hear });
        frame.render_widget(Paragraph::new("[ hear ]").style(theme::ACCENT_STRONG), hear);
        let share = f32::from(self.settings.volume) / 100.0;
        let rect = gauge(frame, volume, format!("Volume {:>3}", self.settings.volume), share, theme::ACCENT);
        hits.push(Hit { rect, target: Target::Volume });
    }
}

fn put_row(frame: &mut Frame, area: Rect, number: u16, name: &str, selected: bool) {
    let mark = if selected { "▶" } else { " " };
    let style = if selected { theme::CHOSEN } else { theme::TEXT };
    let text = fill(&format!("{mark}{number:>4}  {name}"), area.width.into());
    frame.render_widget(Paragraph::new(text).style(style), area);
}

const HELP: [(&str, &str); 21] = [
    ("", "Type, then Enter"),
    ("3", "sound 3 (EWI: program 3)"),
    ("fl", "a sound by its name (the flute)"),
    ("e 2", "engine 2; e alone: the next one"),
    ("v 80", "volume, 0 to 100"),
    ("f 26", "breath floor: what the controller sends at rest"),
    ("r / t", "record a take or stop / play the newest one"),
    ("a / a 0 / a 1", "hear it / hear what is chosen: off, on"),
    ("p 2", "show and change part 2; p alone: the next one"),
    ("w 1 / w 0", "change sounds once you rest / at once"),
    ("w / x", "a waiting change: now / give it up"),
    ("q", "quit"),
    ("", "At once"),
    ("↑ ↓ PgUp PgDn", "sounds"),
    ("← → Tab", "engines"),
    ("/", "the next version of this sound"),
    ("Alt+1 to Alt+0", "presets, on every screen"),
    ("Space + -", "hear it, volume"),
    ("Esc", "clear the line; on an empty line: silence"),
    ("", "Game controller"),
    ("D-pad, LB RB", "move, screens; A apply, X hear, B silence"),
];

fn render_help(frame: &mut Frame, area: Rect) {
    let w = 68.min(area.width);
    let h = (HELP.len() as u16 + 2).min(area.height);
    let popup = Rect::new(area.x + (area.width - w) / 2, area.y + (area.height - h) / 2, w, h);
    let line = |(keys, what): (&'static str, &'static str)| match keys {
        "" => Line::styled(format!(" {what}"), theme::ACCENT),
        keys => Line::from(vec![Span::styled(format!("   {keys:<15}"), theme::STRONG), Span::raw(what)]),
    };
    frame.render_widget(Clear, popup);
    let inner = put_panel(frame, popup, panel_with("Help", "? closes it"));
    frame.render_widget(Paragraph::new(HELP.map(line).to_vec()), inner);
}
