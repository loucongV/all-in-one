mod transfers;
mod view;

use super::*;
use crate::theme::RightPaneSize;
use aio_platform::ssh::sftp::{self, Directory, Document, Endpoint, Entry, Kind};
use gpui_component::input::TextareaState;
use std::time::Instant;
use transfers::Transfers;

#[derive(Default)]
pub(super) struct FilePanels {
    panels: HashMap<PaneId, Entity<FilePanel>>,
    visible: bool,
    pub(super) maximized: bool,
    height: Option<f32>,
    width: Option<f32>,
    pub(super) resize: Option<(SftpDock, Point<Pixels>, f32)>,
}

impl FilePanels {
    pub(super) fn remove(&mut self, id: PaneId) {
        self.panels.remove(&id);
        if self.panels.is_empty() {
            self.visible = false;
            self.maximized = false;
        }
    }

    pub(super) fn disconnect(&self, id: PaneId, cx: &mut Context<TerminalView>) {
        if let Some(panel) = self.panels.get(&id) {
            panel.update(cx, |files, cx| {
                files.endpoint = None;
                files.connected = None;
                files.terminal_dir = None;
                cx.notify();
            });
        }
    }

    pub(super) fn has_unfinished(&self, ids: &[PaneId], cx: &App) -> bool {
        ids.iter().filter_map(|id| self.panels.get(id)).any(|p| {
            let files = p.read(cx);
            files.dirty(cx) || files.transfers.running() || files.writing
        })
    }

    pub(super) fn resize_to(&mut self, position: Point<Pixels>, window: &Window) {
        match self.resize {
            Some((SftpDock::Bottom, start, height)) => {
                self.height = Some(
                    (height + f32::from(start.y - position.y))
                        .clamp(165., Self::max_height(window)),
                );
            }
            Some((SftpDock::Right, start, width)) => {
                let (min_w, max_w) =
                    RightPaneSize::Preview.bounds_for_stage(Self::stage_width(window));
                self.width = Some((width + f32::from(start.x - position.x)).clamp(min_w, max_w));
            }
            None => {}
        }
    }

    fn stage_width(window: &Window) -> f32 {
        let padding = gpui_component::window_paddings(window);
        f32::from(window.viewport_size().width - padding.left - padding.right) - RAIL_WIDTH
    }

    fn max_height(window: &Window) -> f32 {
        (f32::from(window.viewport_size().height) - 235.).max(165.)
    }
}

impl TerminalView {
    pub(super) fn files_button(&self, cx: &mut Context<Self>) -> AnyElement {
        let panel = self
            .workspace
            .active_id()
            .and_then(|id| self.files.panels.get(&id))
            .map(|panel| panel.read(cx));
        let label = match panel {
            Some(p) if p.transfers.running() => "传输中",
            Some(p) if p.transfers.failed() => "传输失败",
            Some(p) if p.dirty(cx) => "文件 •",
            _ => "文件",
        };
        Button::new("ssh-files")
            .xsmall()
            .ghost()
            .icon(IconName::FolderOpen)
            .label(label)
            .when(self.files.visible, |button| button.primary())
            .tooltip("显示或收起 SFTP 文件面板")
            .on_click(cx.listener(|this, _, window, cx| this.toggle_files(window, cx)))
            .into_any_element()
    }

    fn toggle_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.files.visible = !self.files.visible;
        self.files.maximized = false;
        self.files.resize = None;
        self.focus_grid(window, cx);
    }

    fn move_files(&mut self, cx: &mut Context<Self>) {
        self.files.resize = None;
        self.files.maximized = false;
        self.settings.sftp_dock = match self.settings.sftp_dock {
            SftpDock::Bottom => SftpDock::Right,
            SftpDock::Right => SftpDock::Bottom,
        };
        cx.emit(TerminalEvent::Preferences);
        cx.notify();
    }

    pub(super) fn file_panel(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.files.visible || self.dock_launch.is_some() {
            return None;
        }
        let id = self.workspace.active_id()?;
        let pane = self.workspace.pane()?;
        pane.launch.target.host()?;
        let parent = cx.entity().downgrade();
        let panel = self.files.panels.entry(id).or_insert_with(|| {
            cx.new(|cx| FilePanel::new(parent, self.runtime.clone(), window, cx))
        });
        let maximized = self.files.maximized;
        let dock = self.settings.sftp_dock;
        let side = dock == SftpDock::Right;
        let available = FilePanels::stage_width(window);
        let size = match dock {
            SftpDock::Right => self
                .files
                .width
                .unwrap_or(RightPaneSize::Preview.default_width())
                .min(RightPaneSize::Preview.max_for_stage(available)),
            SftpDock::Bottom => self
                .files
                .height
                .unwrap_or(268.)
                .min(FilePanels::max_height(window)),
        };
        let layout = FileLayout {
            dock,
            maximized,
            width: if side && !maximized {
                size - 4.
            } else {
                available
            },
        };
        let needs_sync = {
            let state = panel.read(cx);
            state.connected != pane.connected_since
                || state.terminal_dir != pane.launch.cwd
                || state.layout != layout
        };
        if needs_sync {
            panel.update(cx, |files, cx| {
                files.layout = layout;
                let reconnected = files.connected != pane.connected_since;
                files.connected = pane.connected_since;
                files.reload |= files.follow && files.terminal_dir != pane.launch.cwd;
                files.terminal_dir = pane.launch.cwd.clone();
                if reconnected {
                    files.endpoint = pane
                        .connected_since
                        .and_then(|_| pane.terminal.as_ref().ok()?.sftp().cloned());
                    files.reload = true;
                }
                files.sync(window, cx);
                cx.notify();
            });
        }
        if maximized {
            return Some(
                div()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .child(panel.clone())
                    .into_any_element(),
            );
        }
        let divider = div()
            .id("resize-files")
            .flex_shrink_0()
            .bg(c(BG_CHROME))
            .border_color(c(BORDER_STRONG))
            .when(side, |d| d.w(px(4.)).border_l_1().cursor_col_resize())
            .when(!side, |d| d.h(px(4.)).border_t_1().cursor_row_resize())
            .hover(|s| s.bg(c(ACCENT_BLUE)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                    this.files.resize = Some((dock, ev.position, size));
                    cx.stop_propagation();
                }),
            );
        Some(
            div()
                .flex()
                .min_w_0()
                .min_h_0()
                .flex_shrink_0()
                .when(side, |d| d.w(px(size)).h_full())
                .when(!side, |d| d.h(px(size)).w_full().flex_col())
                .child(divider)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .min_h_0()
                        .overflow_hidden()
                        .child(panel.clone()),
                )
                .into_any_element(),
        )
    }
}

