//! Shell lifetime and VT emulation are independent of the view displaying the grid.
mod commands;
mod input;
mod prompt;
mod shell;
pub use alacritty_terminal::term::cell::Flags;
pub use alacritty_terminal::vte::ansi::{Color, CursorShape, NamedColor};
pub use commands::CommandMark;
use commands::{CommandHistory, OutputParser};
pub use input::encode_key;
pub use prompt::PromptStyle;
pub use shell::{SftpDock, Shell, TerminalSettings, native_shells};

use std::io::{Read, Write};
use std::sync::{
    Arc, Mutex, MutexGuard, Weak,
    atomic::{AtomicBool, Ordering},
    mpsc,
};
use std::thread;
use std::time::{Duration, Instant};

const PTY_RESIZE_DEBOUNCE: Duration = Duration::from_millis(80);

#[derive(Debug)]
struct PtyResizeCoalescer {
    applied: Size,
    pending: Option<(Size, Instant)>,
    last_applied: Option<Instant>,
    was_dragging: bool,
}

impl PtyResizeCoalescer {
    fn new(initial: Size) -> Self {
        Self {
            applied: initial,
            pending: None,
            last_applied: None,
            was_dragging: false,
        }
    }

    fn mark_applied(&mut self, size: Size, now: Instant) {
        self.applied = size;
        self.pending = None;
        self.last_applied = Some(now);
    }

    /// Returns `Some(size)` when `master.resize` should run right now, or `None` when the
    /// resize has been coalesced into `pending` to avoid spamming Windows ConPTY during drags.
    fn request(&mut self, size: Size, dragging: bool, now: Instant) -> Option<Size> {
        self.was_dragging = dragging;
        if size == self.applied && self.pending.is_none() {
            return None;
        }
        let rapid = self
            .last_applied
            .is_some_and(|prev| now.saturating_duration_since(prev) < PTY_RESIZE_DEBOUNCE);
        if dragging || (rapid && size != self.applied) {
            if size == self.applied {
                self.pending = None;
            } else {
                self.pending = Some((size, now));
            }
            return None;
        }
        if size == self.applied {
            self.pending = None;
            return None;
        }
        self.mark_applied(size, now);
        Some(size)
    }

    /// Flushes any coalesced resize once a drag transitions from active to released or after
    /// `PTY_RESIZE_DEBOUNCE` of quiet. Sub-cell repaints while not dragging must not bypass
    /// the debounce timer.
    fn poll_same_size(&mut self, dragging: bool, now: Instant) -> Option<Size> {
        let ended_drag = self.was_dragging && !dragging;
        self.was_dragging = dragging;
        if dragging {
            return None;
        }
        self.poll_flush(ended_drag, now)
    }

    /// Flushes any coalesced resize once the drag stops or after `PTY_RESIZE_DEBOUNCE` of quiet.
    fn poll_flush(&mut self, force: bool, now: Instant) -> Option<Size> {
        let (size, queued_at) = self.pending?;
        if !force && now.saturating_duration_since(queued_at) < PTY_RESIZE_DEBOUNCE {
            return None;
        }
        self.pending = None;
        if size == self.applied {
            return None;
        }
        self.mark_applied(size, now);
        Some(size)
    }
}

use alacritty_terminal::{
    Term,
    event::{Event, EventListener, WindowSize},
    grid::{Dimensions, Scroll},
    index::{Boundary, Column, Line, Point, Side},
    selection::{Selection, SelectionType},
    term::{Config, Osc52, TermMode, search::RegexSearch},
    vte::ansi::Rgb,
};
use anyhow::{Context, Result, ensure};
use portable_pty::{Child, MasterPty, PtySize, native_pty_system};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Size {
    pub cols: u16,
    pub rows: u16,
    pub cell_width: u16,
    pub cell_height: u16,
}

impl Dimensions for Size {
    fn total_lines(&self) -> usize {
        self.rows as usize
    }
    fn screen_lines(&self) -> usize {
        self.rows as usize
    }
    fn columns(&self) -> usize {
        self.cols as usize
    }
}

impl Size {
    fn pty(self) -> PtySize {
        PtySize {
            rows: self.rows,
            cols: self.cols,
            pixel_width: self.cols.saturating_mul(self.cell_width),
            pixel_height: self.rows.saturating_mul(self.cell_height),
        }
    }
}

struct Replies {
    writer: Weak<mpsc::Sender<Vec<u8>>>,
    size: Arc<Mutex<Size>>,
}

impl EventListener for Replies {
    fn send_event(&self, event: Event) {
        let response = match event {
            Event::PtyWrite(text) => text,
            Event::TextAreaSizeRequest(format) => {
                let viewport = *self.size.lock().unwrap();
                format(WindowSize {
                    num_lines: viewport.rows,
                    num_cols: viewport.cols,
                    cell_width: viewport.cell_width,
                    cell_height: viewport.cell_height,
                })
            }
            Event::ColorRequest(index, format) => {
                format(if index == NamedColor::Background as usize {
                    Rgb {
                        r: 14,
                        g: 15,
                        b: 18,
                    }
                } else {
                    Rgb {
                        r: 236,
                        g: 238,
                        b: 242,
                    }
                })
            }
            _ => return,
        };
        if let Some(writer) = self.writer.upgrade() {
            let _ = writer.send(response.into_bytes());
        }
    }
}

