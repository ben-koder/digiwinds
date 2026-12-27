//! Terminal front end for [`digiwinds_console::Console`]: crossterm keys and mouse in, ratatui
//! frames out. The host supplies what the actions do and the live status.

use std::io;
use std::ops::ControlFlow;
use std::time::Duration;

use crossterm::event::{
    self, DisableMouseCapture, EnableMouseCapture, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton,
    MouseEvent, MouseEventKind,
};
use digiwinds_console::{Action, Console, Key, Mouse, MouseKind, Screen, Status};

use crate::gamepad::{GamepadPoller, PadEvent};

/// Redraw / controller poll interval: responsive gamepad navigation with negligible CPU.
const FRAME: Duration = Duration::from_millis(30);

/// Run until an action returns `Break`. The terminal is restored on exit and on panic.
pub fn run(
    console: &mut Console,
    mut apply: impl FnMut(&mut Console, Action) -> ControlFlow<()>,
    mut status: impl FnMut(&mut Console) -> Status,
) -> io::Result<()> {
    crate::log::capture(true);
    let mut terminal = ratatui::init();
    // A terminal that cannot report the mouse still works with the keyboard.
    let _ = crossterm::execute!(io::stdout(), EnableMouseCapture);
    let previous_hook = std::panic::take_hook();
    let tui_thread = std::thread::current().id();
    std::panic::set_hook(Box::new(move |info| {
        if std::thread::current().id() != tui_thread {
            // Background panics are caught by the engine; the screen stays up and the message
            // goes to the log.
            crate::say!("panic: {info}");
            return;
        }
        let _ = crossterm::execute!(io::stdout(), DisableMouseCapture);
        crate::log::release_stderr();
        previous_hook(info);
    }));
    let result = (|| -> io::Result<()> {
        let mut gamepad = GamepadPoller::new();
        let mut dirty = true;
        let mut last_status: Option<Status> = None;
        loop {
            let drained = crate::log::drain();
            if !drained.is_empty() {
                dirty = true;
                for line in drained {
                    console.log(line);
                }
            }
            for pad_ev in gamepad.poll() {
                dirty = true;
                let actions = apply_pad_event(console, pad_ev, hidden());
                for action in actions {
                    if apply(console, action).is_break() {
                        return Ok(());
                    }
                }
            }
            let s = status(console);
            if dirty || last_status.as_ref().is_none_or(|prev| status_visibly_changed(prev, &s)) {
                terminal.draw(|f| console.render(f, &s))?;
                last_status = Some(s);
                dirty = false;
            }
            if !event::poll(FRAME)? {
                continue;
            }
            loop {
                dirty = true;
                let actions = match event::read()? {
                    Event::Key(k) if k.kind != KeyEventKind::Release => map_key(k).map(|key| console.key(key)),
                    Event::Mouse(m) => map_mouse(m).map(|mouse| console.mouse(mouse)),
                    _ => None,
                };
                for action in actions.unwrap_or_default() {
                    if apply(console, action).is_break() {
                        return Ok(());
                    }
                }
                if !event::poll(Duration::ZERO)? {
                    break;
                }
            }
        }
    })();
    let _ = crossterm::execute!(io::stdout(), DisableMouseCapture);
    ratatui::restore();
    crate::log::capture(false);
    result
}

/// Avoid waking the Wayland/gamescope GPU compositor at 20 Hz when nothing on screen changed.
fn status_visibly_changed(a: &Status, b: &Status) -> bool {
    a.sample_rate != b.sample_rate
        || a.frames != b.frames
        || (a.output_latency_ms * 10.0).round() != (b.output_latency_ms * 10.0).round()
        || a.load_percent.round() != b.load_percent.round()
        || a.breath != b.breath
        || a.inputs != b.inputs
        || a.calibration != b.calibration
        || a.note != b.note
        || a.midi_port != b.midi_port
        || a.midi_events != b.midi_events
        || a.dropped != b.dropped
        || a.restarts != b.restarts
        || a.xruns != b.xruns
        || a.audio_host != b.audio_host
        || a.audio_device != b.audio_device
        || (a.midi_delay_ms * 10.0).round() != (b.midi_delay_ms * 10.0).round()
        || a.midi_late != b.midi_late
        || a.midi_delay_auto != b.midi_delay_auto
        || a.timing_locked != b.timing_locked
}

/// Whether this console is on a virtual terminal that is not the one shown, as on a box that shows
/// the web app. Its game controller still plays along.
#[cfg(target_os = "linux")]
fn hidden() -> bool {
    /// `struct vt_stat` and `VT_GETSTATE` of `linux/vt.h`.
    #[repr(C)]
    #[derive(Default)]
    struct State {
        active: u16,
        signal: u16,
        state: u16,
    }
    const GET_STATE: libc::Ioctl = 0x5603;
    let mut name = [0u8; 32];
    let mut now = State::default();
    // SAFETY: both calls write no more than what they are given.
    let known = unsafe {
        libc::ttyname_r(0, name.as_mut_ptr().cast(), name.len()) == 0 && libc::ioctl(0, GET_STATE, &mut now) == 0
    };
    let own = name
        .split(|b| *b == 0)
        .next()
        .and_then(|n| std::str::from_utf8(n).ok()?.strip_prefix("/dev/tty")?.parse().ok());
    known && own.is_some_and(|own: u16| own != now.active)
}

