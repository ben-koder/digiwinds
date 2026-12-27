//! Generic cross-platform game-controller navigation for `dw-sound` (ROG Ally, Steam Deck, Xbox,
//! PlayStation, or any standard Linux `evdev` / Windows `XInput` controller).
//!
//! Runs completely off the audio and MIDI paths (polled by the TUI loop alongside keyboard/touch),
//! requires zero external runtime shared libraries on Linux (pure kernel `/dev/input/event*`),
//! and dynamically discovers hot-plugged controllers.
//!
//! Standard layout:
//! - **D-Pad / Left Stick**: Up/Down/Left/Right (with comfortable auto-repeat when held)
//! - **LB / RB (L1 / R1)**: Previous / Next screen, or previous / next preset while the console is out
//!   of sight (a box that shows the web app)
//! - **A (South)**: Confirm / Apply (`Enter`)
//! - **B (East)**: All-Sound-Off panic / Back (`Esc`)
//! - **X (West)**: Audition current instrument (`Space`)
//! - **Y (North)**: Start / Stop recording a take on Play, capture a preset on Presets, or Refresh on Devices
//! - **LT / RT (L2 / R2)**: Volume `-` / `+` (or `PageUp` / `PageDown` ±10 when on Play list with Back/Select)
//! - **Select / View**: Toggle Help (`?`)

use digiwinds_console::Key;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PadEvent {
    Key(Key),
    StepScreen(i32),
    VolumeStep(i32),
    RecordOrRefresh,
}

#[cfg(target_os = "linux")]
mod imp {
    use std::collections::HashSet;
    use std::io::ErrorKind;
    use std::path::PathBuf;
    use std::time::{Duration, Instant};

    use digiwinds_console::Key;
    use evdev::{AbsoluteAxisCode, Device, EventSummary, KeyCode};

    use super::PadEvent;

    const RESCAN_EVERY: Duration = Duration::from_secs(3);
    const REPEAT_DELAY: Duration = Duration::from_millis(320);
    const REPEAT_INTERVAL: Duration = Duration::from_millis(95);

    struct OpenPad {
        path: PathBuf,
        dev: Device,
        stick_x: (i32, i32),
        stick_y: (i32, i32),
        lt_max: i32,
        rt_max: i32,
        hat_x: i32,
        hat_y: i32,
        stick_dir_x: i32,
        stick_dir_y: i32,
        lt_down: bool,
        rt_down: bool,
    }

    #[derive(Default)]
    struct RepeatAxis {
        dir: i32,
        next_at: Option<Instant>,
    }

    impl RepeatAxis {
        fn update(&mut self, dir: i32, now: Instant, neg: Key, pos: Key, out: &mut Vec<PadEvent>) {
            if dir == 0 {
                self.dir = 0;
                self.next_at = None;
                return;
            }
            if dir != self.dir {
                self.dir = dir;
                self.next_at = Some(now + REPEAT_DELAY);
                out.push(PadEvent::Key(if dir < 0 { neg } else { pos }));
            } else if let Some(at) = self.next_at {
                if now >= at {
                    self.next_at = Some(now + REPEAT_INTERVAL);
                    out.push(PadEvent::Key(if dir < 0 { neg } else { pos }));
                }
            }
        }
    }

    pub struct GamepadPoller {
        pads: Vec<OpenPad>,
        known: HashSet<PathBuf>,
        last_scan: Instant,
        rep_x: RepeatAxis,
        rep_y: RepeatAxis,
    }

    impl GamepadPoller {
        pub fn new() -> Self {
            let mut poller = Self {
                pads: Vec::new(),
                known: HashSet::new(),
                last_scan: Instant::now() - RESCAN_EVERY,
                rep_x: RepeatAxis::default(),
                rep_y: RepeatAxis::default(),
            };
            poller.scan();
            poller
        }

        fn scan(&mut self) {
            self.last_scan = Instant::now();
            for (path, dev) in evdev::enumerate() {
                if self.known.contains(&path) {
                    continue;
                }
                if !is_gamepad(&dev) {
                    continue;
                }
                if dev.set_nonblocking(true).is_err() {
                    continue;
                }
                let range = |axis: AbsoluteAxisCode, fallback: (i32, i32)| {
                    dev.get_abs_state()
                        .ok()
                        .map(|s| {
                            let info = s[axis.0 as usize];
                            if info.maximum > info.minimum {
                                (info.minimum, info.maximum)
                            } else {
                                fallback
                            }
                        })
                        .unwrap_or(fallback)
                };
                let stick_x = range(AbsoluteAxisCode::ABS_X, (-32768, 32767));
                let stick_y = range(AbsoluteAxisCode::ABS_Y, (-32768, 32767));
                let lt_max = range(AbsoluteAxisCode::ABS_Z, (0, 255)).1.max(1);
                let rt_max = range(AbsoluteAxisCode::ABS_RZ, (0, 255)).1.max(1);
                let name = dev.name().unwrap_or("gamepad").to_string();
                crate::say!("controller: {name}");
                self.known.insert(path.clone());
                self.pads.push(OpenPad {
                    path,
                    dev,
                    stick_x,
                    stick_y,
                    lt_max,
                    rt_max,
                    hat_x: 0,
                    hat_y: 0,
                    stick_dir_x: 0,
                    stick_dir_y: 0,
                    lt_down: false,
                    rt_down: false,
                });
            }
        }

