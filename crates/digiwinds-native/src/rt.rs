//! Real-time scheduling and denormal flushing for the audio and MIDI threads.
//!
//! A thread asks from inside its own callback, with [`keep_realtime`], which never blocks,
//! allocates or prints: `SCHED_FIFO` directly when the user may (an `rtprio` limit, as set up for
//! the `audio` group on Raspberry Pi OS and by `realtime-privileges`, or by a systemd unit), else
//! through rtkit, which a helper thread asks over D-Bus. On Windows cpal's WASAPI backend uses
//! MMCSS by itself.
//!
//! A real-time thread that computes without a pause would take its core from everything else, so
//! the system sends `SIGXCPU` after a time, which by default ends the program. Here it only
//! costs the threads their priority for a while: too heavy a sound drops out and does not take the
//! instrument down.

use std::cell::Cell;

/// What a thread does, which decides how urgent it is. MIDI goes before audio: it takes
/// microseconds, and an event that waits for a whole buffer to be computed comes too late for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Audio,
    Midi,
    /// Reads Bluetooth notifications off D-Bus, which takes longer than a MIDI message.
    Bluetooth,
}

thread_local! {
    static DENORMALS_FLUSHED: Cell<bool> = const { Cell::new(false) };
}

/// Enables hardware Flush-To-Zero (FTZ) and Denormals-Are-Zero (DAZ) on the calling thread once.
/// On x86_64 (including AMD Zen 4 in the ROG Ally) subnormal IIR tails otherwise trap into
/// microcode and spike small-buffer audio callbacks by 10–50×.
#[inline]
pub fn enable_denormal_flush_once() {
    if DENORMALS_FLUSHED.with(|f| f.replace(true)) {
        return;
    }
    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    unsafe {
        // Bit 15 = FTZ (Flush To Zero), Bit 6 = DAZ (Denormals Are Zero).
        const FTZ_DAZ: u32 = (1 << 15) | (1 << 6);
        let mut mxcsr: u32 = 0;
        core::arch::asm!("stmxcsr [{}]", in(reg) &mut mxcsr, options(nostack, preserves_flags));
        mxcsr |= FTZ_DAZ;
        core::arch::asm!("ldmxcsr [{}]", in(reg) &mxcsr, options(nostack, preserves_flags));
    }
    #[cfg(target_arch = "aarch64")]
    unsafe {
        let mut fpcr: u64;
        core::arch::asm!("mrs {}, fpcr", out(reg) fpcr, options(nomem, nostack, preserves_flags));
        // Bit 24 = FZ (Flush-to-zero).
        fpcr |= 1 << 24;
        core::arch::asm!("msr fpcr, {}", in(reg) fpcr, options(nomem, nostack, preserves_flags));
    }
}

#[cfg(target_os = "linux")]
pub use linux::{keep_realtime, prepare_process, start_helper};

/// Called from every callback of a thread that should run at real-time priority.
#[cfg(not(target_os = "linux"))]
#[inline]
pub fn keep_realtime(_role: Role) {}

#[cfg(not(target_os = "linux"))]
pub fn start_helper() {}

#[cfg(not(target_os = "linux"))]
pub fn prepare_process() {}

#[cfg(target_os = "linux")]
mod linux {
    use std::cell::Cell;
    use std::sync::atomic::{AtomicI32, AtomicU64, Ordering};
    use std::sync::{Mutex, OnceLock, PoisonError};
    use std::thread::Thread;

    use audio_thread_priority::RtPriorityThreadInfo;

    use super::Role;
    use crate::{say, timing};

    impl Role {
        /// `SCHED_FIFO` priority. All stand above the interrupt threads of a real-time kernel (50).
        fn priority(self) -> i32 {
            match self {
                Role::Audio => 70,
                Role::Midi => 75,
                Role::Bluetooth => 65,
            }
        }

