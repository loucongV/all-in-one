mod dialogs;
mod editor;
mod filters;
mod groups;
mod library;

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use aio_platform::{
    ExecutionEnv,
    ssh::{self, Auth, Host, Import},
};
use aio_workbench::{
    WorkbenchService,
    terminal::{Axis, PaneId},
};
use gpui::prelude::FluentBuilder as _;
use gpui::*;
use gpui_component::{
    Sizable,
    button::{Button, ButtonVariants},
    input::{InputEvent, InputState},
    menu::{DropdownMenu, PopupMenuItem},
};
use uuid::Uuid;

use super::modals::{form_input, modal_shadow};
use super::workspace_sidebar::{InspectorLayout, SidebarLayout};
use crate::theme::*;
use editor::Editor;
use filters::Category;

pub struct Connect {
    pub host: Host,
    pub temporary: Option<Arc<ssh::OneTimeCredential>>,
    pub axis: Option<Axis>,
    pub latency: Option<Duration>,
}

impl EventEmitter<Connect> for HostsView {}

pub struct CredentialsChanged(pub Host);
impl EventEmitter<CredentialsChanged> for HostsView {}

#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum Reachability {
    #[default]
    All,
    Online,
    Offline,
}

struct Probe {
    host: Host,
    result: Option<Result<Duration, String>>,
}

enum Dialog {
    Edit(Box<Editor>),
    Delete(Uuid),
    Group(groups::GroupDialog),
    Import(Import, HashSet<Uuid>),
}

pub struct HostsView {
    service: Arc<WorkbenchService>,
    hosts: Vec<Host>,
    groups: BTreeSet<String>,
    group_expansion: groups::GroupExpansion,
    load_error: Option<String>,
    active: HashMap<PaneId, Host>,
    probes: HashMap<Uuid, Probe>,
    category: Category,
    status: Reachability,
    pub distros: Vec<String>,
    selected: Option<Uuid>,
    cards: bool,
    search: Entity<InputState>,
    _search_input: Subscription,
    dialog: Option<Dialog>,
    busy: bool,
    error: Option<String>,
}

