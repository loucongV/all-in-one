//! Serialized, atomic session persistence coordinator.
//!
//! Guarantees three invariants per `session_id`:
//! 1. **Per-session ordering**: Concurrent sync, async, and debounced persist tasks acquire the
//!    same per-session mutex and always read the *latest* live snapshot inside that lock, so an
//!    older timeline revision can never overwrite a newer revision.
//! 2. **Atomic commit**: Session metadata (`sessions`) and timeline rows (`session_events`) are
//!    committed in one SQLite transaction (`WorkbenchRepo::persist_session_atomic`).
//! 3. **Delete tombstone**: Deleting a session acquires the per-session lock, marks it deleted,
//!    and removes the SQLite row under the lock so a late in-flight persist can never resurrect it.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, RwLock};

use anyhow::Result;

use crate::models::SessionViewSnapshot;
use crate::repo::WorkbenchRepo;

pub(crate) struct SessionPersistence {
    per_session_locks: Mutex<HashMap<String, Arc<Mutex<()>>>>,
    persisted_revisions: Mutex<HashMap<String, u64>>,
    pending_debounced: Mutex<HashSet<String>>,
    deleted_sessions: Mutex<HashSet<String>>,
}

impl SessionPersistence {
    pub fn new(initial_revisions: HashMap<String, u64>) -> Self {
        Self {
            per_session_locks: Mutex::new(HashMap::new()),
            persisted_revisions: Mutex::new(initial_revisions),
            pending_debounced: Mutex::new(HashSet::new()),
            deleted_sessions: Mutex::new(HashSet::new()),
        }
    }

    pub fn register_new(&self, session_id: &str, revision: u64) {
        self.deleted_sessions.lock().unwrap().remove(session_id);
        self.persisted_revisions
            .lock()
            .unwrap()
            .insert(session_id.to_owned(), revision);
    }

    fn lock_for(&self, session_id: &str) -> Arc<Mutex<()>> {
        let mut guard = self.per_session_locks.lock().unwrap();
        Arc::clone(
            guard
                .entry(session_id.to_owned())
                .or_insert_with(|| Arc::new(Mutex::new(()))),
        )
    }

    /// Marks `session_id` as pending for debounced persistence; returns `true` only for the first
    /// caller in the current debounce window.
    pub fn mark_debounced_pending(&self, session_id: &str) -> bool {
        if self.deleted_sessions.lock().unwrap().contains(session_id) {
            return false;
        }
        self.pending_debounced
            .lock()
            .unwrap()
            .insert(session_id.to_owned())
    }

    pub fn clear_debounced_pending(&self, session_id: &str) {
        self.pending_debounced.lock().unwrap().remove(session_id);
    }

    /// Synchronously flushes all sessions still waiting inside the 350ms debounce window so
    /// shutting down the app never drops recent mid-turn timeline updates.
    pub fn flush_pending(
        &self,
        sessions: &RwLock<HashMap<String, SessionViewSnapshot>>,
        repo: &WorkbenchRepo,
    ) {
        let pending: Vec<String> = {
            let mut guard = self.pending_debounced.lock().unwrap();
            guard.drain().collect()
        };
        for session_id in pending {
            self.persist_latest(&session_id, true, sessions, repo);
        }
    }

    /// Serializes persistence for `session_id`: reads the latest live snapshot inside the
    /// per-session lock, skips tombstoned/evicted sessions, and writes metadata + changed timeline
    /// atomically in one transaction.
    pub fn persist_latest(
        &self,
        session_id: &str,
        include_timeline: bool,
        sessions: &RwLock<HashMap<String, SessionViewSnapshot>>,
        repo: &WorkbenchRepo,
    ) {
        let session_lock = self.lock_for(session_id);
        let _write_guard = session_lock.lock().unwrap();

        if self.deleted_sessions.lock().unwrap().contains(session_id) {
            return;
        }

        let Some((record, timeline, revision)) = sessions
            .read()
            .expect("sessions lock")
            .get(session_id)
            .map(|snap| {
                (
                    snap.record.clone(),
                    Arc::clone(&snap.timeline),
                    snap.timeline_revision,
                )
            })
        else {
            return;
        };

        let needs_timeline_write = if include_timeline {
            self.persisted_revisions
                .lock()
                .unwrap()
                .get(session_id)
                .copied()
                != Some(revision)
        } else {
            false
        };

        let result = if needs_timeline_write {
            repo.persist_session_atomic(&record, Some(&timeline))
        } else {
            repo.persist_session_atomic::<crate::models::TimelineItem>(&record, None)
        };

        match result {
            Ok(()) => {
                if needs_timeline_write {
                    self.persisted_revisions
                        .lock()
                        .unwrap()
                        .insert(session_id.to_owned(), revision);
                }
            }
            Err(err) => {
                tracing::warn!(%err, session_id, needs_timeline_write, "failed to persist session");
            }
        }
    }

    /// Tombstones `session_id` under its per-session lock, optionally deletes its SQLite row while
    /// holding that lock, and clears tracking maps so no late writer can resurrect the session.
    pub fn delete_serialized(
        &self,
        session_id: &str,
        repo: Option<&WorkbenchRepo>,
        on_evict: impl FnOnce(),
    ) -> Result<()> {
        let session_lock = self.lock_for(session_id);
        let _write_guard = session_lock.lock().unwrap();

        self.deleted_sessions
            .lock()
            .unwrap()
            .insert(session_id.to_owned());
        self.pending_debounced.lock().unwrap().remove(session_id);
        self.persisted_revisions.lock().unwrap().remove(session_id);
        on_evict();

        if let Some(repo) = repo {
            repo.delete_session(session_id)?;
        }
        // Drop the per-session lock map entry after the guard is still held by `_write_guard`
        // (any waiter already holding a clone of `Arc<Mutex<()>>` will observe `deleted_sessions`).
        self.per_session_locks.lock().unwrap().remove(session_id);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Barrier, RwLock};

