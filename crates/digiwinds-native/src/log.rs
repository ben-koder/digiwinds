//! Runtime messages: printed normally, or collected while the console owns the terminal (a
//! stray print would tear its screen). The console drains and shows them in its log pane.
//! While capturing, stderr is redirected into the same queue, so libraries that print directly
//! (ALSA underruns, panics) cannot corrupt the screen either.
//! If stderr leads somewhere else than to the terminal (a file, the system's journal), it gets the
//! messages all the same: a box without a screen has nothing else to say what is wrong.

use std::collections::VecDeque;
use std::sync::Mutex;

const MAX_PENDING: usize = 200;

static CAPTURE: Mutex<Option<VecDeque<String>>> = Mutex::new(None);

/// Print `line` (stderr), or keep it for the console while capturing.
pub fn line(line: String) {
    let mut capture = CAPTURE.lock().unwrap_or_else(|e| e.into_inner());
    match capture.as_mut() {
        Some(pending) => {
            if pending.len() == MAX_PENDING {
                pending.pop_front();
            }
            stderr::copy(&line);
            pending.push_back(line);
        }
        None => eprintln!("{line}"),
    }
}

/// Start or stop collecting; stopping prints what was not drained.
pub fn capture(on: bool) {
    if on {
        stderr::redirect();
        CAPTURE.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(VecDeque::new);
    } else {
        release_stderr();
        let pending = CAPTURE.lock().unwrap_or_else(|e| e.into_inner()).take();
        if !stderr::copies() {
            pending.unwrap_or_default().into_iter().for_each(|l| eprintln!("{l}"));
        }
    }
}

/// Gives stderr back to the process without touching the queue (safe to call from a panic hook).
pub fn release_stderr() {
    stderr::restore();
}

/// Routes the messages of audio libraries into the log. Call before opening an audio device.
pub fn install_audio_diagnostics() {
    #[cfg(target_os = "linux")]
    alsa::install();
}

pub fn drain() -> Vec<String> {
    let mut capture = CAPTURE.lock().unwrap_or_else(|e| e.into_inner());
    capture.as_mut().map(|p| p.drain(..).collect()).unwrap_or_default()
}

/// Stderr (fd 2) while capturing: a pipe whose lines are queued like `say!` messages.
#[cfg(target_os = "linux")]
mod stderr {
    use std::fs::File;
    use std::io::{ErrorKind, IsTerminal, Read, Write};
    use std::os::fd::{AsFd, FromRawFd};
    use std::sync::atomic::{AtomicI32, Ordering};
    use std::sync::OnceLock;

    const STDERR: libc::c_int = 2;
    /// Longer lines are cut, so a runaway writer cannot grow the buffer without bound.
    const MAX_LINE: usize = 4096;
    /// The original stderr while redirected, or -1.
    static SAVED: AtomicI32 = AtomicI32::new(-1);
    /// The stderr the program was started with, unless that is a terminal.
    static ELSEWHERE: OnceLock<Option<File>> = OnceLock::new();

    pub fn copies() -> bool {
        matches!(ELSEWHERE.get(), Some(Some(_)))
    }

    pub fn copy(line: &str) {
        if let Some(Some(mut to)) = ELSEWHERE.get().map(Option::as_ref) {
            let _ = to.write_all(format!("{line}\n").as_bytes());
        }
    }

    pub fn redirect() {
        if SAVED.load(Ordering::SeqCst) >= 0 {
            return;
        }
        ELSEWHERE.get_or_init(|| {
            let stderr = std::io::stderr();
            let copy = stderr.as_fd().try_clone_to_owned().ok()?;
            (!stderr.is_terminal()).then(|| File::from(copy))
        });
        let mut fds = [0 as libc::c_int; 2];
        // SAFETY: plain libc calls on descriptors this function creates; every failure path closes them.
        unsafe {
            if libc::pipe(fds.as_mut_ptr()) != 0 {
                return;
            }
            let saved = libc::dup(STDERR);
            let swapped = saved >= 0 && libc::dup2(fds[1], STDERR) >= 0;
            libc::close(fds[1]);
            if !swapped {
                libc::close(fds[0]);
                if saved >= 0 {
                    libc::close(saved);
                }
                return;
            }
            SAVED.store(saved, Ordering::SeqCst);
        }
        // SAFETY: fds[0] is the pipe's read end, now owned by the reader.
        let reader = unsafe { File::from_raw_fd(fds[0]) };
        if std::thread::Builder::new().name("stderr-capture".into()).spawn(move || read_lines(reader)).is_err() {
            restore();
        }
    }

    /// Puts the original stderr back. Dropping the last write end ends the reader after it drains.
    pub fn restore() {
        let saved = SAVED.swap(-1, Ordering::SeqCst);
        if saved >= 0 {
            // SAFETY: `saved` was duplicated in `redirect` and is owned only here.
            unsafe {
                libc::dup2(saved, STDERR);
                libc::close(saved);
            }
        }
    }

    fn read_lines(mut pipe: File) {
        let mut chunk = [0u8; 1024];
        let mut line = Vec::new();
        loop {
            match pipe.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => {
                    for &b in &chunk[..n] {
                        if b == b'\n' {
                            emit(&mut line);
                        } else if line.len() < MAX_LINE {
                            line.push(b);
                        }
                    }
                }
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(_) => break,
            }
        }
        emit(&mut line);
    }

    fn emit(line: &mut Vec<u8>) {
        let text = clean(line);
        line.clear();
        if !text.is_empty() {
            super::line(text);
        }
    }

    /// The text without escape sequences, tabs or other control characters.
    fn clean(raw: &[u8]) -> String {
        let text = String::from_utf8_lossy(raw);
        let mut out = String::with_capacity(text.len());
        let mut chars = text.chars().peekable();
        while let Some(c) = chars.next() {
            match c {
                '\x1b' => {
                    if chars.peek() == Some(&'[') {
                        chars.next();
                        // CSI: parameter bytes, then a final byte from '@' to '~'.
                        for n in chars.by_ref() {
                            if ('@'..='~').contains(&n) {
                                break;
                            }
                        }
                    }
                }
                '\t' => out.push(' '),
                c if c.is_control() => {}
                c => out.push(c),
            }
        }
        out.trim().to_string()
    }
}

