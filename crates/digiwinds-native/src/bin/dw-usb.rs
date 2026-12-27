//! `dw-usb`: MIDI port probe (USB / ALSA / WinMM). Prints every message with the backend's receive
//! stamp and, every 2 s, the message rate and the gaps between messages, the USB counterpart of
//! `dw-ble`.

use std::sync::mpsc;
use std::time::{Duration, Instant};

use midir::{Ignore, MidiInput};

fn main() {
    let mut name = None;
    let mut events = false;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--name" => name = args.next(),
            "--events" => events = true,
            _ => {
                println!("dw-usb [--name <port name substring>] [--events]\n\nPrints the message rate and gaps every 2 s; --events also prints each message (SysEx included).");
                return;
            }
        }
    }
    if let Err(e) = run(name.as_deref(), events) {
        eprintln!("dw-usb: {e}");
        std::process::exit(1);
    }
}

fn run(name: Option<&str>, events: bool) -> Result<(), String> {
    let mut midi_in = MidiInput::new("dw-usb").map_err(|e| e.to_string())?;
    midi_in.ignore(Ignore::None);
    let ports = midi_in.ports();
    let names: Vec<String> = ports.iter().map(|p| midi_in.port_name(p).unwrap_or_default()).collect();
    let wanted = name.map(str::to_lowercase);
    let index = names
        .iter()
        .position(|n| match &wanted {
            Some(w) => n.to_lowercase().contains(w),
            None => !n.to_lowercase().contains("through"),
        })
        .ok_or_else(|| format!("no matching MIDI input; ports: {names:?}"))?;
    println!("usb: connecting to {}", names[index]);

    let (tx, rx) = mpsc::channel::<(u64, Vec<u8>)>();
    let _connection = midi_in
        .connect(
            &ports[index],
            "dw-usb-in",
            move |stamp, message, _| {
                let _ = tx.send((stamp, message.to_vec()));
            },
            (),
        )
        .map_err(|e| e.to_string())?;

    let mut window_start = Instant::now();
    let mut gaps_us: Vec<u64> = Vec::new();
    let mut count = 0u32;
    let mut last_stamp: Option<u64> = None;
    let mut first_stamp: Option<u64> = None;
    loop {
        match rx.recv_timeout(Duration::from_millis(100)) {
            Ok((stamp, message)) => {
                let first = *first_stamp.get_or_insert(stamp);
                if events {
                    println!("usb: t={:9.3} ms {:02x?}", stamp.saturating_sub(first) as f64 / 1000.0, message);
                }
                if let Some(last) = last_stamp {
                    gaps_us.push(stamp.saturating_sub(last));
                }
                last_stamp = Some(stamp);
                count += 1;
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => return Err("input closed".into()),
        }
        if window_start.elapsed() >= Duration::from_secs(2) {
            if count > 0 {
                gaps_us.sort_unstable();
                let pick = |q: f64| {
                    gaps_us.get(((gaps_us.len() as f64 - 1.0) * q) as usize).copied().unwrap_or(0) as f64 / 1000.0
                };
                println!(
                    "usb: {count} msgs | gap p10 {:.2} / p50 {:.2} / p90 {:.2} / max {:.2} ms (0 gap = same USB packet)",
                    pick(0.1),
                    pick(0.5),
                    pick(0.9),
                    gaps_us.last().copied().unwrap_or(0) as f64 / 1000.0
                );
            }
            gaps_us.clear();
            count = 0;
            window_start = Instant::now();
        }
    }
}
