use super::*;
use std::ops::Range;

impl TerminalView {
    pub(super) fn copy(&self, cx: &mut Context<Self>) {
        if let Some(text) = self
            .workspace
            .terminal()
            .and_then(|term| term.selected_text())
        {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    pub(super) fn paste_clipboard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(item) = cx.read_from_clipboard() {
            self.paste(item, window, cx);
        }
    }

    pub(super) fn insert_text(
        &mut self,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.focus_grid(window, cx);
        let Some(id) = self.workspace.active_id() else {
            return;
        };
        if text.contains(['\n', '\r']) && self.settings.confirm_paste {
            self.dialog = Some(Dialog::Paste(id, text));
        } else if let Some(term) = self.workspace.terminal() {
            self.notice = term.paste(&text).err().map(|e| e.to_string());
        }
        cx.notify();
    }

    pub(super) fn set_zoom(&mut self, step: i8, cx: &mut Context<Self>) {
        self.settings.font_size = if step == 0 {
            TerminalSettings::default().font_size
        } else {
            self.settings
                .font_size
                .saturating_add_signed(step)
                .clamp(10, 32)
        };
        cx.emit(TerminalEvent::Preferences);
        cx.notify();
    }

    pub(super) fn key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.pending_command = None;
        let key = ev.keystroke.key.as_str();
        let m = ev.keystroke.modifiers;
        if self.dialog.is_some() || self.searching {
            if key == "escape" {
                self.focus_grid(window, cx);
            } else if matches!(self.dialog, Some(Dialog::PickHost)) {
                let len = self.filtered_hosts(cx).len();
                if self.host_selection.handle_arrow_key(key, len) {
                    cx.notify();
                } else if key == "enter" {
                    self.confirm_host_picker(window, cx);
                } else {
                    return;
                }
            } else if self.dialog.is_some() && self.focus.is_focused(window) {
                if key == "enter" {
                    self.accept(window, cx);
                }
            } else {
                return;
            }
        } else if !self.focus.is_focused(window) {
            return;
        } else if self.dock_launch.is_none() && m.alt && !m.control && !m.shift && key == "7" {
            cx.emit(TerminalEvent::ToggleAiSplit);
        } else if self.dock_launch.is_none()
            && (m.control || m.platform)
            && !m.alt
            && !m.shift
            && key.eq_ignore_ascii_case("l")
        {
            self.trigger_quote_selection_to_ai(cx);
        } else if m.control
            && m.shift
            && matches!(
                key,
                "t" | "w" | "c" | "v" | "f" | "d" | "e" | "r" | "enter"
            )
        {
            match key {
                "t" => self.new_tab(None, window, cx),
                "w" => {
                    if let Some(id) = self.workspace.active_id() {
                        self.close_panes(vec![id], window, cx);
                    }
                }
                "c" => self.copy(cx),
                "v" => self.paste_clipboard(window, cx),
                "f" => self.open_search(window, cx),
                "d" => self.duplicate(Some(Axis::Horizontal), window, cx),
                "e" => self.duplicate(Some(Axis::Vertical), window, cx),
                "r" => {
                    if let Some(tab) = self.workspace.active {
                        self.rename_tab(tab, window, cx);
                    }
                }
                "enter" => self.zoom(cx),
                _ => unreachable!(),
            }
        } else if m.platform && matches!(key, "c" | "v" | "f" | "t" | "w" | "d") {
            match key {
                "c" => self.copy(cx),
                "v" => self.paste_clipboard(window, cx),
                "f" => self.open_search(window, cx),
                "t" => self.new_tab(None, window, cx),
                "w" => {
                    if let Some(id) = self.workspace.active_id() {
                        self.close_panes(vec![id], window, cx);
                    }
                }
                "d" => self.duplicate(
                    Some(if m.shift {
                        Axis::Vertical
                    } else {
                        Axis::Horizontal
                    }),
                    window,
                    cx,
                ),
                _ => unreachable!(),
            }
        } else if (m.control || m.platform) && matches!(key, "=" | "+" | "-" | "0") {
            self.set_zoom(
                match key {
                    "-" => -1,
                    "0" => 0,
                    _ => 1,
                },
                cx,
            );
        } else if m.control && key == "tab" {
            let tabs = &self.workspace.tabs;
            if let Some(index) = tabs
                .iter()
                .position(|tab| Some(tab.id) == self.workspace.active)
            {
                let next = if m.shift {
                    (index + tabs.len() - 1) % tabs.len()
                } else {
                    (index + 1) % tabs.len()
                };
                self.workspace.focus(tabs[next].active);
                self.focus_grid(window, cx);
            }
        } else if m.alt
            && matches!(key, "up" | "down" | "left" | "right")
            && self
                .workspace
                .tab()
                .is_some_and(|t| matches!(&t.layout, Layout::Split { .. }))
        {
            self.focus_neighbor(key);
        } else if m.shift && matches!(key, "pageup" | "pagedown") {
            if let Some(term) = self.workspace.terminal() {
                let rows = i32::from(term.size().rows);
                term.scroll(if key == "pageup" { rows } else { -rows });
            }
        } else if let Some(term) = self.workspace.terminal()
            && let Some(bytes) =
                aio_terminal::encode_key(key, m.control, m.alt, m.shift, term.app_cursor())
        {
            self.notice = term.send(bytes).err().map(|e| e.to_string());
        } else {
            // Printable keys and composition commits arrive through EntityInputHandler.
            return;
        }
        window.prevent_default();
        cx.stop_propagation();
        cx.notify();
    }