/// Stderr stays as it is where there is no pipe capture; its messages are not console-safe there.
#[cfg(not(target_os = "linux"))]
mod stderr {
    pub fn redirect() {}
    pub fn restore() {}
    pub fn copy(_line: &str) {}
    pub fn copies() -> bool {
        false
    }
}

/// alsa-lib reports xruns itself ("underrun!!!") and by default prints them to stderr.
#[cfg(target_os = "linux")]
mod alsa {
    use std::ffi::CStr;
    use std::os::raw::{c_char, c_int};
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::{Once, OnceLock};
    use std::time::Instant;

    use crate::say;

    /// Underruns are noted at most once per interval; the count still rises for every one.
    const NOTE_INTERVAL_MS: u64 = 1000;

    type ErrorHandler = unsafe extern "C" fn(*const c_char, c_int, *const c_char, c_int, *const c_char);

    extern "C" {
        fn snd_lib_error_set_handler(handler: Option<ErrorHandler>) -> c_int;
    }

    static UNDERRUNS: AtomicU64 = AtomicU64::new(0);
    static LAST_NOTE_MS: AtomicU64 = AtomicU64::new(u64::MAX);
    static START: OnceLock<Instant> = OnceLock::new();

    pub fn install() {
        static ONCE: Once = Once::new();
        // SAFETY: the handler has the C signature of alsa-lib's error callback (its variadic
        // arguments are never read), and it stays valid for the life of the process.
        ONCE.call_once(|| unsafe {
            snd_lib_error_set_handler(Some(on_error));
        });
    }

    /// Called by alsa-lib with the message template; the printf arguments are not available.
    unsafe extern "C" fn on_error(
        file: *const c_char,
        line: c_int,
        function: *const c_char,
        _err: c_int,
        fmt: *const c_char,
    ) {
        let (file, function, fmt) = unsafe { (text(file), text(function), text(fmt)) };
        if fmt.contains("underrun") {
            underrun();
        } else {
            say!("audio (ALSA {file}:{line} {function}): {}", template(&fmt));
        }
    }

    fn underrun() {
        let count = UNDERRUNS.fetch_add(1, Ordering::Relaxed) + 1;
        let now = START.get_or_init(Instant::now).elapsed().as_millis() as u64;
        let last = LAST_NOTE_MS.load(Ordering::Relaxed);
        if last == u64::MAX || now.saturating_sub(last) >= NOTE_INTERVAL_MS {
            LAST_NOTE_MS.store(now, Ordering::Relaxed);
            say!("audio underrun #{count}: the buffer is too small for this device, raise the buffer size");
        }
    }

    /// Not null-checked by callers: alsa-lib always passes a string.
    unsafe fn text(p: *const c_char) -> String {
        if p.is_null() {
            String::new()
        } else {
            CStr::from_ptr(p).to_string_lossy().into_owned()
        }
    }

    /// The template with each printf conversion shown as "…", since the arguments are not read.
    fn template(fmt: &str) -> String {
        let mut out = String::with_capacity(fmt.len());
        let mut chars = fmt.chars();
        while let Some(c) = chars.next() {
            if c != '%' {
                out.push(c);
            } else if chars.as_str().starts_with('%') {
                chars.next();
                out.push('%');
            } else {
                for n in chars.by_ref() {
                    if n.is_ascii_alphabetic() {
                        break;
                    }
                }
                out.push('…');
            }
        }
        out.trim().to_string()
    }

    #[cfg(test)]
    mod tests {
        use super::template;

        #[test]
        fn printf_conversions_become_ellipses() {
            assert_eq!(template("underrun!!! (at least %.3f ms long)"), "underrun!!! (at least … ms long)");
            assert_eq!(template("unable to open %s, 100%% done"), "unable to open …, 100% done");
        }
    }
}

/// `say!("audio: {e}")`: like `eprintln!`, but console-safe.
#[macro_export]
macro_rules! say {
    ($($arg:tt)*) => { $crate::log::line(format!($($arg)*)) };
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Tests beside this one may log too.
    fn mine() -> Vec<String> {
        drain().into_iter().filter(|line| ["one", "two", "ALSA underrun"].contains(&line.as_str())).collect()
    }

    #[test]
    fn captured_lines_are_drained_in_order() {
        capture(true);
        line("one".into());
        line("two".into());
        assert_eq!(mine(), vec!["one", "two"]);
        assert!(mine().is_empty());

        // A C library writes to fd 2 directly; it must arrive in the queue, cleaned up.
        #[cfg(target_os = "linux")]
        {
            let msg = b"ALSA underrun\x1b[0m\r\n";
            // SAFETY: writes a static buffer to the stderr descriptor.
            unsafe { libc::write(2, msg.as_ptr().cast(), msg.len()) };
            let mut seen = Vec::new();
            for _ in 0..200 {
                seen.extend(mine());
                if !seen.is_empty() {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            assert_eq!(seen, vec!["ALSA underrun"]);
        }
        capture(false);
    }
}
