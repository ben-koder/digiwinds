//! DigiWinds as a WebAssembly module, with a plain C interface so that it needs no generated
//! glue, also inside an AudioWorklet. Text goes in through [`dw_input`] and comes out as JSON at
//! [`dw_output`]; both are UTF-8.

// Every export has the same contract, given at `host`.
#![allow(clippy::missing_safety_doc)]

pub mod instrument;
pub mod studio;
pub mod terminal;

use instrument::Instrument;
use studio::Studio;
use terminal::Terminal;

/// One module instance holds an instrument, a terminal, or both, and the text buffers.
#[derive(Default)]
pub struct Host {
    instrument: Option<Instrument>,
    terminal: Terminal,
    studio: Studio,
    input: Vec<u8>,
    output: Vec<u8>,
}

impl Host {
    fn text(&self, len: usize) -> &str {
        std::str::from_utf8(self.input.get(..len).unwrap_or_default()).unwrap_or_default()
    }

    fn reply(&mut self, value: Option<serde_json::Value>) -> usize {
        self.output = value.map_or_else(Vec::new, |v| v.to_string().into_bytes());
        self.output.len()
    }
}

/// # Safety
/// `host` must come from [`dw_new`] and not be used by anyone else during the call. This holds
/// for the single-threaded page that owns the module instance, and for every function below.
unsafe fn host<'a>(host: *mut Host) -> &'a mut Host {
    &mut *host
}

#[no_mangle]
pub extern "C" fn dw_new() -> *mut Host {
    Box::into_raw(Box::default())
}

/// Room for `len` bytes of input.
#[no_mangle]
pub unsafe extern "C" fn dw_input(h: *mut Host, len: usize) -> *mut u8 {
    let h = host(h);
    h.input.resize(len, 0);
    h.input.as_mut_ptr()
}

#[no_mangle]
pub unsafe extern "C" fn dw_output(h: *mut Host) -> *const u8 {
    host(h).output.as_ptr()
}

#[no_mangle]
pub unsafe extern "C" fn dw_start(h: *mut Host, sample_rate: f32) {
    host(h).instrument = Some(Instrument::new(sample_rate));
}

/// A protocol command of `len` bytes of input; returns the length of the reply.
#[no_mangle]
pub unsafe extern "C" fn dw_command(h: *mut Host, len: usize) -> usize {
    let h = host(h);
    let text = h.text(len).to_string();
    let reply = h.instrument.as_mut().map(|i| i.command(&text));
    h.reply(reply)
}

/// The signals that changed; 0 if none did.
#[no_mangle]
pub unsafe extern "C" fn dw_state(h: *mut Host) -> usize {
    let h = host(h);
    let state = h.instrument.as_mut().and_then(Instrument::state);
    h.reply(state)
}

#[no_mangle]
pub unsafe extern "C" fn dw_render(h: *mut Host, frames: usize) {
    if let Some(i) = host(h).instrument.as_mut() {
        i.render(frames);
    }
}

#[no_mangle]
pub unsafe extern "C" fn dw_left(h: *mut Host) -> *const f32 {
    host(h).instrument.as_ref().map_or(std::ptr::null(), |i| i.left.as_ptr())
}

#[no_mangle]
pub unsafe extern "C" fn dw_right(h: *mut Host) -> *const f32 {
    host(h).instrument.as_ref().map_or(std::ptr::null(), |i| i.right.as_ptr())
}

#[no_mangle]
pub unsafe extern "C" fn dw_term_resize(h: *mut Host, cols: u16, rows: u16) {
    host(h).terminal.resize(cols, rows);
}

/// A `state` message for the terminal.
#[no_mangle]
pub unsafe extern "C" fn dw_term_state(h: *mut Host, len: usize) {
    let h = host(h);
    let text = h.text(len).to_string();
    h.terminal.state(&text);
}

/// A key name of `len` bytes; returns the length of the commands it gives.
#[no_mangle]
pub unsafe extern "C" fn dw_term_key(h: *mut Host, len: usize, ctrl: bool) -> usize {
    let h = host(h);
    let name = h.text(len).to_string();
    let commands = h.terminal.key(&name, ctrl);
    h.reply(Some(commands.into()))
}

/// A pointer event (`press`, `drag`, `up`, `down`) at a cell.
#[no_mangle]
pub unsafe extern "C" fn dw_term_pointer(h: *mut Host, len: usize, col: u16, row: u16) -> usize {
    let h = host(h);
    let kind = h.text(len).to_string();
    let commands = h.terminal.pointer(&kind, col, row);
    h.reply(Some(commands.into()))
}

#[no_mangle]
pub unsafe extern "C" fn dw_term_frame(h: *mut Host) -> usize {
    let h = host(h);
    let frame = h.terminal.frame();
    h.reply(Some(frame))
}

/// A recording of `len` bytes of input, mono 32-bit floats; empty forgets it.
#[no_mangle]
pub unsafe extern "C" fn dw_reference(h: *mut Host, len: usize, rate: f32) -> usize {
    let h = host(h);
    let bytes = h.input.get(..len).unwrap_or_default();
    let samples: Vec<f32> = bytes.as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b)).collect();
    let out = h.studio.reference(&samples, rate);
    h.reply(Some(out))
}

/// A measurement request of `len` bytes; the render is then at [`dw_studio_left`] and
/// [`dw_studio_right`].
#[no_mangle]
pub unsafe extern "C" fn dw_measure(h: *mut Host, len: usize) -> usize {
    let h = host(h);
    let request = h.text(len).to_string();
    let out = h.studio.measure(&request);
    h.reply(Some(out))
}

#[no_mangle]
pub unsafe extern "C" fn dw_studio_frames(h: *mut Host) -> usize {
    host(h).studio.left.len()
}

#[no_mangle]
pub unsafe extern "C" fn dw_studio_left(h: *mut Host) -> *const f32 {
    host(h).studio.left.as_ptr()
}

#[no_mangle]
pub unsafe extern "C" fn dw_studio_right(h: *mut Host) -> *const f32 {
    host(h).studio.right.as_ptr()
}