    fn focus_neighbor(&mut self, key: &str) {
        let Some(tab) = self.workspace.tab() else {
            return;
        };
        let Some(current) = self.bounds.get(&tab.active) else {
            return;
        };
        let center = current.bounds.center();
        let target = tab
            .layout
            .ids()
            .into_iter()
            .filter_map(|id| {
                let other = self.bounds.get(&id)?.bounds.center();
                let x = f32::from(other.x - center.x);
                let y = f32::from(other.y - center.y);
                let (distance, cross) = match key {
                    "left" => (-x, y),
                    "right" => (x, y),
                    "up" => (-y, x),
                    _ => (y, x),
                };
                (distance > 0.).then_some((id, distance + cross.abs() * 2.))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1));
        if let Some((id, _)) = target {
            self.workspace.focus(id);
        }
    }
}

impl EntityInputHandler for TerminalView {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        actual: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let text: Vec<_> = self.marked.encode_utf16().collect();
        let range = range.start.min(text.len())..range.end.min(text.len());
        *actual = Some(range.clone());
        Some(String::from_utf16_lossy(text.get(range)?))
    }
    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let end = self.marked.encode_utf16().count();
        Some(UTF16Selection {
            range: end..end,
            reversed: false,
        })
    }
    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        (!self.marked.is_empty()).then(|| 0..self.marked.encode_utf16().count())
    }
    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.marked.clear();
        cx.notify();
    }
    fn paste(&mut self, item: ClipboardItem, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = item.text() {
            self.insert_text(text, window, cx);
        }
    }
    fn replace_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.marked.clear();
        self.pending_command = None;
        if let Some(term) = self.workspace.terminal()
            && self.dialog.is_none()
            && !self.searching
        {
            self.notice = term.send(text.as_bytes()).err().map(|e| e.to_string());
        }
        cx.notify();
    }
    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.marked = text.to_owned();
        cx.notify();
    }
    fn bounds_for_range(
        &mut self,
        _: Range<usize>,
        _: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        self.cursor
    }
    fn character_index_for_point(
        &mut self,
        _: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::{GRID_CONTEXT, tab_bindings};
    use gpui::{KeyBinding, KeyContext, Keymap, Keystroke, actions};

    #[test]
    fn only_the_terminal_grid_receives_tab_instead_of_focus_navigation() {
        actions!(test, [MoveFocus]);
        let root = KeyContext::parse("Root").unwrap();
        let grid = KeyContext::parse(GRID_CONTEXT).unwrap();
        let form = KeyContext::parse("Terminal").unwrap();
        let mut keymap = Keymap::default();
        keymap.add_bindings(
            ["tab", "shift-tab"].map(|key| KeyBinding::new(key, MoveFocus, Some("Root"))),
        );
        keymap.add_bindings(tab_bindings());
        for (key, bytes) in [("tab", &b"\t"[..]), ("shift-tab", &b"\x1b[Z"[..])] {
            let stroke = Keystroke::parse(key).unwrap();
            let input = std::slice::from_ref(&stroke);
            let (actions, pending) =
                keymap.bindings_for_input(input, &[root.clone(), grid.clone()]);
            assert!(actions.is_empty() && !pending);
            assert_eq!(
                aio_terminal::encode_key(&stroke.key, false, false, stroke.modifiers.shift, false)
                    .as_deref(),
                Some(bytes)
            );
            let (actions, _) = keymap.bindings_for_input(input, &[root.clone(), form.clone()]);
            assert_eq!(actions.len(), 1);
        }
    }
}
