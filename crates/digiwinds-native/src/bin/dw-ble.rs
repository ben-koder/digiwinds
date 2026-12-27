//! `dw-ble`: BLE-MIDI probe. Connects directly over BLE and prints delivery timing.

use digiwinds_native::ble::{self, BleOptions};

fn main() {
    let mut name = None;
    let mut verbose = false;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--name" => name = args.next(),
            "--events" => verbose = true,
            _ => {
                println!("dw-ble [--name <device name substring>] [--events]\n\nPrints connection timing every 2 s while the device sends MIDI.");
                return;
            }
        }
    }
    let _ble = ble::spawn(BleOptions { name, verbose }, |_, _| {}, |_, _| {}, |_| {});
    loop {
        std::thread::park();
    }
}
