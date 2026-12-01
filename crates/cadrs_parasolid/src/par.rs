//! Independent fits in parallel: on scoped threads natively, one after another in a browser
//! page (which has one thread).

/// `f` of every item, in order.
pub fn map<T: Sync, R: Send>(items: &[T], f: impl Fn(&T) -> R + Sync) -> Vec<R> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        let n = std::thread::available_parallelism()
            .map_or(1, |n| n.get())
            .min(items.len());
        if n > 1 {
            let next = std::sync::atomic::AtomicUsize::new(0);
            let mut out: Vec<Option<R>> = (0..items.len()).map(|_| None).collect();
            let slots = std::sync::Mutex::new(&mut out);
            std::thread::scope(|s| {
                for _ in 0..n {
                    s.spawn(|| {
                        loop {
                            let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            if i >= items.len() {
                                break;
                            }
                            let r = f(&items[i]);
                            slots.lock().unwrap()[i] = Some(r);
                        }
                    });
                }
            });
            return out.into_iter().map(|r| r.unwrap()).collect();
        }
    }
    items.iter().map(f).collect()
}
