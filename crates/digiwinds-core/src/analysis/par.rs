//! Work spread over the processors, results in order.

/// Called before every item: a program can hold its work back while the machine is needed.
#[cfg(not(target_arch = "wasm32"))]
pub static GATE: std::sync::OnceLock<fn()> = std::sync::OnceLock::new();

/// `f` of every item. On one thread where there are no others (wasm).
pub fn map<T: Sync, R: Send>(items: &[T], f: impl Fn(&T) -> R + Sync) -> Vec<R> {
    #[cfg(target_arch = "wasm32")]
    return items.iter().map(f).collect();
    #[cfg(not(target_arch = "wasm32"))]
    {
        let next = std::sync::atomic::AtomicUsize::new(0);
        let workers = std::thread::available_parallelism().map_or(4, usize::from).min(items.len());
        let work = || {
            let mut mine = Vec::new();
            loop {
                let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let Some(item) = items.get(i) else { return mine };
                if let Some(gate) = GATE.get() {
                    gate();
                }
                mine.push((i, f(item)));
            }
        };
        let mut found: Vec<(usize, R)> = std::thread::scope(|scope| {
            let handles: Vec<_> = (0..workers).map(|_| scope.spawn(work)).collect();
            handles.into_iter().flat_map(|h| h.join().expect("worker thread")).collect()
        });
        found.sort_by_key(|(i, _)| *i);
        found.into_iter().map(|(_, r)| r).collect()
    }
}