fn options(history: usize) -> Config {
    Config {
        scrolling_history: history.min(100_000),
        osc52: Osc52::Disabled,
        ..Default::default()
    }
}

#[cfg(target_os = "linux")]
fn linux_askpass_path(aio_pid: u32) -> String {
    // A rebuild can unlink the running binary. Keep the proc link intact, and
    // name AIO explicitly because /proc/self would point to the SSH child.
    format!("/proc/{aio_pid}/exe")
}

pub struct Terminal {
    master: Box<dyn MasterPty + Send>,
    child: Option<Box<dyn Child + Send + Sync>>,
    ssh_credential: Option<Arc<aio_platform::ssh::OneTimeCredential>>,
    sftp: Option<aio_platform::ssh::sftp::Endpoint>,
    writer: Arc<mpsc::Sender<Vec<u8>>>,
    size: Arc<Mutex<Size>>,
    pty_resize: Mutex<PtyResizeCoalescer>,
    screen: Arc<Mutex<Term<Replies>>>,
    commands: Arc<Mutex<CommandHistory>>,
    dirty: Arc<AtomicBool>,
    pub exit: Option<String>,
}

impl Terminal {
    pub fn spawn(shell: &Shell, cwd: Option<&str>, settings: &TerminalSettings) -> Result<Self> {
        Self::spawn_with_size(shell, cwd, settings, None)
    }

    pub fn spawn_with_size(
        shell: &Shell,
        cwd: Option<&str>,
        settings: &TerminalSettings,
        initial_size: Option<Size>,
    ) -> Result<Self> {
        let command = shell.command(cwd, settings.prompt)?;
        Self::spawn_command_with_size(command, settings.history, initial_size)
    }

    pub fn spawn_ssh(host: &aio_platform::ssh::Host, history: usize) -> Result<Self> {
        Self::spawn_ssh_with_credential(host, history, None)
    }

    pub fn spawn_ssh_with_credential(
        host: &aio_platform::ssh::Host,
        history: usize,
        temporary: Option<Arc<aio_platform::ssh::OneTimeCredential>>,
    ) -> Result<Self> {
        Self::spawn_ssh_with_credential_and_size(host, history, temporary, None)
    }

    pub fn spawn_ssh_with_credential_and_size(
        host: &aio_platform::ssh::Host,
        history: usize,
        temporary: Option<Arc<aio_platform::ssh::OneTimeCredential>>,
        initial_size: Option<Size>,
    ) -> Result<Self> {
        use aio_platform::{ExecutionEnv, ssh::ASKPASS_ID};
        let mut invocation = host.invocation(temporary.as_deref())?;
        let sftp = aio_platform::ssh::sftp::Endpoint::prepare(host, &mut invocation)?;
        let mut command = match &host.env {
            ExecutionEnv::Local => portable_pty::CommandBuilder::new("ssh"),
            ExecutionEnv::Wsl { distro } => {
                let mut cmd = portable_pty::CommandBuilder::new("wsl.exe");
                cmd.args(["-d", distro, "--exec", "ssh"]);
                cmd
            }
        };
        command.args(invocation.args);
        command.env("TERM", "xterm-256color");
        command.env("TERM_PROGRAM", "AIO");
        command.env_remove("SSH_ASKPASS");
        command.env("SSH_ASKPASS_REQUIRE", "never");
        command.env_remove(ASKPASS_ID);
        if let Some(reference) = invocation.askpass_id {
            command.env(ASKPASS_ID, reference);
            #[cfg(target_os = "linux")]
            let askpass = linux_askpass_path(std::process::id());
            #[cfg(not(target_os = "linux"))]
            let askpass = std::env::current_exe()?;
            command.env("SSH_ASKPASS", askpass);
            command.env("SSH_ASKPASS_REQUIRE", "force");
        }
        let mut terminal = Self::spawn_command_with_size(command, history, initial_size)?;
        terminal.ssh_credential = temporary;
        terminal.sftp = Some(sftp);
        Ok(terminal)
    }

    pub fn sftp(&self) -> Option<&aio_platform::ssh::sftp::Endpoint> {
        self.sftp.as_ref()
    }

    pub fn remote_session(&self) -> (bool, Option<String>) {
        let commands = self.commands.lock().unwrap();
        (commands.authenticated, commands.location.clone())
    }

    #[cfg(test)]
    fn spawn_command(command: portable_pty::CommandBuilder, history: usize) -> Result<Self> {
        Self::spawn_command_with_size(command, history, None)
    }

