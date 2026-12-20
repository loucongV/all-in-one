//! IDEA-style cross-file navigation history (`Ctrl+Alt+Left` / `Ctrl+Alt+Right`).

use std::path::PathBuf;

const MAX_NAV_HISTORY: usize = 128;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NavLocation {
    pub path: PathBuf,
    pub line: u32,
    pub col: u32,
}

#[derive(Debug, Default, Clone)]
pub struct NavHistory {
    entries: Vec<NavLocation>,
    cursor: Option<usize>,
}

impl NavHistory {
    pub fn new() -> Self {
        Self::default()
    }

    /// Records a new navigation point, dropping any forward entries after the current cursor
    /// and suppressing noise within ±3 lines of the same file.
    pub fn push(&mut self, loc: NavLocation) {
        if let Some(cur_idx) = self.cursor {
            if let Some(cur) = self.entries.get(cur_idx)
                && cur.path == loc.path
                && cur.line.abs_diff(loc.line) <= 3
            {
                self.entries[cur_idx] = loc;
                return;
            }
            self.entries.truncate(cur_idx + 1);
        }

        self.entries.push(loc);
        if self.entries.len() > MAX_NAV_HISTORY {
            let overflow = self.entries.len() - MAX_NAV_HISTORY;
            self.entries.drain(0..overflow);
        }
        self.cursor = Some(self.entries.len() - 1);
    }

    pub fn can_back(&self) -> bool {
        self.cursor.is_some_and(|i| i > 0)
    }

    pub fn can_forward(&self) -> bool {
        self.cursor
            .is_some_and(|i| i + 1 < self.entries.len())
    }

    pub fn back(&mut self) -> Option<NavLocation> {
        let cur = self.cursor?;
        if cur == 0 {
            return None;
        }
        self.cursor = Some(cur - 1);
        self.entries.get(cur - 1).cloned()
    }

    pub fn forward(&mut self) -> Option<NavLocation> {
        let cur = self.cursor?;
        if cur + 1 >= self.entries.len() {
            return None;
        }
        self.cursor = Some(cur + 1);
        self.entries.get(cur + 1).cloned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn navigates_back_forward_and_truncates_on_new_branch() {
        let mut h = NavHistory::new();
        h.push(NavLocation {
            path: PathBuf::from("/a.java"),
            line: 10,
            col: 0,
        });
        // Within ±3 lines updates in-place rather than spamming history.
        h.push(NavLocation {
            path: PathBuf::from("/a.java"),
            line: 12,
            col: 4,
        });
        h.push(NavLocation {
            path: PathBuf::from("/b.go"),
            line: 50,
            col: 2,
        });
        h.push(NavLocation {
            path: PathBuf::from("/c.ts"),
            line: 80,
            col: 1,
        });

        assert!(h.can_back());
        assert!(!h.can_forward());
        assert_eq!(h.back().unwrap().path, PathBuf::from("/b.go"));
        assert_eq!(h.back().unwrap().path, PathBuf::from("/a.java"));
        assert!(h.back().is_none());
        assert_eq!(h.forward().unwrap().path, PathBuf::from("/b.go"));

        // Pushing a new location discards `/c.ts`.
        h.push(NavLocation {
            path: PathBuf::from("/d.rs"),
            line: 1,
            col: 0,
        });
        assert!(!h.can_forward());
        assert_eq!(h.back().unwrap().path, PathBuf::from("/b.go"));
    }
}