struct Editor {
    original: Document,
    input: Entity<TextareaState>,
    confirm_discard: bool,
    _changes: Subscription,
}

#[derive(Clone)]
enum Form {
    Path,
    Folder,
    Upload,
    Rename(String),
    Download(String, String),
}

enum Request {
    List(String),
    Preview(String),
    Save(Document, String),
    NewFolder(String, String),
    Rename(String, String, String),
}

enum Response {
    Listing(Directory),
    Preview(Document),
    Saved(String),
    Changed,
}

impl Request {
    async fn execute(self, endpoint: Endpoint) -> anyhow::Result<Response> {
        let session = endpoint.connect().await?;
        match self {
            Self::List(path) => Ok(Response::Listing(session.list(&path).await?)),
            Self::Preview(path) => Ok(Response::Preview(session.read_text(&path).await?)),
            Self::Save(doc, text) => {
                session.save(&doc, &text).await?;
                Ok(Response::Saved(text))
            }
            Self::NewFolder(path, name) => {
                session.create_dir(&path, &name).await?;
                Ok(Response::Changed)
            }
            Self::Rename(path, from, to) => {
                session.rename(&path, &from, &to).await?;
                Ok(Response::Changed)
            }
        }
    }
}

#[derive(Clone, Copy, Default, PartialEq)]
struct FileLayout {
    dock: SftpDock,
    maximized: bool,
    width: f32,
}

struct FilePanel {
    parent: WeakEntity<TerminalView>,
    runtime: tokio::runtime::Handle,
    endpoint: Option<Endpoint>,
    connected: Option<Instant>,
    terminal_dir: Option<String>,
    follow: bool,
    reload: bool,
    layout: FileLayout,
    directory: Option<Directory>,
    selected: Option<String>,
    focus: FocusHandle,
    filter: Entity<InputState>,
    name: Entity<InputState>,
    form: Option<Form>,
    editor: Option<Editor>,
    busy: bool,
    writing: bool,
    error: Option<String>,
    transfers: Transfers,
    _inputs: Vec<Subscription>,
}

