//! Tabs arrange panes. Only closing a pane releases its shell, regardless of the visible domain.
use aio_platform::ExecutionEnv;
use aio_terminal::{Shell, Terminal, TerminalSettings};
use std::collections::HashMap;

pub type PaneId = usize;
pub type TabId = usize;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Axis {
    Horizontal,
    Vertical,
}

#[derive(Clone, Debug)]
pub enum Layout {
    Pane(PaneId),
    Split {
        axis: Axis,
        ratio: f32,
        first: Box<Self>,
        second: Box<Self>,
    },
}

impl Layout {
    pub fn ids(&self) -> Vec<PaneId> {
        let mut ids = Vec::new();
        self.collect(&mut ids);
        ids
    }
    fn collect(&self, ids: &mut Vec<PaneId>) {
        match self {
            Self::Pane(id) => ids.push(*id),
            Self::Split { first, second, .. } => {
                first.collect(ids);
                second.collect(ids);
            }
        }
    }

    fn split(&mut self, target: PaneId, new: PaneId, axis: Axis) {
        match self {
            Self::Pane(id) if *id == target => {
                *self = Self::Split {
                    axis,
                    ratio: 0.5,
                    first: Box::new(Self::Pane(target)),
                    second: Box::new(Self::Pane(new)),
                }
            }
            Self::Split { first, second, .. } => {
                first.split(target, new, axis);
                second.split(target, new, axis);
            }
            _ => {}
        }
    }
    // The parent adopts the surviving sibling when a pane closes.
    fn remove(&mut self, target: PaneId) -> bool {
        match self {
            Self::Pane(id) => *id == target,
            Self::Split { first, second, .. } => {
                if first.remove(target) {
                    *self = *std::mem::replace(second, Box::new(Self::Pane(target)));
                } else if second.remove(target) {
                    *self = *std::mem::replace(first, Box::new(Self::Pane(target)));
                }
                false
            }
        }
    }
    pub fn resize(&mut self, path: &[bool], value: f32) {
        let Self::Split {
            first,
            second,
            ratio,
            ..
        } = self
        else {
            return;
        };
        if let Some((right, rest)) = path.split_first() {
            if *right {
                second.resize(rest, value)
            } else {
                first.resize(rest, value)
            }
        } else {
            *ratio = value.clamp(0.12, 0.88);
        }
    }
}

#[derive(Debug, Clone)]
pub struct Launch {
    pub shell: Shell,
    pub cwd: Option<String>,
    pub agent_session: Option<String>,
}

pub struct Pane {
    pub launch: Launch,
    pub terminal: Result<Terminal, String>,
    pub unread: bool,
}

impl Pane {
    fn new(launch: Launch, settings: &TerminalSettings) -> Self {
        let terminal = Terminal::spawn(&launch.shell, launch.cwd.as_deref(), settings)
            .map_err(|err| format!("{err:#}"));
        Self {
            launch,
            terminal,
            unread: false,
        }
    }
    pub fn running(&self) -> bool {
        self.terminal.as_ref().is_ok_and(|t| t.exit.is_none())
    }
    pub fn poll(&mut self) -> bool {
        let Ok(terminal) = &mut self.terminal else {
            return false;
        };
        if !terminal.poll() {
            return false;
        }
        if self.launch.shell.env() == ExecutionEnv::Local
            && let Some(dir) = terminal.working_directory()
        {
            self.launch.cwd = Some(dir);
        }
        true
    }
}

pub struct Tab {
    pub id: TabId,
    pub name: Option<String>,
    pub active: PaneId,
    pub layout: Layout,
    pub zoom: bool,
}

#[derive(Default)]
pub struct TerminalWorkspace {
    pub tabs: Vec<Tab>,
    pub active: Option<TabId>,
    pub panes: HashMap<PaneId, Pane>,
    next_id: usize,
}

impl TerminalWorkspace {
    pub fn tab(&self) -> Option<&Tab> {
        self.tabs.iter().find(|tab| Some(tab.id) == self.active)
    }
    pub fn tab_mut(&mut self) -> Option<&mut Tab> {
        self.tabs.iter_mut().find(|tab| Some(tab.id) == self.active)
    }
    pub fn active_id(&self) -> Option<PaneId> {
        self.tab().map(|t| t.active)
    }
    pub fn pane(&self) -> Option<&Pane> {
        self.panes.get(&self.active_id()?)
    }
    pub fn terminal(&self) -> Option<&Terminal> {
        self.pane()?.terminal.as_ref().ok()
    }

    pub fn open(&mut self, launch: Launch, split: Option<Axis>, settings: &TerminalSettings) {
        let pane = Pane::new(launch, settings);
        self.next_id += 1;
        let id = self.next_id;
        self.panes.insert(id, pane);
        if let Some(axis) = split
            && let Some(tab) = self.tab_mut()
        {
            tab.layout.split(tab.active, id, axis);
            tab.active = id;
            tab.zoom = false;
        } else {
            self.tabs.push(Tab {
                id,
                name: None,
                layout: Layout::Pane(id),
                active: id,
                zoom: false,
            });
            self.active = Some(id);
        }
    }