        fn name(self) -> &'static str {
            match self {
                Role::Audio => "audio",
                Role::Midi => "midi",
                Role::Bluetooth => "ble",
            }
        }
    }

    /// Computing this long without a pause costs the priority. rtkit allows no more than 200 ms.
    const LONGEST_RUN_US: u32 = 150_000;
    /// How long threads stay at normal priority after that.
    const LOWERED_FOR_US: u64 = 5_000_000;
    const THREADS: usize = 16;

    /// The kernel's ids of the threads that asked, for the signal handler. 0 is a free place.
    static ASKED: [AtomicI32; THREADS] = [const { AtomicI32::new(0) }; THREADS];
    /// When the threads last lost their priority (µs, [`timing::now_us`]), 0 if never.
    static LOWERED_AT: AtomicU64 = AtomicU64::new(0);

    /// This thread's place in `ASKED`, given back when it ends: its id may then become another's.
    struct Place(Cell<Option<usize>>);

    impl Drop for Place {
        fn drop(&mut self) {
            if let Some(i) = self.0.get() {
                ASKED[i].store(0, Ordering::Release);
            }
        }
    }

    thread_local! {
        static PLACE: Place = const { Place(Cell::new(None)) };
        /// When this thread asked, 0 before.
        static ASKED_AT: Cell<u64> = const { Cell::new(0) };
    }

    /// What the helper has to do or say.
    enum Mail {
        Granted(Role, i32),
        /// The user may not; why, as an OS error (0: no `rtprio` limit).
        AskRtkit(Role, RtPriorityThreadInfo, i32),
    }

    static MAILBOX: Mutex<[Option<Mail>; THREADS]> = Mutex::new([const { None }; THREADS]);
    static HELPER: OnceLock<Thread> = OnceLock::new();

    /// Called from every callback of a thread that should run at real-time priority: asks once, and
    /// again some time after the priority was lost.
    #[inline]
    pub fn keep_realtime(role: Role) {
        let asked = ASKED_AT.with(Cell::get);
        if asked != 0 && LOWERED_AT.load(Ordering::Relaxed) < asked {
            return;
        }
        ask(role, asked);
    }

    #[cold]
    fn ask(role: Role, asked: u64) {
        let now = timing::now_us().max(1);
        if asked != 0 && now.saturating_sub(LOWERED_AT.load(Ordering::Relaxed)) < LOWERED_FOR_US {
            return;
        }
        // The helper holds this only to empty it. If it does so now, the next callback asks.
        let Ok(mut mailbox) = MAILBOX.try_lock() else { return };
        let Some(slot) = mailbox.iter_mut().find(|m| m.is_none()) else { return };
        ASKED_AT.with(|t| t.set(now));
        take_place();
        *slot = match directly(role) {
            Ok(priority) => Some(Mail::Granted(role, priority)),
            Err(why) => {
                audio_thread_priority::get_current_thread_info().ok().map(|info| Mail::AskRtkit(role, info, why))
            }
        };
        drop(mailbox);
        if let Some(helper) = HELPER.get() {
            helper.unpark();
        }
    }

    fn take_place() {
        PLACE.with(|place| {
            if place.0.get().is_none() {
                // SAFETY: a plain syscall.
                let id = unsafe { libc::syscall(libc::SYS_gettid) } as i32;
                let free = |slot: &AtomicI32| slot.compare_exchange(0, id, Ordering::AcqRel, Ordering::Relaxed).is_ok();
                place.0.set(ASKED.iter().position(free));
            }
        });
    }

    /// `SCHED_FIFO` without asking anyone, if the user's limit allows it. The error is the OS's.
    fn directly(role: Role) -> Result<i32, i32> {
        let mut limit = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
        // SAFETY: plain syscalls with valid pointers to local structs.
        unsafe {
            if libc::getrlimit(libc::RLIMIT_RTPRIO, &mut limit) != 0 || limit.rlim_cur == 0 {
                return Err(0);
            }
            let priority = role.priority().min(limit.rlim_cur.min(i32::MAX as u64) as i32);
            // First the limit on the time without a pause, then the priority it is for.
            if libc::getrlimit(libc::RLIMIT_RTTIME, &mut limit) == 0 {
                limit.rlim_cur = u64::from(LONGEST_RUN_US).min(limit.rlim_max);
                libc::setrlimit(libc::RLIMIT_RTTIME, &limit);
            }
            let param = libc::sched_param { sched_priority: priority };
            if libc::sched_setscheduler(0, libc::SCHED_FIFO | libc::SCHED_RESET_ON_FORK, &param) == 0 {
                Ok(priority)
            } else {
                Err(std::io::Error::last_os_error().raw_os_error().unwrap_or(0))
            }
        }
    }

    /// Starts the thread that asks rtkit and writes the log for the real-time threads, and has them
    /// lose their priority, not the program its life, when they compute too long. Call it before the
    /// first of them runs.
    pub fn start_helper() {
        HELPER.get_or_init(|| {
            // The handler reads this clock, which has to have been started.
            timing::now_us();
            // SAFETY: the handler only makes calls that are allowed in one.
            unsafe {
                let mut action: libc::sigaction = std::mem::zeroed();
                action.sa_sigaction = lower as extern "C" fn(libc::c_int) as libc::sighandler_t;
                action.sa_flags = libc::SA_RESTART;
                libc::sigemptyset(&mut action.sa_mask);
                libc::sigaction(libc::SIGXCPU, &action, std::ptr::null_mut());
            }
            let thread = std::thread::Builder::new().name("rt-helper".into()).spawn(help).expect("spawn a thread");
            thread.thread().clone()
        });
    }

    /// `SIGXCPU`: every real-time thread goes on at normal priority.
    extern "C" fn lower(_: libc::c_int) {
        let param = libc::sched_param { sched_priority: 0 };
        for id in ASKED.iter().map(|slot| slot.load(Ordering::Acquire)).filter(|&id| id != 0) {
            // SAFETY: a plain syscall. It may fail and change `errno`, which is put back.
            unsafe {
                let errno = *libc::__errno_location();
                // Refused without the flag for a thread that has it, as those from rtkit do.
                let policy = libc::SCHED_OTHER | libc::SCHED_RESET_ON_FORK;
                libc::syscall(libc::SYS_sched_setscheduler, id, policy, &param);
                *libc::__errno_location() = errno;
            }
        }
        LOWERED_AT.store(timing::now_us().max(1), Ordering::Release);
    }

    fn help() {
        let mut lowered_seen = 0;
        loop {
            std::thread::park_timeout(std::time::Duration::from_millis(500));
            let lowered = LOWERED_AT.load(Ordering::Acquire);
            if lowered != lowered_seen {
                lowered_seen = lowered;
                say!(
                    "audio: this sound takes more computing time than there is; at normal priority for {} s",
                    LOWERED_FOR_US / 1_000_000
                );
            }
            let mail = std::mem::replace(
                &mut *MAILBOX.lock().unwrap_or_else(PoisonError::into_inner),
                [const { None }; THREADS],
            );
            for mail in mail.into_iter().flatten() {
                match mail {
                    Mail::Granted(role, priority) => {
                        say!("{}: real-time priority (SCHED_FIFO {priority})", role.name());
                    }
                    Mail::AskRtkit(role, info, why) => ask_rtkit(role, info, why),
                }
            }
        }
    }

    fn ask_rtkit(role: Role, info: RtPriorityThreadInfo, why: i32) {
        let name = role.name();
        // "Frames" and "rate" only serve to work out the longest run without a pause.
        match audio_thread_priority::promote_thread_to_real_time(info, LONGEST_RUN_US, 1_000_000) {
            Ok(_) => say!("{name}: real-time priority (rtkit)"),
            Err(e) => {
                let direct = match why {
                    0 => String::new(),
                    code => format!("SCHED_FIFO: {}; ", std::io::Error::from_raw_os_error(code)),
                };
                say!(
                    "{name}: no real-time priority ({direct}rtkit: {e}); add your user to the audio group with an rtprio limit, or enable rtkit"
                );
            }
        }
    }

    /// Keeps the whole program from being slowed down by the system, as far as the user may: its
    /// memory is not paged out, and the processor does not sleep so deeply that waking up for the
    /// next buffer takes long. Says nothing if neither is allowed, as on most desktops.
    pub fn prepare_process() {
        // SAFETY: plain syscalls with valid pointers to local values.
        unsafe {
            let mut limit = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
            // With a smaller limit, later allocations would fail once it is used up.
            if libc::getrlimit(libc::RLIMIT_MEMLOCK, &mut limit) == 0
                && limit.rlim_cur == libc::RLIM_INFINITY
                && libc::mlockall(libc::MCL_CURRENT | libc::MCL_FUTURE) == 0
            {
                say!("memory: locked");
            }
        }
        static AWAKE: OnceLock<std::fs::File> = OnceLock::new();
        if let Ok(mut file) = std::fs::OpenOptions::new().write(true).open("/dev/cpu_dma_latency") {
            // Holds for as long as the file is open.
            if std::io::Write::write_all(&mut file, &0i32.to_ne_bytes()).is_ok() && AWAKE.set(file).is_ok() {
                say!("processor: kept from deep sleep");
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::time::{Duration, Instant};

        /// The policy the calling thread runs at.
        fn policy() -> i32 {
            unsafe { libc::sched_getscheduler(0) & !libc::SCHED_RESET_ON_FORK }
        }

        /// Reached only where the test may have real-time priority, directly or from rtkit.
        #[test]
        fn a_thread_that_computes_too_long_loses_its_priority_and_the_program_lives() {
            start_helper();
            let result = std::thread::spawn(|| {
                let started = Instant::now();
                while policy() == libc::SCHED_OTHER {
                    keep_realtime(Role::Audio);
                    std::thread::sleep(Duration::from_millis(5));
                    if started.elapsed() > Duration::from_secs(3) {
                        return None;
                    }
                }
                let started = Instant::now();
                while policy() != libc::SCHED_OTHER && started.elapsed() < Duration::from_secs(1) {
                    std::hint::black_box(0);
                }
                Some((policy(), started.elapsed()))
            });
            match result.join().unwrap() {
                None => println!("SKIPPED: no real-time priority to be had here"),
                Some((policy, after)) => {
                    assert_eq!(policy, libc::SCHED_OTHER);
                    assert!(after < Duration::from_millis(400), "{after:?}");
                }
            }
        }
    }
}