    use aio_agent::AgentKind;
    use aio_platform::Database;

    use super::*;
    use crate::models::{
        GenerationSpeed, ProjectRecord, SessionRecord, SessionStatus, TimelineItem,
    };

    fn setup_repo_and_session() -> (WorkbenchRepo, Arc<RwLock<HashMap<String, SessionViewSnapshot>>>, String) {
        let db = Database::open_in_memory().unwrap();
        let repo = WorkbenchRepo::new(db);
        let now = "2026-12-24T00:00:00Z".to_owned();
        let proj = ProjectRecord {
            id: "p1".into(),
            name: "demo".into(),
            root_path: "/tmp/demo".into(),
            env: aio_platform::ExecutionEnv::Local,
            sort_order: 0,
            default_workflow_id: None,
            created_at: now.clone(),
            updated_at: now.clone(),
        };
        repo.upsert_project(&proj).unwrap();
        let rec = SessionRecord {
            id: "s1".into(),
            project_id: "p1".into(),
            agent_kind: AgentKind::Codex,
            native_session_id: None,
            title: "t1".into(),
            cwd: "/tmp/demo".into(),
            worktree_branch: None,
            status: SessionStatus::Idle,
            model_id: None,
            thought_level: None,
            mode_id: None,
            role_id: None,
            parent_iteration_session_id: None,
            context_used: 0,
            context_size: 0,
            total_input_tokens: 0,
            total_output_tokens: 0,
            total_thought_tokens: 0,
            total_cached_tokens: 0,
            last_error: None,
            pinned: false,
            archived: false,
            title_locked: false,
            created_at: now.clone(),
            updated_at: now,
        };
        repo.upsert_session(&rec).unwrap();
        let mut map = HashMap::new();
        map.insert(
            rec.id.clone(),
            SessionViewSnapshot {
                record: rec,
                config: Default::default(),
                commands: Vec::new(),
                timeline: Arc::new(Vec::new()),
                timeline_revision: 0,
                pending_permissions: Vec::new(),
                queued_prompts: Vec::new(),
                connected: false,
                generation_speed: GenerationSpeed::default(),
            },
        );
        (repo, Arc::new(RwLock::new(map)), "s1".to_owned())
    }

    #[test]
    fn concurrent_persists_never_overwrite_newer_revision_and_late_write_cannot_resurrect_deleted() {
        let (repo, sessions, sid) = setup_repo_and_session();
        let persistence = Arc::new(SessionPersistence::new(HashMap::from([(sid.clone(), 0)])));

        // Advance timeline across multiple revisions while racing multiple persistence threads.
        let repo = Arc::new(repo);
        let barrier = Arc::new(Barrier::new(4));
        let mut handles = Vec::new();
        for step in 1..=3 {
            let p = Arc::clone(&persistence);
            let s = Arc::clone(&sessions);
            let r = Arc::clone(&repo);
            let b = Arc::clone(&barrier);
            let sid_c = sid.clone();
            handles.push(std::thread::spawn(move || {
                b.wait();
                {
                    let mut guard = s.write().unwrap();
                    let snap = guard.get_mut(&sid_c).unwrap();
                    snap.push_timeline(TimelineItem::AssistantMessage {
                        id: format!("m-{step}"),
                        text: format!("reply-{step}"),
                        agent_kind: Some(AgentKind::Codex),
                    });
                }
                p.persist_latest(&sid_c, true, &s, &r);
            }));
        }
        barrier.wait();
        for h in handles {
            h.join().unwrap();
        }
        // Final catch-up persist ensures latest state matches SQLite exactly.
        persistence.persist_latest(&sid, true, &sessions, &repo);
        let loaded = repo.load_timeline(&sid).unwrap();
        assert_eq!(loaded.len(), 3, "newer revisions must never be overwritten by stale writers");

        // Now delete the session and simulate a late in-flight persist after deletion.
        persistence
            .delete_serialized(&sid, Some(&repo), || {
                sessions.write().unwrap().remove(&sid);
            })
            .unwrap();
        persistence.persist_latest(&sid, true, &sessions, &repo);
        persistence.persist_latest(&sid, false, &sessions, &repo);

        assert!(
            repo.list_sessions(None).unwrap().is_empty(),
            "late persist must never resurrect a deleted session"
        );
        assert!(repo.load_timeline(&sid).unwrap().is_empty());
    }

    #[test]
    fn flush_pending_persists_debounced_timeline_before_shutdown() {
        let (repo, sessions, sid) = setup_repo_and_session();
        let persistence = SessionPersistence::new(HashMap::new());
        persistence.register_new(&sid, 0);

        {
            let mut guard = sessions.write().unwrap();
            let snap = guard.get_mut(&sid).unwrap();
            snap.push_timeline(TimelineItem::AssistantMessage {
                id: "m-pending".into(),
                text: "saved-on-shutdown".into(),
                agent_kind: Some(AgentKind::Codex),
            });
        }
        assert!(persistence.mark_debounced_pending(&sid));
        assert!(repo.load_timeline(&sid).unwrap().is_empty());

        persistence.flush_pending(&sessions, &repo);
        let loaded = repo.load_timeline(&sid).unwrap();
        assert_eq!(loaded.len(), 1);
    }
}