    pub fn restart(&mut self, id: PaneId, settings: &TerminalSettings) {
        if let Some(pane) = self.panes.get_mut(&id)
            && !pane.running()
        {
            *pane = Pane::new(pane.launch.clone(), settings);
        }
    }

    pub fn focus(&mut self, id: PaneId) {
        if let Some(tab) = self
            .tabs
            .iter_mut()
            .find(|tab| tab.layout.ids().contains(&id))
        {
            tab.active = id;
            self.active = Some(tab.id);
            self.panes.get_mut(&id).unwrap().unread = false;
        }
    }

    pub fn focus_agent(&mut self, sid: &str) -> bool {
        if self
            .pane()
            .is_some_and(|p| p.launch.agent_session.as_deref() == Some(sid))
        {
            return true;
        }
        let id = self
            .tabs
            .iter()
            .rev()
            .flat_map(|tab| tab.layout.ids())
            .find(|id| self.panes[id].launch.agent_session.as_deref() == Some(sid));
        if let Some(id) = id {
            self.focus(id);
            true
        } else {
            false
        }
    }

    pub fn close(&mut self, id: PaneId) {
        let Some(index) = self.tabs.iter().position(|t| t.layout.ids().contains(&id)) else {
            return;
        };
        self.panes.remove(&id);
        let tab = &mut self.tabs[index];
        if tab.layout.remove(id) {
            let removed = self.tabs.remove(index);
            if self.active == Some(removed.id) {
                self.active = self
                    .tabs
                    .get(index)
                    .or_else(|| self.tabs.last())
                    .map(|tab| tab.id);
            }
        } else {
            if tab.active == id {
                tab.active = tab.layout.ids()[0];
            }
            tab.zoom = false;
        }
    }

    pub fn reorder(&mut self, from: TabId, to: TabId) {
        let index = |id| self.tabs.iter().position(|tab| tab.id == id);
        if let (Some(from), Some(to)) = (index(from), index(to)) {
            let tab = self.tabs.remove(from);
            self.tabs.insert(to, tab);
        }
    }

    pub fn apply_settings(&self, prefs: &TerminalSettings) {
        for pane in self.panes.values() {
            if let Ok(terminal) = &pane.terminal {
                terminal.set_history(prefs.history);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aio_terminal::PromptStyle;

    #[test]
    fn saved_terminal_preferences_preserve_fonts_and_retire_the_old_brand_prompt() {
        for raw in [r#"{"font_size":17}"#, r#"{"prompt":"aio","font_size":17}"#] {
            let settings: TerminalSettings = serde_json::from_str(raw).unwrap();
            assert_eq!(settings.prompt, PromptStyle::Shell);
            assert_eq!(settings.font_size, 17);
        }
        let minimal: TerminalSettings = serde_json::from_str(r#"{"prompt":"minimal"}"#).unwrap();
        assert_eq!(minimal.prompt, PromptStyle::Minimal);
        assert!(serde_json::from_str::<TerminalSettings>(r#"{"prompt":"other"}"#).is_err());
    }

    #[test]
    fn nested_panes_resize_and_collapse_without_recreating_siblings() {
        let mut layout = Layout::Pane(1);
        layout.split(1, 2, Axis::Horizontal);
        layout.split(2, 3, Axis::Vertical);
        assert_eq!(layout.ids(), [1, 2, 3]);
        layout.resize(&[true], 0.7);
        assert!(!layout.remove(1));
        assert!(matches!(
            layout,
            Layout::Split {
                axis: Axis::Vertical,
                ratio: 0.7,
                ..
            }
        ));
        assert!(!layout.remove(3));
        assert_eq!(layout.ids(), [2]);
        assert!(layout.remove(2));
    }
    #[test]
    fn tabs_reorder_and_focus_by_session_without_losing_the_active_pane() {
        let mut workspace = TerminalWorkspace::default();
        let settings = TerminalSettings::default();
        let launch = Launch {
            shell: Shell::Local("/missing-shell".into()),
            cwd: None,
            agent_session: Some("a".into()),
        };
        workspace.open(launch.clone(), None, &settings);
        workspace.open(launch.clone(), Some(Axis::Horizontal), &settings);
        workspace.open(
            Launch {
                agent_session: None,
                ..launch
            },
            None,
            &settings,
        );
        workspace.reorder(3, 1);
        assert_eq!(workspace.active_id(), Some(3));
        assert!(workspace.focus_agent("a"));
        assert_eq!(workspace.active_id(), Some(1));
        workspace.close(1);
        assert_eq!(workspace.active_id(), Some(2));
        workspace.close(2);
        assert_eq!(workspace.active_id(), Some(3));
        workspace.close(3);
        assert!(workspace.tabs.is_empty() && workspace.panes.is_empty());
    }
}
