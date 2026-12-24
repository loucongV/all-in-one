//! OSC 133 command boundaries are metadata, never part of the selectable PTY text.
use std::collections::HashMap;
use std::sync::{Arc, Mutex, Weak};

use alacritty_terminal::{
    Term,
    grid::Dimensions,
    index::{Column, Line},
    term::{
        TermMode,
        cell::{CellExtra, Flags},
    },
    vte::{
        Parser, Perform,
        ansi::{Processor, StdSyncHandler},
    },
};

use crate::Replies;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CommandMark {
    pub row: usize,
    pub exit_code: i32,
}

#[derive(Default)]
pub(super) struct CommandHistory {
    pending: Option<Weak<CellExtra>>,
    completed: HashMap<usize, (Weak<CellExtra>, i32)>,
    pub(super) authenticated: bool,
    pub(super) location: Option<String>,
    pub(super) revision: u64,
}

impl CommandHistory {
    pub fn exit_code(&self, cell: &CellExtra) -> Option<i32> {
        self.completed
            .get(&(std::ptr::from_ref(cell) as usize))
            .map(|(_, code)| *code)
    }

    fn observe(&mut self, event: Boundary, term: &mut Term<Replies>) {
        if term.mode().contains(TermMode::ALT_SCREEN) {
            return;
        }
        match event {
            Boundary::Authenticated => self.authenticated = true,
            Boundary::Directory(uri) => self.location = Some(uri),
            Boundary::Start => self.pending = command_anchor(term),
            Boundary::Finish(code) => {
                self.revision = self.revision.wrapping_add(1);
                if let (Some(anchor), Some(code)) = (self.pending.take(), code)
                    && anchor.strong_count() > 0
                {
                    self.completed
                        .insert(anchor.as_ptr() as usize, (anchor, code));
                }
                // Release anchors evicted from scrollback, without scanning it on every key.
                if self.revision.is_multiple_of(128) {
                    self.completed
                        .retain(|_, (anchor, _)| anchor.strong_count() > 0);
                }
            }
        }
    }
}

// The terminal grid moves cells during wrapping, resize and scrolling. Give one
// existing cell a distinct copy of its metadata so a weak reference follows it.
// Clearing or overwriting that cell naturally invalidates the mark.
fn command_anchor(term: &mut Term<Replies>) -> Option<Weak<CellExtra>> {
    let grid = term.grid_mut();
    let cursor = grid.cursor.point;
    let mut line = Line(cursor.line.0 - i32::from(cursor.column.0 == 0));
    if line < grid.topmost_line() {
        return None;
    }
    let last = grid.last_column();
    while line > grid.topmost_line() && grid[Line(line.0 - 1)][last].flags.contains(Flags::WRAPLINE)
    {
        line.0 -= 1;
    }
    let col = (0..grid.columns())
        .map(Column)
        .find(|&col| !grid[line][col].c.is_whitespace())?;
    let cell = &mut grid[line][col];
    let extra = Arc::new(cell.extra.as_deref().cloned().unwrap_or_default());
    let anchor = Arc::downgrade(&extra);
    cell.extra = Some(extra);
    Some(anchor)
}

enum Boundary {
    Authenticated,
    Directory(String),
    Start,
    Finish(Option<i32>),
}

#[derive(Default)]
struct Notifications(Option<Boundary>);

impl Perform for Notifications {
    fn osc_dispatch(&mut self, params: &[&[u8]], _: bool) {
        self.0 = match params {
            [b"777", b"AIO-SSH"] => Some(Boundary::Authenticated),
            [b"7", uri] if uri.starts_with(b"file://") && uri.len() <= 4096 => {
                std::str::from_utf8(uri)
                    .ok()
                    .map(|value| Boundary::Directory(value.to_owned()))
            }
            [b"133", b"C", ..] => Some(Boundary::Start),
            [b"133", b"D", args @ ..] => {
                let code = args
                    .first()
                    .and_then(|bytes| std::str::from_utf8(bytes).ok()?.parse().ok());
                Some(Boundary::Finish(code))
            }
            _ => None,
        };
    }

    fn terminated(&self) -> bool {
        self.0.is_some()
    }
}

#[derive(Default)]
pub(super) struct OutputParser {
    events: Parser,
    terminal: Processor<StdSyncHandler>,
}

impl OutputParser {
    pub fn advance(
        &mut self,
        term: &mut Term<Replies>,
        history: &Mutex<CommandHistory>,
        mut bytes: &[u8],
    ) {
        // Process up to each boundary so we see the cursor before later output,
        // even when a PTY read contains multiple complete commands.
        while !bytes.is_empty() {
            let mut notification = Notifications::default();
            let consumed = self
                .events
                .advance_until_terminated(&mut notification, bytes);
            self.terminal.advance(term, &bytes[..consumed]);
            if let Some(event) = notification.0 {
                history.lock().unwrap().observe(event, term);
            }
            bytes = &bytes[consumed..];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Size, options};
    use std::sync::mpsc;

    #[test]
    fn ssh_metadata_survives_fragmented_output() {
        let size = Size {
            rows: 5,
            cols: 50,
            cell_height: 16,
            cell_width: 8,
        };
        let replies = Replies {
            writer: Weak::<mpsc::Sender<Vec<u8>>>::new(),
            size: Arc::new(Mutex::new(size)),
        };
        let mut term = Term::new(options(100), &size, replies);
        let history = Mutex::new(CommandHistory::default());
        let mut parser = OutputParser::default();
        for chunk in
            b"\x1b]777;AIO-SSH\x07\x1b]7;file://local-fixture/srv/app\x07\x1b[?2004hWelcome"
                .chunks(2)
        {
            parser.advance(&mut term, &history, chunk);
        }
        let meta = history.lock().unwrap();
        assert!(meta.authenticated);
        assert_eq!(
            meta.location.as_deref(),
            Some("file://local-fixture/srv/app")
        );
    }

    #[test]
    fn status_tracks_wrapped_input_across_scrolling_resizing_and_clear() {
        let size = Size {
            rows: 4,
            cols: 8,
            cell_height: 16,
            cell_width: 8,
        };
        let replies = Replies {
            writer: Weak::<mpsc::Sender<Vec<u8>>>::new(),
            size: Arc::new(Mutex::new(size)),
        };
        let mut term = Term::new(options(100), &size, replies);
        let history = Mutex::new(CommandHistory::default());
        let mut parser = OutputParser::default();
        let marks = |term: &Term<Replies>| {
            let commands = history.lock().unwrap();
            term.renderable_content()
                .display_iter
                .filter_map(|cell| {
                    let code = commands.exit_code(cell.extra.as_deref()?)?;
                    Some((cell.c, code))
                })
                .collect::<Vec<_>>()
        };

        let output = b"$ long command\r\n\x1b]133;C\x07out\r\n\x1b]133;D;12\x07# ok\r\n\x1b]133;C\x1b\\\x1b]133;D;0\x1b\\";
        for chunk in output.chunks(3) {
            parser.advance(&mut term, &history, chunk);
        }
        assert_eq!(marks(&term), [('#', 0)]);
        term.scroll_display(alacritty_terminal::grid::Scroll::Top);
        assert_eq!(marks(&term), [('$', 12), ('#', 0)]);
        term.resize(Size {
            cols: 24,
            rows: 7,
            ..size
        });
        assert_eq!(marks(&term), [('$', 12), ('#', 0)]);
        parser.advance(
            &mut term,
            &history,
            b"\x1b[2J\x1b[3J\x1b[Hnew\r\n\x1b]133;D;9\x07",
        );
        assert!(marks(&term).is_empty());
    }
}