    fn spawn_command_with_size(
        command: portable_pty::CommandBuilder,
        history: usize,
        initial_size: Option<Size>,
    ) -> Result<Self> {
        let size = initial_size
            .filter(|s| s.cols >= 2 && s.rows >= 1)
            .unwrap_or(Size {
                cols: 100,
                rows: 26,
                cell_width: 8,
                cell_height: 19,
            });
        let pair = native_pty_system().openpty(size.pty())?;
        let mut reader = pair.master.try_clone_reader()?;
        let mut output = pair.master.take_writer()?;
        let child = pair
            .slave
            .spawn_command(command)
            .context("启动 Shell 失败")?;
        drop(pair.slave);
        let (tx, rx) = mpsc::channel::<Vec<u8>>();
        let writer = Arc::new(tx);
        let viewport = Arc::new(Mutex::new(size));
        let replies = Replies {
            writer: Arc::downgrade(&writer),
            size: viewport.clone(),
        };
        let screen = Arc::new(Mutex::new(Term::new(options(history), &size, replies)));
        let dirty = Arc::new(AtomicBool::new(true));
        // A long paste must not block painting or the PTY reader.
        thread::spawn(move || {
            for bytes in rx {
                if output
                    .write_all(&bytes)
                    .and_then(|_| output.flush())
                    .is_err()
                {
                    break;
                }
            }
        });
        let grid = screen.clone();
        let commands = Arc::new(Mutex::new(CommandHistory::default()));
        let history = commands.clone();
        let pending = dirty.clone();
        thread::spawn(move || {
            let mut parser = OutputParser::default();
            let mut bytes = [0u8; 16384];
            loop {
                let n = match reader.read(&mut bytes) {
                    Ok(0) => break,
                    Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(_) => break,
                    Ok(n) => n,
                };
                parser.advance(&mut grid.lock().unwrap(), &history, &bytes[..n]);
                pending.store(true, Ordering::Release);
            }
        });
        Ok(Self {
            master: pair.master,
            child: Some(child),
            ssh_credential: None,
            sftp: None,
            writer,
            size: viewport,
            pty_resize: Mutex::new(PtyResizeCoalescer::new(size)),
            screen,
            commands,
            dirty,
            exit: None,
        })
    }

