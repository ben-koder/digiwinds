//! Whether someone plays on this machine, so that long jobs leave it the processor: `dw-sound`
//! touches a file while a key is held or a take runs, and `dw-lab` looks how old it is.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

const TOUCH_EVERY: Duration = Duration::from_secs(1);
/// So long after the last key, a pause between phrases is over.
const QUIET_AFTER: Duration = Duration::from_secs(5);
const LOOK_EVERY: Duration = Duration::from_millis(500);

fn mark() -> Option<PathBuf> {
    Some(crate::settings::data_dir()?.join("playing"))
}

/// The player's side.
#[derive(Default)]
pub struct Playing {
    told: Option<Instant>,
}

impl Playing {
    /// Call often while someone plays; writes once a second.
    pub fn tell(&mut self) {
        if self.told.is_some_and(|t| t.elapsed() < TOUCH_EVERY) {
            return;
        }
        self.told = Some(Instant::now());
        // Only a courtesy to other programs: playing goes on without it.
        if let Some(path) = mark() {
            path.parent().map(std::fs::create_dir_all);
            std::fs::write(path, b"").ok();
        }
    }
}

fn fresh(path: &Path, now: SystemTime) -> bool {
    let touched = path.metadata().and_then(|m| m.modified()).ok();
    // A time ahead of the clock says nothing.
    touched.and_then(|t| now.duration_since(t).ok()).is_some_and(|age| age < QUIET_AFTER)
}

/// Returns once nobody has played for a few seconds, or `stop` says so.
pub fn wait_for_quiet(stop: impl Fn() -> bool) {
    let Some(path) = mark() else { return };
    while fresh(&path, SystemTime::now()) && !stop() {
        std::thread::sleep(LOOK_EVERY);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mark_counts_for_a_few_seconds() {
        let path = std::env::temp_dir().join(format!("digiwinds-playing-{}", std::process::id()));
        let now = SystemTime::now();
        assert!(!fresh(&path, now));
        std::fs::write(&path, b"").unwrap();
        assert!(fresh(&path, now + Duration::from_secs(2)));
        assert!(!fresh(&path, now + Duration::from_secs(9)));
        std::fs::remove_file(path).unwrap();
    }
}