impl HostsView {
    pub fn new(
        service: Arc<WorkbenchService>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (hosts, groups, load_error) = match service.load_host_library() {
            Ok((hosts, groups)) => (hosts, groups, None),
            Err(error) => (
                vec![],
                BTreeSet::new(),
                Some(format!("主机资料读取失败，已暂停写入 · {error}")),
            ),
        };
        let search =
            cx.new(|cx| InputState::new(window, cx).placeholder("搜索名称、地址、用户名或标签"));
        let sub = cx.subscribe(&search, |this, input, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change) {
                this.group_expansion
                    .search_changed(!input.read(cx).value().trim().is_empty());
                this.selected = None;
                cx.notify();
            }
        });
        Self {
            service,
            selected: hosts.first().map(|h| h.id),
            hosts,
            groups,
            group_expansion: groups::GroupExpansion::default(),
            load_error,
            active: HashMap::new(),
            probes: HashMap::new(),
            category: Category::All,
            status: Reachability::All,
            distros: vec![],
            cards: false,
            search,
            _search_input: sub,
            dialog: None,
            busy: false,
            error: None,
        }
    }

    pub fn connections(&mut self, active: &[(PaneId, Host)], cx: &mut Context<Self>) {
        let mut changed = false;
        let mut hosts = self.hosts.clone();
        for (pane, remote) in active {
            if !self.active.contains_key(pane)
                && let Some(host) = hosts
                    .iter_mut()
                    .find(|h| h.id == remote.id && h.same_login(remote))
            {
                host.last_connected = Some(chrono::Utc::now().timestamp());
                if self.delay(host).is_none() {
                    self.probes.remove(&host.id);
                }
                changed = true;
            }
        }
        self.active = active.iter().cloned().collect();
        if changed {
            self.persist(hosts);
        }
        cx.notify();
    }

    fn connected(&self, h: &Host) -> bool {
        self.active
            .values()
            .any(|a| a.id == h.id && h.same_login(a))
    }

    fn persist(&mut self, hosts: Vec<Host>) -> bool {
        let mut groups = self.groups.clone();
        groups.extend(
            hosts
                .iter()
                .filter(|h| !h.group.is_empty())
                .map(|h| h.group.clone()),
        );
        self.persist_library(hosts, groups)
    }

    fn persist_library(&mut self, hosts: Vec<Host>, groups: BTreeSet<String>) -> bool {
        if self.load_error.is_some() {
            return false;
        }
        match self.service.save_host_library(&hosts, &groups) {
            Ok(()) => {
                self.hosts = hosts;
                self.groups = groups;
                true
            }
            Err(err) => {
                self.error = Some(format!("保存主机失败 · {err}"));
                false
            }
        }
    }

    fn favorite(&mut self, id: Uuid, cx: &mut Context<Self>) {
        let mut hosts = self.hosts.clone();
        if let Some(h) = hosts.iter_mut().find(|h| h.id == id) {
            h.favorite = !h.favorite;
            self.persist(hosts);
        }
        cx.notify();
    }

    fn connect(&self, id: Uuid, axis: Option<Axis>, cx: &mut Context<Self>) {
        self.connect_with_credential(id, axis, None, cx);
    }

    fn connect_with_credential(
        &self,
        id: Uuid,
        axis: Option<Axis>,
        temporary: Option<Arc<ssh::OneTimeCredential>>,
        cx: &mut Context<Self>,
    ) {
        if let Some(host) = self.hosts.iter().find(|h| h.id == id) {
            let mut login = host.clone();
            if temporary.is_some() {
                login.credential = None;
            }
            cx.emit(Connect {
                host: login,
                temporary,
                axis,
                latency: self.delay(host),
            });
        }
    }

    fn result(&self, h: &Host) -> Option<&Probe> {
        self.probes.get(&h.id).filter(|p| p.host.same_login(h))
    }
    fn delay(&self, h: &Host) -> Option<Duration> {
        self.result(h)?.result.as_ref()?.as_ref().ok().copied()
    }

    fn probe(&mut self, host: Host, cx: &mut Context<Self>) {
        let id = host.id;
        if self.result(&host).is_some_and(|p| p.result.is_none()) {
            return;
        }
        self.error = None;
        self.probes.insert(
            id,
            Probe {
                host: host.clone(),
                result: None,
            },
        );
        let target = host.clone();
        let job = self
            .service
            .runtime()
            .spawn(async move { target.probe().await });
        cx.spawn(async move |this, cx| {
            let result = match job.await {
                Ok(out) => out.map_err(|err| format!("{err:#}")),
                Err(_) => Err("连接测试中断".into()),
            };
            let _ = this.update(cx, |this, cx| {
                if let Some(probe) = this.probes.get_mut(&id)
                    && probe.host.same_login(&host)
                {
                    probe.result = Some(result);
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn reset(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.category = Category::All;
        self.clear_search(window, cx);
    }

    fn clear_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.status = Reachability::All;
        self.search
            .update(cx, |st, cx| st.set_value("", window, cx));
        self.selected = None;
        cx.notify();
    }

    fn dismiss(&mut self, cx: &mut Context<Self>) {
        if !self.busy {
            self.dialog = None;
            self.error = None;
            self.probes
                .retain(|id, _| self.hosts.iter().any(|h| h.id == *id));
            cx.notify();
        }
    }

    fn discard_secret(&self, id: Uuid, cx: &mut Context<Self>) {
        let delete = self
            .service
            .runtime()
            .spawn_blocking(move || ssh::forget(id));
        cx.spawn(async move |this, cx| {
            if !matches!(delete.await, Ok(Ok(()))) {
                let _ = this.update(cx, |view, cx| {
                    view.error = Some(format!("未能清除旧的 SSH 凭据 · {id}"));
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn delete(&mut self, id: Uuid, cx: &mut Context<Self>) {
        let Some(index) = self.hosts.iter().position(|h| h.id == id) else {
            return;
        };
        let mut hosts = self.hosts.clone();
        let mut removed = hosts.remove(index);
        if self.persist(hosts) {
            if let Some(key) = removed.credential.take() {
                cx.emit(CredentialsChanged(removed));
                self.discard_secret(key, cx);
            }
            if self.selected == Some(id) {
                self.selected = None;
            }
            self.dismiss(cx);
        }
        cx.notify();
    }

    fn environments(&self) -> Vec<ExecutionEnv> {
        std::iter::once(ExecutionEnv::Local)
            .chain(
                self.distros
                    .iter()
                    .cloned()
                    .map(|distro| ExecutionEnv::Wsl { distro }),
            )
            .collect()
    }
}

impl HostsView {
    pub fn sidebar_available(&self) -> bool {
        self.dialog.is_none() && self.load_error.is_none()
    }

    pub fn close_details(&mut self, cx: &mut Context<Self>) {
        self.selected = None;
        cx.notify();
    }

    pub fn render_library(
        &self,
        sidebar: Option<SidebarLayout>,
        inspector: InspectorLayout,
        width: f32,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let height = f32::from(window.viewport_size().height);
        let mut root = div()
            .id("hosts")
            .size_full()
            .min_w_0()
            .min_h_0()
            .relative()
            .flex()
            .flex_col()
            .bg(c(BG_CANVAS))
            .text_xs()
            .text_color(c(TEXT_PRIMARY))
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| {
                if ev.keystroke.key == "escape" {
                    if this.dialog.is_some() {
                        this.dismiss(cx);
                    } else {
                        this.selected = None;
                    }
                    cx.notify();
                }
            }));
        if let Some(error) = self.load_error.clone() {
            return root.child(div().p_5().text_color(c(ACCENT_AMBER)).child(error));
        }
        let hosts = self.visible_hosts(cx);
        root = root
            .child(self.library(&hosts, width, sidebar, inspector, cx))
            .child(self.status_bar(&hosts))
            .when(self.dialog.is_none(), |d| {
                d.when_some(self.error.clone(), |d, msg| {
                    d.child(div().p_2().text_color(c(ACCENT_AMBER)).child(msg))
                })
            });
        if let Some(dialog) = &self.dialog {
            root = root.child(self.dialog_view(dialog, width, height, cx));
        }
        root
    }
}

fn tool(id: impl Into<ElementId>, symbol: IconName, label: &'static str) -> Button {
    Button::new(id)
        .small()
        .ghost()
        .icon(symbol)
        .accessibility_label(label)
        .tooltip(label)
}

fn muted(text: impl Into<SharedString>) -> Div {
    div().text_color(c(TEXT_SECONDARY)).child(text.into())
}

fn row() -> Div {
    div().flex().items_center().gap_2()
}
fn column() -> Div {
    div().flex().flex_col().min_w_0().min_h_0()
}
fn dot(color: u32) -> Div {
    div()
        .size(px(6.))
        .flex_shrink_0()
        .rounded_full()
        .bg(c(color))
}
fn chip(text: impl Into<SharedString>) -> Div {
    div()
        .rounded_md()
        .px_1p5()
        .py_0p5()
        .text_size(px(11.))
        .text_color(c(TEXT_SECONDARY))
        .bg(c(BG_ACTIVE))
        .truncate()
        .max_w(px(112.))
        .child(text.into())
}
fn title(text: impl Into<SharedString>) -> Div {
    div().font_weight(FontWeight::SEMIBOLD).child(text.into())
}