    fn grid(&self) -> MutexGuard<'_, Term<Replies>> {
        self.screen.lock().unwrap()
    }

    pub fn command_revision(&self) -> u64 {
        self.commands.lock().unwrap().revision
    }

    pub fn working_directory(&self) -> Option<String> {
        #[cfg(target_os = "linux")]
        if let Some(pid) = self.child.as_ref()?.process_id() {
            let path = std::fs::read_link(format!("/proc/{pid}/cwd")).ok()?;
            return path.to_str().map(str::to_owned);
        }
        None
    }

    pub fn poll(&mut self) -> bool {
        if self.ssh_credential.is_some() && self.commands.lock().unwrap().authenticated {
            self.ssh_credential = None;
        }
        if self.exit.is_none() {
            let pending = self
                .pty_resize
                .lock()
                .unwrap()
                .poll_flush(false, Instant::now());
            if let Some(size) = pending {
                let _ = self.master.resize(size.pty());
            }
        }
        if let Some(child) = &mut self.child {
            match child.try_wait() {
                Ok(Some(exit)) => self.exit = Some(format!("已退出 · {}", exit.exit_code())),
                Ok(None) => return self.dirty.swap(false, Ordering::AcqRel),
                Err(err) => self.exit = Some(err.to_string()),
            }
            self.child = None;
            self.ssh_credential = None;
            return true;
        }
        self.dirty.swap(false, Ordering::AcqRel)
    }

    pub fn resize(&self, size: Size) -> Result<()> {
        ensure!(size.cols >= 2 && size.rows >= 1, "终端尺寸无效");
        if self.size() == size {
            if self.exit.is_none()
                && let Some(pending) = self
                    .pty_resize
                    .lock()
                    .unwrap()
                    .poll_flush(true, Instant::now())
            {
                self.master.resize(pending.pty())?;
            }
            return Ok(());
        }
        if self.exit.is_none() {
            self.master.resize(size.pty())?;
            self.pty_resize
                .lock()
                .unwrap()
                .mark_applied(size, Instant::now());
        }
        let mut screen = self.grid();
        *self.size.lock().unwrap() = size;
        screen.resize(size);
        Ok(())
    }

    /// Updates the rendered terminal grid immediately while coalescing rapid OS PTY
    /// `master.resize` calls (e.g. live seam dragging on Windows ConPTY) so shells receive
    /// a single clean `SIGWINCH` once resizing settles.
    pub fn resize_coalesced(&self, size: Size, dragging: bool) -> Result<()> {
        ensure!(size.cols >= 2 && size.rows >= 1, "终端尺寸无效");
        let now = Instant::now();
        let grid_changed = self.size() != size;
        if grid_changed {
            let mut screen = self.grid();
            *self.size.lock().unwrap() = size;
            screen.resize(size);
        }
        if self.exit.is_none() {
            let pty_size = {
                let mut coalescer = self.pty_resize.lock().unwrap();
                if grid_changed {
                    coalescer.request(size, dragging, now)
                } else {
                    coalescer.poll_same_size(dragging, now)
                }
            };
            if let Some(target) = pty_size {
                self.master.resize(target.pty())?;
            }
        }
        Ok(())
    }

    pub fn size(&self) -> Size {
        *self.size.lock().unwrap()
    }

    pub fn set_history(&self, history: usize) {
        self.grid().set_options(options(history));
    }

    pub fn send(&self, bytes: impl Into<Vec<u8>>) -> Result<()> {
        ensure!(self.exit.is_none(), "终端已退出");
        let mut screen = self.grid();
        screen.selection = None;
        screen.scroll_display(Scroll::Bottom);
        drop(screen);
        self.writer
            .send(bytes.into())
            .map_err(|_| anyhow::anyhow!("终端输入已关闭"))
    }

    pub fn paste(&self, text: &str) -> Result<()> {
        let text = text
            .replace("\r\n", "\n")
            .replace('\r', "\n")
            .replace(['\x1b', '\0'], "");
        if self.grid().mode().contains(TermMode::BRACKETED_PASTE) {
            self.send(format!("\x1b[200~{text}\x1b[201~"))
        } else {
            self.send(text.replace('\n', "\r"))
        }
    }

    /// Writes a secret directly to the PTY without touching the OS clipboard or bracketed paste
    /// escapes (which `sudo` / `ssh` / `read -s` would otherwise treat as part of the password).
    pub fn send_secret(&self, secret: &str, submit_enter: bool) -> Result<()> {
        let clean: String = secret
            .chars()
            .filter(|ch| !matches!(ch, '\r' | '\n' | '\0' | '\x1b'))
            .collect();
        ensure!(!clean.is_empty(), "密码内容为空");
        let mut payload = clean.into_bytes();
        if submit_enter {
            payload.push(b'\r');
        }
        self.send(payload)
    }

    /// Sends a vault command snippet to the terminal, optionally pressing Enter to execute.
    pub fn send_command_snippet(&self, command: &str, execute: bool) -> Result<()> {
        let trimmed = command.trim_end_matches(['\r', '\n']);
        ensure!(!trimmed.is_empty(), "命令内容为空");
        self.paste(trimmed)?;
        if execute {
            self.send(b"\r".as_slice())?;
        }
        Ok(())
    }

    /// Inspects the active cursor line (and the line immediately above if the cursor is at column 0)
    /// to detect interactive `sudo` / SSH / passphrase prompts waiting for password input.
    pub fn detect_password_prompt(&self) -> Option<String> {
        if self.exit.is_some() {
            return None;
        }
        let screen = self.grid();
        if screen.mode().contains(TermMode::ALT_SCREEN) {
            return None;
        }
        let grid = screen.grid();
        let cursor_line = grid.cursor.point.line;
        let cols = grid.columns();
        let extract_line = |line: Line| -> String {
            let mut s = String::with_capacity(cols.min(160));
            for col in 0..cols {
                let cell = &grid[Point::new(line, Column(col))];
                if cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
                    continue;
                }
                s.push(cell.c);
            }
            s.trim().to_owned()
        };

        let current = extract_line(cursor_line);
        if let Some(matched) = match_password_prompt_line(&current) {
            return Some(matched);
        }
        if current.is_empty() && cursor_line.0 > 0 {
            let above = extract_line(Line(cursor_line.0 - 1));
            if let Some(matched) = match_password_prompt_line(&above) {
                return Some(matched);
            }
        }
        None
    }

    pub fn awaiting_prompt(&self) -> bool {
        let screen = self.grid();
        self.exit.is_none()
            && screen.grid().cursor.point.column.0 == 0
            && !screen
                .mode()
                .intersects(TermMode::BRACKETED_PASTE | TermMode::ALT_SCREEN)
    }

    pub fn insert_command(&self, text: &str) -> Result<()> {
        #[cfg(unix)]
        if let Some(pid) = self.master.process_group_leader() {
            ensure!(
                self.child.as_ref().and_then(|child| child.process_id()) == Some(pid as u32),
                "当前有前台任务，请返回 Shell 后重试"
            );
        }
        ensure!(
            !text.chars().any(|ch| ch.is_control() && ch != '\n'),
            "命令含有控制字符，请检查后手动输入"
        );
        let mode = *self.grid().mode();
        ensure!(
            !mode.contains(TermMode::ALT_SCREEN),
            "请先退出全屏程序并返回 Shell"
        );
        if mode.contains(TermMode::BRACKETED_PASTE) {
            self.send(format!("\x1b[200~{text}\x1b[201~"))
        } else {
            ensure!(
                !text.contains('\n'),
                "当前 Shell 无法安全填入多行命令，请逐行复制"
            );
            self.send(text.as_bytes())
        }
    }

    pub fn app_cursor(&self) -> bool {
        self.grid().mode().contains(TermMode::APP_CURSOR)
    }

    pub fn scroll(&self, lines: i32) {
        let mut screen = self.grid();
        if screen
            .mode()
            .contains(TermMode::ALT_SCREEN | TermMode::ALTERNATE_SCROLL)
        {
            let prefix = if screen.mode().contains(TermMode::APP_CURSOR) {
                "\x1bO"
            } else {
                "\x1b["
            };
            let code = if lines > 0 { "A" } else { "B" };
            let _ = self.writer.send(
                format!("{prefix}{code}")
                    .repeat(lines.unsigned_abs().min(50) as usize)
                    .into_bytes(),
            );
        } else {
            screen.scroll_display(Scroll::Delta(lines));
        }
    }

    pub fn mouse(&self, col: usize, row: usize, button: u8, release: bool) -> bool {
        let screen = self.grid();
        let mode = screen.mode();
        if !mode.intersects(TermMode::MOUSE_MODE) {
            return false;
        }
        if button == 32 && !mode.intersects(TermMode::MOUSE_DRAG | TermMode::MOUSE_MOTION) {
            return true;
        }
        let (x, y) = (col + 1, row + 1);
        let bytes = if mode.contains(TermMode::SGR_MOUSE) {
            format!("\x1b[<{button};{x};{y}{}", if release { 'm' } else { 'M' }).into_bytes()
        } else if x < 224 && y < 224 {
            vec![
                27,
                b'[',
                b'M',
                32 + if release { 3 } else { button },
                32 + x as u8,
                32 + y as u8,
            ]
        } else {
            return true;
        };
        let _ = self.writer.send(bytes);
        true
    }

    pub fn selected_text(&self) -> Option<String> {
        self.grid().selection_to_string().filter(|s| !s.is_empty())
    }

    pub fn clear_selection(&self) {
        self.grid().selection = None;
    }

    /// Returns `((anchor_col, top_row, bottom_row), selected_line_count)` for the active
    /// non-whitespace selection under a single grid lock so per-frame bubble positioning never
    /// locks or extracts selection text multiple times.
    pub fn selection_bubble_info(&self) -> Option<((usize, usize, usize), usize)> {
        let screen = self.grid();
        let range = screen.selection.as_ref()?.to_range(&screen)?;
        let offset = screen.grid().display_offset() as i32;
        let rows = screen.screen_lines() as i32;
        if rows <= 0 {
            return None;
        }
        let start_row = range.start.line.0 + offset;
        let end_row = range.end.line.0 + offset;
        if end_row < 0 || start_row >= rows {
            return None;
        }
        let text = screen.selection_to_string()?;
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return None;
        }
        let vis_top = start_row.max(0) as usize;
        let vis_bottom = end_row.min(rows - 1) as usize;
        let anchor_col = if start_row >= 0 {
            range.start.column.0
        } else {
            0
        };
        let line_count = trimmed.lines().count().max(1);
        Some(((anchor_col, vis_top, vis_bottom), line_count))
    }

    pub fn select(&self, col: usize, row: usize, right: bool, clicks: usize) {
        let mut screen = self.grid();
        let at = grid_point(&screen, col, row);
        let side = if right { Side::Right } else { Side::Left };
        match clicks {
            0 => {
                if let Some(selection) = &mut screen.selection {
                    selection.update(at, side);
                }
            }
            1 => screen.selection = Some(Selection::new(SelectionType::Simple, at, side)),
            2 => screen.selection = Some(Selection::new(SelectionType::Semantic, at, side)),
            _ => screen.selection = Some(Selection::new(SelectionType::Lines, at, side)),
        }
    }

    pub fn link(&self, col: usize, row: usize) -> Option<String> {
        let screen = self.grid();
        let at = grid_point(&screen, col, row);
        let line = &screen.grid()[at.line];
        let url = if let Some(link) = line[at.column].hyperlink() {
            link.uri().to_owned()
        } else {
            let mut start = at.column.0;
            while start > 0 && !line[Column(start - 1)].c.is_whitespace() {
                start -= 1;
            }
            (start..screen.columns())
                .map(|idx| line[Column(idx)].c)
                .take_while(|c| !c.is_whitespace())
                .collect::<String>()
                .trim_matches(&['"', '\'', '(', ')', '<', '>', ',', '.', '[', ']'][..])
                .to_owned()
        };
        (url.starts_with("https://") || url.starts_with("http://")).then_some(url)
    }

    pub fn find(&self, query: &str, backwards: bool) -> bool {
        if query.is_empty() {
            return false;
        }
        let literal = query.chars().fold(String::new(), |mut pattern, ch| {
            if r"\.^$|?*+()[]{}-".contains(ch) {
                pattern.push('\\');
            }
            pattern.push(ch);
            pattern
        });
        let Ok(mut regex) = RegexSearch::new(&literal) else {
            return false;
        };
        let mut screen = self.grid();
        let direction = if backwards { Side::Left } else { Side::Right };
        let range = screen.selection.as_ref().and_then(|s| s.to_range(&screen));
        let origin = match (range, backwards) {
            (Some(range), false) => range.end.add(&*screen, Boundary::None, 1),
            (Some(range), true) => range.start.sub(&*screen, Boundary::None, 1),
            (None, true) => grid_point(&screen, screen.columns() - 1, screen.screen_lines() - 1),
            (None, false) => grid_point(&screen, 0, 0),
        };
        let Some(found) = screen.search_next(&mut regex, origin, direction, Side::Left, None)
        else {
            return false;
        };
        let mut selection = Selection::new(SelectionType::Simple, *found.start(), Side::Left);
        selection.update(*found.end(), Side::Right);
        screen.scroll_to_point(*found.start());
        screen.selection = Some(selection);
        true
    }

    pub fn frame(&self) -> Frame {
        let screen = self.grid();
        let view = screen.renderable_content();
        let offset = view.display_offset as i32;
        let est_cap = (screen.columns().saturating_mul(screen.screen_lines()) / 4).max(64);
        let mut cells = Vec::with_capacity(est_cap);
        let history = self.commands.lock().unwrap();
        let mut commands = Vec::new();
        for entry in view.display_iter {
            if let Some(exit_code) = entry
                .extra
                .as_deref()
                .and_then(|extra| history.exit_code(extra))
            {
                commands.push(CommandMark {
                    row: (entry.point.line.0 + offset) as usize,
                    exit_code,
                });
            }
            let flags = entry.flags;
            if flags.contains(Flags::WIDE_CHAR_SPACER) {
                continue;
            }
            let selected = view
                .selection
                .as_ref()
                .is_some_and(|s| s.contains(entry.point));
            let cursor =
                entry.point == view.cursor.point && view.cursor.shape != CursorShape::Hidden;
            if !selected
                && !cursor
                && entry.c == ' '
                && entry.bg == Color::Named(NamedColor::Background)
                && !flags.intersects(Flags::INVERSE | Flags::ALL_UNDERLINES | Flags::STRIKEOUT)
            {
                continue;
            }
            let c = if flags.contains(Flags::HIDDEN) {
                ' '
            } else {
                entry.c
            };
            let zerowidth = if flags.contains(Flags::HIDDEN) {
                None
            } else {
                entry
                    .zerowidth()
                    .filter(|marks| !marks.is_empty())
                    .map(|marks| marks.to_vec().into_boxed_slice())
            };
            cells.push(Cell {
                row: (entry.point.line.0 + offset) as usize,
                col: entry.point.column.0,
                c,
                zerowidth,
                flags,
                fg: entry.fg,
                bg: entry.bg,
                selected,
                cursor: cursor.then_some(view.cursor.shape),
            });
        }
        Frame {
            cells,
            commands,
            offset: view.display_offset,
            history: screen.history_size(),
        }
    }
}

