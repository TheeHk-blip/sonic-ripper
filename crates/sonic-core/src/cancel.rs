use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use tokio_util::sync::CancellationToken;

use crate::host::ProcessChild;

// Tracks in-flight downloads so either frontend can cancel a single track or
// a whole batch. Owned by the Host, shared by every download command.
#[derive(Default)]
pub struct DownloadRegistry {
    inner: Mutex<Inner>,
}

#[derive(Default)]
struct Inner {
    entries: HashMap<String, TrackEntry>,
    next_generation: u64,
    next_child_id: u64,
}

struct TrackEntry {
    generation: u64,
    token: CancellationToken,
    children: Vec<(u64, Arc<dyn ProcessChild>)>,
}

impl DownloadRegistry {
    /// Registers a new download run for `track_id`, returning its generation ID
    /// and cancellation token. If an older run for the same `track_id` is still
    /// registered, its token is cancelled and its child processes are killed
    /// outside the lock.
    pub fn begin_track(&self, track_id: &str) -> (u64, CancellationToken) {
        let token = CancellationToken::new();
        let (generation, prev) = {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            inner.next_generation = inner.next_generation.wrapping_add(1);
            let generation = inner.next_generation;
            let prev = inner.entries.insert(
                track_id.to_string(),
                TrackEntry {
                    generation,
                    token: token.clone(),
                    children: Vec::new(),
                },
            );
            (generation, prev)
        };
        if let Some(prev_entry) = prev {
            prev_entry.token.cancel();
            for (_, child) in prev_entry.children {
                let _ = child.kill();
            }
        }
        (generation, token)
    }

    /// Removes the registry entry for `track_id` only if it still belongs to
    /// `generation`, preventing a superseded run from clearing a newer run.
    pub fn end_track(&self, track_id: &str, generation: u64) {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if inner
            .entries
            .get(track_id)
            .is_some_and(|entry| entry.generation == generation)
        {
            inner.entries.remove(track_id);
        }
    }

    /// Registers a spawned child process for `track_id`. If the track was
    /// already cancelled between `is_cancelled()` and `set_child()`, the child
    /// is killed immediately outside the lock.
    pub fn set_child(&self, track_id: &str, child: Arc<dyn ProcessChild>) -> u64 {
        let (child_id, already_cancelled) = {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            inner.next_child_id = inner.next_child_id.wrapping_add(1);
            let id = inner.next_child_id;
            let cancelled = inner
                .entries
                .get(track_id)
                .is_some_and(|entry| entry.token.is_cancelled());
            if !cancelled {
                if let Some(entry) = inner.entries.get_mut(track_id) {
                    entry.children.push((id, child.clone()));
                }
            }
            (id, cancelled)
        };
        if already_cancelled {
            let _ = child.kill();
        }
        child_id
    }

    pub fn clear_child(&self, track_id: &str, child_id: u64) {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(entry) = inner.entries.get_mut(track_id) {
            entry.children.retain(|(id, _)| *id != child_id);
        }
    }

    pub fn cancel_track(&self, track_id: &str) -> bool {
        let (found, children) = {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(entry) = inner.entries.get_mut(track_id) {
                entry.token.cancel();
                let children = std::mem::take(&mut entry.children);
                (true, children)
            } else {
                (false, Vec::new())
            }
        };
        for (_, child) in children {
            let _ = child.kill();
        }
        found
    }

    /// Cancels all active tracks and kills their registered child processes.
    pub fn cancel_all(&self) -> usize {
        let (count, children) = {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            let count = inner.entries.len();
            let mut children = Vec::new();
            for entry in inner.entries.values_mut() {
                entry.token.cancel();
                children.append(&mut entry.children);
            }
            (count, children)
        };
        for (_, child) in children {
            let _ = child.kill();
        }
        count
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io;
    use std::sync::atomic::{AtomicBool, Ordering};

    struct MockChild {
        killed: Arc<AtomicBool>,
    }

    impl ProcessChild for MockChild {
        fn kill(&self) -> io::Result<()> {
            self.killed.store(true, Ordering::SeqCst);
            Ok(())
        }
    }

    #[test]
    fn superseded_run_does_not_clear_newer_run() {
        let registry = DownloadRegistry::default();
        let (gen1, tok1) = registry.begin_track("dup");
        let old_killed = Arc::new(AtomicBool::new(false));
        registry.set_child(
            "dup",
            Arc::new(MockChild {
                killed: old_killed.clone(),
            }),
        );

        let (gen2, tok2) = registry.begin_track("dup");
        assert_ne!(gen1, gen2);
        assert!(tok1.is_cancelled());
        assert!(old_killed.load(Ordering::SeqCst));
        assert!(!tok2.is_cancelled());

        let new_killed = Arc::new(AtomicBool::new(false));
        registry.set_child(
            "dup",
            Arc::new(MockChild {
                killed: new_killed.clone(),
            }),
        );

        // Finishing the superseded run must not remove the newer run or its child.
        registry.end_track("dup", gen1);
        assert!(registry.cancel_track("dup"));
        assert!(tok2.is_cancelled());
        assert!(new_killed.load(Ordering::SeqCst));

        registry.end_track("dup", gen2);
        assert!(!registry.cancel_track("dup"));
    }
}
