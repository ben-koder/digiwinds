//! What the screens are made of: panels, rows of a list, settings with their arrows, meters and the
//! hints at the bottom. A screen says what there is; how it looks is decided here.

use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Paragraph};
use ratatui::Frame;

use crate::{theme, Hit, Target};

/// Room for a setting's name.
const LABEL: u16 = 18;
/// From this width on, settings that do not fit below each other stand in two columns.
const TWO_COLUMNS: u16 = 84;
const BAR: usize = 12;

pub(crate) fn panel(title: impl Into<String>) -> Block<'static> {
    Block::bordered().border_style(theme::FAINT).title(Line::styled(format!(" {} ", title.into()), theme::TITLE))
}

/// A panel with something to add to its title.
pub(crate) fn panel_with(title: impl Into<String>, more: impl Into<String>) -> Block<'static> {
    let title = vec![
        Span::styled(format!(" {} ", title.into()), theme::TITLE),
        Span::styled(format!("{} ", more.into()), theme::QUIET),
    ];
    Block::bordered().border_style(theme::FAINT).title(Line::from(title))
}

/// Draws the panel and returns what is inside.
pub(crate) fn put_panel(frame: &mut Frame, area: Rect, block: Block) -> Rect {
    let inner = block.inner(area);
    frame.render_widget(block, area);
    inner
}

pub(crate) fn width(text: &str) -> u16 {
    Line::raw(text).width() as u16
}

pub(crate) fn truncate(text: &str, width: usize) -> String {
    if text.chars().count() <= width {
        return text.to_string();
    }
    format!("{}..", text.chars().take(width.saturating_sub(2)).collect::<String>())
}

/// `text` over the whole width, so that a chosen row is a bar.
pub(crate) fn fill(text: &str, width: usize) -> String {
    let text = truncate(text, width);
    let gap = width.saturating_sub(text.chars().count());
    format!("{text}{}", " ".repeat(gap))
}

/// Which of `count` rows to begin with, so that `focus` is seen among `visible` rows.
pub(crate) fn first_seen(focus: usize, count: usize, visible: usize) -> usize {
    focus.saturating_sub(visible / 2).min(count.saturating_sub(visible))
}

/// A bar of squares: `share` from 0 to 1 of them are lit.
pub(crate) fn meter(share: f32, squares: usize, lit: Style) -> Line<'static> {
    let on = ((share.clamp(0.0, 1.0) * squares as f32).round() as usize).min(squares);
    Line::from(vec![Span::styled("■".repeat(on), lit), Span::styled("·".repeat(squares - on), theme::FAINT)])
}

/// The same for a value among text.
pub(crate) fn bar(value: u8, of: u8) -> String {
    let on = (usize::from(value) * BAR + usize::from(of) / 2) / usize::from(of.max(1));
    format!("{}{}", "■".repeat(on.min(BAR)), "·".repeat(BAR - on.min(BAR)))
}

/// A bar around its middle, for -64 to 63.
pub(crate) fn balance(value: i8) -> String {
    let at = ((i32::from(value) + 64) * BAR as i32 / 127).clamp(0, BAR as i32) as usize;
    (0..=BAR)
        .map(|i| {
            if i == at {
                '■'
            } else if i == BAR / 2 {
                '│'
            } else {
                '·'
            }
        })
        .collect()
}

/// Keys with what they do, as many as fit.
pub(crate) fn hints(frame: &mut Frame, area: Rect, hints: &[(&str, &str)]) {
    let mut spans = Vec::new();
    let mut used = 0;
    for (key, what) in hints {
        let wide = width(key) + width(what) + 4;
        if used + wide > area.width + 2 {
            break;
        }
        used += wide;
        spans.push(Span::styled(format!(" {key}"), theme::ACCENT_STRONG));
        spans.push(Span::styled(format!(" {what}  "), theme::QUIET));
    }
    frame.render_widget(Paragraph::new(Line::from(spans)), area);
}