fn grid_point(screen: &Term<Replies>, col: usize, row: usize) -> Point {
    Point::new(
        Line(row.min(screen.screen_lines() - 1) as i32 - screen.grid().display_offset() as i32),
        Column(col.min(screen.columns() - 1)),
    )
}

pub struct Frame {
    pub cells: Vec<Cell>,
    pub commands: Vec<CommandMark>,
    pub offset: usize,
    pub history: usize,
}
pub struct Cell {
    pub col: usize,
    pub row: usize,
    /// Primary Unicode scalar rendered in this cell (zero heap allocation for normal cells).
    pub c: char,
    /// Optional combining marks (zero-width characters) attached to `c`.
    pub zerowidth: Option<Box<[char]>>,
    pub fg: Color,
    pub bg: Color,
    pub flags: Flags,
    pub selected: bool,
    pub cursor: Option<CursorShape>,
}

impl Cell {
    pub fn push_text_to(&self, out: &mut String) {
        out.push(self.c);
        if let Some(marks) = &self.zerowidth {
            out.extend(marks.iter().copied());
        }
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            thread::spawn(move || {
                if matches!(child.try_wait(), Ok(None)) {
                    let _ = child.kill();
                }
                let _ = child.wait();
            });
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[cfg(target_os = "linux")]
    #[test]
    fn askpass_can_run_after_the_application_binary_is_replaced() {
        use std::process::{Command, Stdio};

        let dir = tempfile::tempdir().unwrap();
        let binary = dir.path().join("aio");
        std::fs::copy("/bin/cat", &binary).unwrap();
        // Sibling test threads may concurrently fork while `copy`'s write fd is briefly open,
        // causing transient Linux `ETXTBSY`; retry briefly until the child execs.
        let mut app = {
            let mut spawned = None;
            for _ in 0..20 {
                match Command::new(&binary).stdin(Stdio::piped()).spawn() {
                    Ok(child) => {
                        spawned = Some(child);
                        break;
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::ExecutableFileBusy => {
                        thread::sleep(Duration::from_millis(15));
                    }
                    Err(err) => panic!("failed to spawn temporary binary: {err}"),
                }
            }
            spawned.expect("spawn temporary binary after ETXTBSY retries")
        };
        std::fs::remove_file(&binary).unwrap();
        std::fs::copy("/bin/false", &binary).unwrap();

        let result = Command::new(linux_askpass_path(app.id()))
            .stdin(Stdio::null())
            .status();
        assert!(app.wait().unwrap().success());
        assert!(result.unwrap().success());
    }

    fn wait(terminal: &mut Terminal, condition: impl Fn(&Terminal) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            terminal.poll();
            if condition(terminal) {
                return;
            }
            thread::sleep(Duration::from_millis(10));
        }
        panic!(
            "terminal did not reach expected state: {}",
            contents(terminal)
        );
    }

    fn contents(terminal: &Terminal) -> String {
        let mut out = String::new();
        for cell in terminal.frame().cells {
            cell.push_text_to(&mut out);
        }
        out
    }

    #[test]
    fn bash_keeps_aliases_hooks_and_exit_status_without_changing_the_native_prompt() {
        let home = tempfile::tempdir().unwrap();
        // Canonicalize on macOS where `/var` symlinks to `/private/var`, otherwise Bash's `PWD`
        // differs from `HOME` and `\w` never collapses to `~`.
        let home_dir = std::fs::canonicalize(home.path()).unwrap();
        let profile = home_dir.join(".bashrc");
        let rc = r#"
alias greeting='echo alias-ok'
STARSHIP_PROMPT_COMMAND='hook=hook-ok'
starship_precmd() { PS1='native> '; }
PROMPT_COMMAND=starship_precmd
"#;
        std::fs::write(&profile, rc).unwrap();
        let launch = |style| {
            let mut command = Shell::Local("/bin/bash".into())
                .command(None, style)
                .unwrap();
            command.env("HOME", &home_dir);
            command.env("HISTFILE", "/dev/null");
            command.env("BASH_SILENCE_DEPRECATION_WARNING", "1");
            command.cwd(&home_dir);
            Terminal::spawn_command(command, 100).unwrap()
        };
        let mut native = launch(PromptStyle::default());
        wait(&mut native, |term| contents(term).contains("native>"));
        assert!(native.frame().commands.is_empty());
        native.send("false\r").unwrap();
        wait(&mut native, |term| {
            contents(term).matches("native>").count() >= 2
        });
        native.send("echo status=$?; greeting\r").unwrap();
        wait(&mut native, |term| {
            contents(term).matches("native>").count() >= 3
        });
        // macOS still ships Bash 3, which predates the PS0 command-start hook.
        #[cfg(target_os = "linux")]
        {
            let marks = native.frame().commands;
            assert_eq!(marks.len(), 2);
            assert_eq!(marks[0].exit_code, 1);
            assert_eq!(marks[1].exit_code, 0);
        }
        let output = contents(&native);
        assert!(output.contains("status=1alias-ok"), "{output}");
        assert!(!output.contains("AIO"));
        assert!(native.find("native> false", false));
        assert_eq!(native.selected_text().as_deref(), Some("native> false"));

        let mut minimal = launch(PromptStyle::Minimal);
        wait(&mut minimal, |term| contents(term).contains("~❯"));
        minimal.send("echo \"$hook\"; cd /\r").unwrap();
        wait(&mut minimal, |term| contents(term).contains("/❯"));
        let output = contents(&minimal);
        assert!(output.contains("hook-ok"), "{output}");
        assert!(!output.contains("native>") && !output.contains("AIO"));
        assert_eq!(std::fs::read_to_string(profile).unwrap(), rc);
    }

    #[test]
    fn interactive_pty_resizes_renders_wide_text_searches_and_exits() {
        let mut terminal = Terminal::spawn(
            &Shell::Local("/bin/sh".into()),
            Some("/tmp"),
            &TerminalSettings::default(),
        )
        .unwrap();
        terminal
            .resize(Size {
                rows: 19,
                cols: 72,
                cell_width: 8,
                cell_height: 16,
            })
            .unwrap();
        terminal.send("stty size; printf '\\033[32m中%s\\033[0m\\n' 文; printf 'https://example.org\\n'\r").unwrap();
        wait(&mut terminal, |term| {
            contents(term).contains("中文") && contents(term).contains("1972")
        });
        let snapshot = terminal.frame();
        let chinese = snapshot
            .cells
            .iter()
            .find(|cell| {
                cell.c == '中'
                    && cell.zerowidth.is_none()
                    && cell.flags.contains(Flags::WIDE_CHAR)
                    && cell.fg == Color::Named(NamedColor::Green)
            })
            .unwrap();
        assert_eq!(
            terminal.link(1, chinese.row + 1).as_deref(),
            Some("https://example.org")
        );
        assert!(terminal.find("中文", false));
        assert_eq!(terminal.selected_text().as_deref(), Some("中文"));
        assert!(!terminal.find("no such output", true));
        terminal.send("exit 7\r").unwrap();
        wait(&mut terminal, |term| term.exit.is_some());
        assert_eq!(terminal.exit.as_deref(), Some("已退出 · 7"));
        assert!(terminal.send("echo ignored\r").is_err());
    }

    #[test]
    fn agent_snippets_wait_for_enter_and_reject_unsafe_input() {
        let mut terminal = Terminal::spawn(
            &Shell::Local("/bin/sh".into()),
            Some("/tmp"),
            &TerminalSettings::default(),
        )
        .unwrap();
        wait(&mut terminal, |term| !term.awaiting_prompt());
        for invalid in ["echo hi\r", "echo hi\x1b[201~", "echo hi\x03"] {
            assert!(terminal.insert_command(invalid).is_err());
        }
        if !terminal.grid().mode().contains(TermMode::BRACKETED_PASTE) {
            assert!(terminal.insert_command("echo hello\necho world").is_err());
        }
        terminal.insert_command("printf 'AIO%s\\n' WORKS").unwrap();
        wait(&mut terminal, |term| contents(term).contains("WORKS"));
        assert!(!contents(&terminal).contains("AIOWORKS"));
        terminal.send("\r").unwrap();
        wait(&mut terminal, |term| contents(term).contains("AIOWORKS"));
        terminal.send("printf '\\033[?1049h'\r").unwrap();
        wait(&mut terminal, |term| {
            term.grid().mode().contains(TermMode::ALT_SCREEN)
        });
        assert!(terminal.insert_command("echo hi").is_err());
    }

    #[test]
    fn invalid_targets_do_not_open_an_unrelated_shell() {
        assert!(
            Terminal::spawn(
                &Shell::Local("/no/such/shell".into()),
                None,
                &TerminalSettings::default()
            )
            .is_err()
        );
        assert!(
            Terminal::spawn(
                &Shell::Local("/bin/sh".into()),
                Some("/no/such/project"),
                &TerminalSettings::default()
            )
            .is_err()
        );
        let shell = Shell::Wsl("Ubuntu".into());
        let command = shell.command(Some("/tmp/a b"), PromptStyle::Shell).unwrap();
        assert_eq!(command.get_argv()[4], "/tmp/a b");
        assert_eq!(command.get_argv()[5], "--exec");
        assert_eq!(shell.quote_path("/tmp/a'b"), "'/tmp/a'\\''b'");
    }

    #[test]
    fn matches_interactive_password_prompts_and_ignores_code_lines() {
        assert!(match_password_prompt_line("[sudo] password for alice:").is_some());
        assert!(match_password_prompt_line("root@10.0.0.1's password:").is_some());
        assert!(match_password_prompt_line("Enter passphrase for key '/home/a/.ssh/id_ed25519':").is_some());
        assert!(match_password_prompt_line("Password:").is_some());
        assert!(match_password_prompt_line("请输入密码：").is_some());

        // Negative cases: normal code / JSON / shell output
        assert!(match_password_prompt_line("\"password\": \"secret\"").is_none());
        assert!(match_password_prompt_line("let password = get_password();").is_none());
        assert!(match_password_prompt_line("echo password done").is_none());
        assert!(match_password_prompt_line("// TODO: check password:").is_none());
    }

    #[test]
    fn pty_resize_coalescer_batches_rapid_drags_and_flushes_final_size() {
        let mk = |cols: u16, rows: u16| Size {
            cols,
            rows,
            cell_width: 8,
            cell_height: 20,
        };
        let t0 = Instant::now();
        let mut c = PtyResizeCoalescer::new(mk(100, 26));

        // Discrete first toggle applies immediately (0ms lag).
        assert_eq!(c.request(mk(72, 26), false, t0), Some(mk(72, 26)));

        // Rapid live drag updates within the debounce window are coalesced.
        assert_eq!(
            c.request(mk(68, 26), true, t0 + Duration::from_millis(16)),
            None
        );
        assert_eq!(
            c.request(mk(64, 26), true, t0 + Duration::from_millis(32)),
            None
        );
        // Before quiet window elapses, timer poll does not flush.
        assert_eq!(c.poll_flush(false, t0 + Duration::from_millis(60)), None);
        // Once quiet window elapses, only the latest size flushes once.
        assert_eq!(
            c.poll_flush(false, t0 + Duration::from_millis(120)),
            Some(mk(64, 26))
        );
        assert_eq!(c.poll_flush(false, t0 + Duration::from_millis(200)), None);

        // Ending a drag flushes immediately on mouse-up (`dragging: true -> false`).
        assert_eq!(
            c.request(mk(58, 26), true, t0 + Duration::from_millis(210)),
            None
        );
        assert_eq!(
            c.poll_same_size(false, t0 + Duration::from_millis(220)),
            Some(mk(58, 26))
        );

        // Non-drag rapid resize (e.g. OS window resize) followed by a sub-cell repaint
        // on the same cell size must still respect the 80ms debounce window.
        assert_eq!(
            c.request(mk(54, 26), false, t0 + Duration::from_millis(235)),
            None
        );
        assert_eq!(
            c.poll_same_size(false, t0 + Duration::from_millis(245)),
            None
        );
        assert_eq!(
            c.poll_same_size(false, t0 + Duration::from_millis(320)),
            Some(mk(54, 26))
        );
    }
}

/// Pure matcher for interactive terminal password / passphrase prompts.
/// Rejects code assignments, JSON snippets, and long log lines to avoid false positives.
pub fn match_password_prompt_line(raw: &str) -> Option<String> {
    let line = raw.trim();
    if line.is_empty() || line.len() > 140 {
        return None;
    }
    if !(line.ends_with(':') || line.ends_with('：') || line.ends_with('?')) {
        return None;
    }
    if line.contains(['=', '{', '}', '"', ';']) || line.contains("//") {
        return None;
    }
    let lower = line.to_ascii_lowercase();
    let is_prompt = lower.starts_with("[sudo]")
        || lower.starts_with("password")
        || lower.starts_with("passphrase")
        || lower.starts_with("enter password")
        || lower.starts_with("enter passphrase")
        || lower.starts_with("sudo password")
        || lower.ends_with("password:")
        || lower.ends_with("password for:")
        || lower.ends_with("passphrase:")
        || (lower.contains("password for ") && lower.ends_with(':'))
        || (lower.contains("passphrase for ") && lower.ends_with(':'))
        || line.contains("请输入密码")
        || line.contains("输入密码")
        || line.ends_with("密码:")
        || line.ends_with("密码：");
    is_prompt.then(|| line.to_owned())
}