impl FilePanel {
    fn new(
        parent: WeakEntity<TerminalView>,
        runtime: tokio::runtime::Handle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder("筛选文件"));
        let name = cx.new(|cx| InputState::new(window, cx));
        let search = cx.subscribe(&filter, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                this.selected = None;
                cx.notify();
            }
        });
        let enter = cx.subscribe_in(&name, window, |this, _, event: &InputEvent, w, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                this.confirm_form(w, cx);
            }
        });
        Self {
            parent,
            runtime,
            endpoint: None,
            connected: None,
            terminal_dir: None,
            follow: false,
            reload: true,
            layout: FileLayout::default(),
            directory: None,
            selected: None,
            focus: cx.focus_handle(),
            filter,
            name,
            form: None,
            editor: None,
            busy: false,
            writing: false,
            error: None,
            transfers: Transfers::default(),
            _inputs: vec![search, enter],
        }
    }

    fn path(&self) -> &str {
        self.directory.as_ref().map_or(".", |d| d.path.as_str())
    }

    fn dirty(&self, cx: &App) -> bool {
        self.editor
            .as_ref()
            .is_some_and(|edit| edit.input.read(cx).value().as_ref() != edit.original.text)
    }

    fn sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.reload
            || self.endpoint.is_none()
            || self.busy
            || self.editor.is_some()
            || self.form.is_some()
        {
            return;
        }
        let path = self
            .terminal_dir
            .as_deref()
            .filter(|p| self.follow && p.starts_with('/'))
            .unwrap_or(self.path());
        let path = path.to_owned();
        self.reload = false;
        self.request(Request::List(path), window, cx);
    }

    fn browse(&mut self, path: String, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy || self.editor.is_some() {
            return;
        }
        self.follow = false;
        self.reload = false;
        self.request(Request::List(path), w, cx);
    }

    fn request(&mut self, request: Request, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some(endpoint) = self.endpoint.clone() else {
            self.error = Some("请先连接 SSH 终端".into());
            cx.notify();
            return;
        };
        self.busy = true;
        self.writing = matches!(
            request,
            Request::NewFolder(..) | Request::Rename(..) | Request::Save(..)
        );
        self.error = None;
        let connection = self.connected;
        let listing = matches!(request, Request::List(_));
        let job = self.runtime.spawn(request.execute(endpoint));
        cx.spawn_in(window, async move |panel, cx| {
            let response = job
                .await
                .map_err(|e| format!("文件操作中断 · {e}"))
                .and_then(|v| v.map_err(|e| format!("{e:#}")));
            let _ = panel.update_in(cx, |this, w, cx| {
                this.busy = false;
                this.writing = false;
                if this.connected == connection {
                    match response {
                        Ok(Response::Listing(directory)) => {
                            if this.path() != directory.path {
                                this.filter
                                    .update(cx, |input, cx| input.set_value("", w, cx));
                                this.selected = None;
                            }
                            this.directory = Some(directory);
                            this.form = None;
                        }
                        Ok(Response::Preview(original)) => {
                            let input = cx.new(|cx| {
                                TextareaState::new(w, cx)
                                    .submit_on_enter(false)
                                    .soft_wrap(true)
                                    .default_value(original.text.clone())
                            });
                            let changes = cx.subscribe(&input, |this, _, ev: &InputEvent, cx| {
                                if matches!(ev, InputEvent::Change) {
                                    if let Some(edit) = &mut this.editor {
                                        edit.confirm_discard = false;
                                    }
                                    cx.notify();
                                }
                            });
                            this.editor = Some(Editor {
                                original,
                                input,
                                confirm_discard: false,
                                _changes: changes,
                            });
                        }
                        Ok(Response::Saved(text)) => {
                            if let Some(editor) = &mut this.editor {
                                editor.original.text = text;
                                editor.confirm_discard = false;
                            }
                            this.reload = true;
                        }
                        Ok(Response::Changed) => {
                            this.form = None;
                            this.selected = None;
                            this.reload = true;
                        }
                        Err(message) => {
                            this.error = Some(message);
                            if listing {
                                this.follow = false;
                            }
                        }
                    }
                }
                this.sync(w, cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn save(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.dirty(cx)
            && let Some(edit) = &self.editor
        {
            self.request(
                Request::Save(
                    edit.original.clone(),
                    edit.input.read(cx).value().to_string(),
                ),
                w,
                cx,
            );
        }
    }

    fn back(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        if self.dirty(cx)
            && let Some(edit) = &mut self.editor
        {
            edit.confirm_discard = !edit.confirm_discard;
            cx.notify();
            return;
        }
        self.return_to_list(w, cx);
    }

    fn return_to_list(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.form = None;
        self.editor = None;
        self.error = None;
        self.focus.focus(w, cx);
        self.sync(w, cx);
        cx.notify();
    }

    fn show_form(&mut self, form: Form, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy || self.editor.is_some() {
            return;
        }
        let value = match &form {
            Form::Path => self.path().to_string(),
            Form::Folder | Form::Upload => String::new(),
            Form::Rename(name) | Form::Download(_, name) => name.clone(),
        };
        self.form = Some(form);
        self.error = None;
        self.name
            .update(cx, |input, cx| input.set_value(value, w, cx));
        cx.on_next_frame(w, |this, w, cx| {
            if this.form.is_some() {
                this.name.update(cx, |input, cx| input.focus(w, cx));
            }
        });
        cx.notify();
    }

    fn confirm_form(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let value = self.name.read(cx).value().to_string();
        let path = self.path().to_owned();
        match self.form.clone() {
            Some(Form::Path) => {
                self.browse(if value.is_empty() { ".".into() } else { value }, w, cx)
            }
            Some(Form::Folder) => self.request(Request::NewFolder(path, value), w, cx),
            Some(Form::Upload) => {
                let source = std::path::PathBuf::from(value);
                if !source.is_absolute() {
                    self.error = Some("请输入本地文件的绝对路径".into());
                    cx.notify();
                    return;
                }
                self.form = None;
                self.upload(vec![source], w, cx);
            }
            Some(Form::Download(remote, _)) => self.download(remote, value.into(), w, cx),
            Some(Form::Rename(from)) => self.request(Request::Rename(path, from, value), w, cx),
            None => {}
        }
    }
}