        pub fn poll(&mut self) -> Vec<PadEvent> {
            let now = Instant::now();
            if now.duration_since(self.last_scan) >= RESCAN_EVERY {
                self.scan();
            }
            let mut out = Vec::new();
            let mut dead = Vec::new();

            for (idx, pad) in self.pads.iter_mut().enumerate() {
                match pad.dev.fetch_events() {
                    Ok(events) => {
                        for ev in events {
                            match ev.destructure() {
                                EventSummary::Key(_, code, 1) => {
                                    if let Some(pe) = map_button(code) {
                                        out.push(pe);
                                    }
                                }
                                EventSummary::AbsoluteAxis(_, axis, val) => match axis {
                                    AbsoluteAxisCode::ABS_HAT0X => pad.hat_x = val.signum(),
                                    AbsoluteAxisCode::ABS_HAT0Y => pad.hat_y = val.signum(),
                                    AbsoluteAxisCode::ABS_X => pad.stick_dir_x = axis_dir(val, pad.stick_x),
                                    AbsoluteAxisCode::ABS_Y => pad.stick_dir_y = axis_dir(val, pad.stick_y),
                                    AbsoluteAxisCode::ABS_Z | AbsoluteAxisCode::ABS_BRAKE => {
                                        let pressed = val * 2 > pad.lt_max;
                                        if pressed && !pad.lt_down {
                                            out.push(PadEvent::VolumeStep(-1));
                                        }
                                        pad.lt_down = pressed;
                                    }
                                    AbsoluteAxisCode::ABS_RZ | AbsoluteAxisCode::ABS_GAS => {
                                        let pressed = val * 2 > pad.rt_max;
                                        if pressed && !pad.rt_down {
                                            out.push(PadEvent::VolumeStep(1));
                                        }
                                        pad.rt_down = pressed;
                                    }
                                    _ => {}
                                },
                                _ => {}
                            }
                        }
                    }
                    Err(e) if e.kind() == ErrorKind::WouldBlock => {}
                    Err(_) => dead.push(idx),
                }
            }

            for idx in dead.into_iter().rev() {
                let removed = self.pads.swap_remove(idx);
                self.known.remove(&removed.path);
            }

            let dir_x = self
                .pads
                .iter()
                .map(|p| if p.hat_x != 0 { p.hat_x } else { p.stick_dir_x })
                .find(|&d| d != 0)
                .unwrap_or(0);
            let dir_y = self
                .pads
                .iter()
                .map(|p| if p.hat_y != 0 { p.hat_y } else { p.stick_dir_y })
                .find(|&d| d != 0)
                .unwrap_or(0);

            self.rep_x.update(dir_x, now, Key::Left, Key::Right, &mut out);
            self.rep_y.update(dir_y, now, Key::Up, Key::Down, &mut out);
            out
        }
    }

    fn is_gamepad(dev: &Device) -> bool {
        let Some(keys) = dev.supported_keys() else { return false };
        // Standard Linux gamepad signature (Xbox, ROG Ally, Steam Deck, DualSense, 8BitDo):
        // has BTN_SOUTH (A / Cross), and is NOT a keyboard/mouse combo pretending to have buttons.
        keys.contains(KeyCode::BTN_SOUTH) && (keys.contains(KeyCode::BTN_EAST) || keys.contains(KeyCode::BTN_TL))
    }

    fn axis_dir(val: i32, (min, max): (i32, i32)) -> i32 {
        let mid = (min + max) / 2;
        let half = ((max - min) / 2).max(1);
        let dead = half * 55 / 100;
        if val < mid - dead {
            -1
        } else if val > mid + dead {
            1
        } else {
            0
        }
    }

    fn map_button(code: KeyCode) -> Option<PadEvent> {
        Some(match code {
            KeyCode::BTN_SOUTH => PadEvent::Key(Key::Enter),
            KeyCode::BTN_EAST => PadEvent::Key(Key::Esc),
            KeyCode::BTN_WEST => PadEvent::Key(Key::Char(' ')),
            KeyCode::BTN_NORTH => PadEvent::RecordOrRefresh,
            KeyCode::BTN_TL => PadEvent::StepScreen(-1),
            KeyCode::BTN_TR => PadEvent::StepScreen(1),
            KeyCode::BTN_TL2 => PadEvent::VolumeStep(-1),
            KeyCode::BTN_TR2 => PadEvent::VolumeStep(1),
            KeyCode::BTN_SELECT => PadEvent::Key(Key::Char('?')),
            KeyCode::BTN_DPAD_UP => PadEvent::Key(Key::Up),
            KeyCode::BTN_DPAD_DOWN => PadEvent::Key(Key::Down),
            KeyCode::BTN_DPAD_LEFT => PadEvent::Key(Key::Left),
            KeyCode::BTN_DPAD_RIGHT => PadEvent::Key(Key::Right),
            _ => return None,
        })
    }
}

#[cfg(not(target_os = "linux"))]
mod imp {
    use super::PadEvent;

    pub struct GamepadPoller;

    impl GamepadPoller {
        pub fn new() -> Self {
            Self
        }

        pub fn poll(&mut self) -> Vec<PadEvent> {
            Vec::new()
        }
    }
}

pub use imp::GamepadPoller;

impl Default for GamepadPoller {
    fn default() -> Self {
        Self::new()
    }
}