#[cfg(not(target_os = "linux"))]
fn hidden() -> bool {
    false
}

fn apply_pad_event(console: &mut Console, ev: PadEvent, hidden: bool) -> Vec<Action> {
    if hidden {
        // Nobody sees where a cursor is: the buttons choose sounds and presets, whatever screen was
        // left open.
        console.key(Key::F(1));
        if let PadEvent::StepScreen(delta) = ev {
            return console.step_preset(delta);
        }
    }
    match ev {
        PadEvent::Key(key) => console.key(key),
        PadEvent::StepScreen(delta) => {
            console.step_screen(delta);
            vec![]
        }
        PadEvent::VolumeStep(dir) => console.step_volume(dir),
        PadEvent::RecordOrRefresh => match console.screen() {
            Screen::Devices => console.key(Key::Char('r')),
            Screen::Play => vec![Action::Record],
            Screen::Presets => console.key(Key::Char('c')),
            _ => vec![],
        },
    }
}

fn map_key(k: KeyEvent) -> Option<Key> {
    if k.modifiers.contains(KeyModifiers::CONTROL) {
        return matches!(k.code, KeyCode::Char('c' | 'd')).then_some(Key::Interrupt);
    }
    if let (true, KeyCode::Char(c)) = (k.modifiers.contains(KeyModifiers::ALT), k.code) {
        return c.to_digit(10).map(|digit| Key::Preset(digit as u8));
    }
    Some(match k.code {
        KeyCode::Char(c) => Key::Char(c),
        KeyCode::Enter => Key::Enter,
        KeyCode::Backspace => Key::Backspace,
        KeyCode::Esc => Key::Esc,
        KeyCode::Up => Key::Up,
        KeyCode::Down => Key::Down,
        KeyCode::Left => Key::Left,
        KeyCode::Right => Key::Right,
        KeyCode::Tab => Key::Tab,
        KeyCode::PageUp => Key::PageUp,
        KeyCode::PageDown => Key::PageDown,
        KeyCode::F(n) => Key::F(n),
        _ => return None,
    })
}

fn map_mouse(m: MouseEvent) -> Option<Mouse> {
    let kind = match m.kind {
        MouseEventKind::Down(MouseButton::Left) => MouseKind::Press,
        MouseEventKind::Drag(MouseButton::Left) => MouseKind::Drag,
        MouseEventKind::ScrollUp => MouseKind::ScrollUp,
        MouseEventKind::ScrollDown => MouseKind::ScrollDown,
        _ => return None,
    };
    Some(Mouse { kind, col: m.column, row: m.row })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ctrl_c_quits_and_plain_keys_map() {
        let ctrl_c = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);
        assert_eq!(map_key(ctrl_c), Some(Key::Interrupt));
        assert_eq!(map_key(KeyEvent::new(KeyCode::Char('3'), KeyModifiers::NONE)), Some(Key::Char('3')));
        assert_eq!(map_key(KeyEvent::new(KeyCode::Char('3'), KeyModifiers::ALT)), Some(Key::Preset(3)));
        assert_eq!(map_key(KeyEvent::new(KeyCode::F(4), KeyModifiers::NONE)), Some(Key::F(4)));
        assert_eq!(map_key(KeyEvent::new(KeyCode::Insert, KeyModifiers::NONE)), None);
    }

    #[test]
    fn a_game_controller_chooses_sounds_while_the_console_is_out_of_sight() {
        let mut console = Console::new(Default::default(), Vec::new());
        console.key(Key::F(4));
        let next = apply_pad_event(&mut console, PadEvent::StepScreen(1), true);
        assert!(matches!(&next[..], [Action::Command(m)] if m["type"] == "preset.next"), "{next:?}");
        let actions = apply_pad_event(&mut console, PadEvent::Key(Key::Down), true);
        assert!(matches!(actions[0], Action::Select { .. }), "{actions:?}");
        assert_eq!(apply_pad_event(&mut console, PadEvent::Key(Key::Esc), true), vec![Action::Panic]);
        // In sight, the same button moves on the screen that is open.
        console.key(Key::F(4));
        assert!(apply_pad_event(&mut console, PadEvent::Key(Key::Down), false).is_empty());
    }

    #[test]
    fn left_button_and_wheel_map_and_motion_is_ignored() {
        let at = |kind| MouseEvent { kind, column: 7, row: 3, modifiers: KeyModifiers::NONE };
        assert_eq!(
            map_mouse(at(MouseEventKind::Down(MouseButton::Left))),
            Some(Mouse { kind: MouseKind::Press, col: 7, row: 3 })
        );
        assert_eq!(map_mouse(at(MouseEventKind::ScrollUp)).map(|m| m.kind), Some(MouseKind::ScrollUp));
        assert_eq!(map_mouse(at(MouseEventKind::Down(MouseButton::Right))), None);
        assert_eq!(map_mouse(at(MouseEventKind::Moved)), None);
    }
}
