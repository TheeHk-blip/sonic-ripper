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
    tokens: HashMap<String, CancellationToken>,
    children: HashMap<String, Vec<(u64, Arc<dyn ProcessChild>)>>,
    next_child_id: u64,
}

impl DownloadRegistry {
    pub fn begin_track(&self, track_id: &str) -> CancellationToken {
        let token = CancellationToken::new();
        let prev = self
            .inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .tokens
            .insert(track_id.to_string(), token.clone());
        if let Some(prev_token) = prev {
            prev_token.cancel();
        }
        token
    }

    pub fn end_track(&self, track_id: &str) {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner.tokens.remove(track_id);
        inner.children.remove(track_id);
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
                .tokens
                .get(track_id)
                .is_some_and(CancellationToken::is_cancelled);
            if !cancelled {
                inner
                    .children
                    .entry(track_id.to_string())
                    .or_default()
                    .push((id, child.clone()));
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
        if let Some(list) = inner.children.get_mut(track_id) {
            list.retain(|(id, _)| *id != child_id);
            if list.is_empty() {
                inner.children.remove(track_id);
            }
        }
    }

    pub fn cancel_track(&self, track_id: &str) -> bool {
        let (found, children) = {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            let found = inner.tokens.contains_key(track_id);
            if let Some(token) = inner.tokens.get(track_id) {
                token.cancel();
            }
            let children = inner.children.remove(track_id).unwrap_or_default();
            (found, children)
        };
        for (_, child) in children {
            let _ = child.kill();
        }
        found
    }
}