/// A button of text; returns the width it takes.
pub(crate) fn button(
    frame: &mut Frame,
    at: Rect,
    text: &str,
    style: Style,
    target: Target,
    hits: &mut Vec<Hit>,
) -> u16 {
    let rect = Rect { width: width(text).min(at.width), height: 1.min(at.height), ..at };
    hits.push(Hit { rect, target });
    frame.render_widget(Paragraph::new(Span::styled(text.to_string(), style)), rect);
    rect.width
}

/// Which part of a setting's row was pressed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Spot {
    Row,
    Less,
    Value,
    More,
}

pub(crate) struct Setting {
    pub label: &'static str,
    pub value: String,
    /// It has no effect as things are.
    pub idle: bool,
    /// It differs from what is in use.
    pub changed: bool,
}

impl Setting {
    pub(crate) fn new(label: &'static str, value: String) -> Self {
        Self { label, value, idle: false, changed: false }
    }
}

pub(crate) enum Entry {
    Heading(&'static str),
    Setting(usize, Setting),
}

/// Settings with arrows, `focus` being the one the keys change. What does not fit scrolls.
pub(crate) fn settings(frame: &mut Frame, area: Rect, entries: Vec<Entry>, focus: usize, hits: &mut Vec<Hit>) {
    let tall = usize::from(area.height);
    if tall == 0 {
        return;
    }
    let mut columns = vec![entries];
    if area.width >= TWO_COLUMNS && columns[0].len() > tall {
        let middle = columns[0].len().div_ceil(2);
        let heading = |(_, e): &(usize, &Entry)| matches!(e, Entry::Heading(_));
        let headings = columns[0].iter().enumerate().filter(heading).map(|(i, _)| i);
        if let Some(at) = headings.min_by_key(|i| i.abs_diff(middle)).filter(|at| *at > 0) {
            let second = columns[0].split_off(at);
            columns.push(second);
        }
    }
    let wide = area.width / columns.len() as u16;
    for (n, column) in columns.into_iter().enumerate() {
        let area = Rect { x: area.x + n as u16 * wide, width: wide, ..area };
        let at = column.iter().position(|e| matches!(e, Entry::Setting(i, _) if *i == focus)).unwrap_or(0);
        let start = first_seen(at, column.len(), tall);
        for (line, entry) in column.into_iter().skip(start).take(tall).enumerate() {
            let area = Rect { y: area.y + line as u16, height: 1, ..area };
            match entry {
                Entry::Heading(name) => {
                    frame.render_widget(Paragraph::new(Line::styled(format!(" {name}"), theme::ACCENT)), area);
                }
                Entry::Setting(row, setting) => put_setting(frame, area, row, setting, row == focus, hits),
            }
        }
    }
}

fn put_setting(frame: &mut Frame, area: Rect, row: usize, setting: Setting, focused: bool, hits: &mut Vec<Hit>) {
    let value = truncate(&setting.value, usize::from(area.width.saturating_sub(LABEL + 6)));
    let long = width(&value);
    let from = area.x + LABEL + 2;
    let spot = |x: u16, width: u16| Rect { x, width: width.min((area.x + area.width).saturating_sub(x)), ..area };
    for (rect, part) in [
        (area, Spot::Row),
        (spot(from, 2), Spot::Less),
        (spot(from + 2, long), Spot::Value),
        (spot(from + 2 + long, 2), Spot::More),
    ] {
        hits.push(Hit { rect, target: Target::Setting(row, part) });
    }
    let (name, shown, arrow) = match (focused, setting.idle) {
        (true, _) => (theme::CHOSEN, theme::STRONG, theme::ACCENT_STRONG),
        (false, true) => (theme::FAINT, theme::FAINT, theme::FAINT),
        (false, false) => (theme::TEXT, theme::STRONG, theme::FAINT),
    };
    let mark = if setting.changed { "*" } else { " " };
    let name_text = format!(" {mark}{}", fill(setting.label, usize::from(LABEL - 2)));
    let line = Line::from(vec![
        Span::styled(name_text, name),
        Span::styled(" ◀ ", arrow),
        Span::styled(value, shown),
        Span::styled(" ▶", arrow),
    ]);
    frame.render_widget(Paragraph::new(line), area);
}
