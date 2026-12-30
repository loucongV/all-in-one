use std::ops::Range;

use aio_workbench::{QueuedPrompt, TimelineItem};
use gpui::{ClipboardItem, Context, Focusable, Keystroke, Window};

use super::{ActiveModal, AioApp, DomainTab, command_text, is_ui_meta_command};
use crate::views::agent_stage::TimelineSlot;
use crate::views::code::CodeKeyOutcome;
use crate::views::sql::SqlKeyOutcome;

impl AioApp {
    /// Handles `/` slash menu, `@` file menu, and `Ctrl+V` clipboard image paste before Textarea keybindings.
    pub fn handle_composer_keystroke(
        &mut self,
        keystroke: &Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        self.flush_pending_main_composer_text(window, cx);
        // Global Ctrl+Shift+K opens/toggles the Quick Vault Picker from ANY domain (including focused terminals).
        if keystroke.key == "escape" && self.sidebar_context_menu.is_some() {
            self.sidebar_context_menu = None;
            cx.notify();
            return true;
        }
        if keystroke.key == "escape"
            && self.active_modal.is_none()
            && self.timeline_select_session_id.is_some()
        {
            self.exit_timeline_selection(cx);
            return true;
        }
        if (keystroke.modifiers.control || keystroke.modifiers.platform)
            && keystroke.modifiers.shift
            && !keystroke.modifiers.alt
            && keystroke.key.eq_ignore_ascii_case("k")
        {
            if matches!(self.active_modal, Some(ActiveModal::VaultPicker)) {
                self.close_modal(cx);
            } else {
                self.open_vault_picker(window, cx);
            }
            return true;
        }
        // Global Ctrl+Shift+B toggles the right-side Orchestrator Bot drawer from any domain.
        if (keystroke.modifiers.control || keystroke.modifiers.platform)
            && keystroke.modifiers.shift
            && !keystroke.modifiers.alt
            && keystroke.key.eq_ignore_ascii_case("b")
            && self.active_modal.is_none()
            && !self.onboarding.visible
        {
            self.toggle_bot_dock(window, cx);
            return true;
        }
        // Global Ctrl+Shift+T toggles the right-side To-Do / backlog pool drawer from any domain.
        if (keystroke.modifiers.control || keystroke.modifiers.platform)
            && keystroke.modifiers.shift
            && !keystroke.modifiers.alt
            && keystroke.key.eq_ignore_ascii_case("t")
            && self.active_modal.is_none()
            && !self.onboarding.visible
        {
            self.toggle_todo_drawer(window, cx);
            return true;
        }
        if self.active_modal.is_none()
            && self.machine_popover.is_open()
            && keystroke.key == "escape"
        {
            self.close_machine_load_popover(cx);
            return true;
        }
        if matches!(self.active_modal, Some(ActiveModal::CommandPalette)) {
            if keystroke.key == "escape" {
                self.close_modal(cx);
                return true;
            }
            if keystroke.key == "up"
                || (keystroke.modifiers.control && keystroke.key.eq_ignore_ascii_case("p"))
            {
                self.move_palette_selection(-1, cx);
                return true;
            }
            if keystroke.key == "down"
                || (keystroke.modifiers.control && keystroke.key.eq_ignore_ascii_case("n"))
            {
                self.move_palette_selection(1, cx);
                return true;
            }
            if keystroke.key == "tab" {
                let delta = if keystroke.modifiers.shift { -1 } else { 1 };
                self.cycle_palette_scope(delta, window, cx);
                return true;
            }
            if keystroke.key == "enter" {
                self.confirm_palette_selection(window, cx);
                return true;
            }
            return false;
        }
        if matches!(
            self.active_modal,
            Some(ActiveModal::VaultPicker | ActiveModal::ConfirmProdVaultForAgent { .. })
        ) {
            if keystroke.key == "escape" {
                if matches!(self.active_modal, Some(ActiveModal::VaultPicker))
                    && self.vault.read(cx).is_editing_secret()
                {
                    self.vault.update(cx, |v, cx| v.cancel_secret_editing(cx));
                } else {
                    self.close_modal(cx);
                }
                return true;
            }
            if matches!(self.active_modal, Some(ActiveModal::VaultPicker))
                && !self.vault.read(cx).is_editing_secret()
            {
                if keystroke.key == "up" {
                    self.vault.update(cx, |v, cx| v.move_secret_selection(-1, cx));
                    return true;
                }
                if keystroke.key == "down" {
                    self.vault.update(cx, |v, cx| v.move_secret_selection(1, cx));
                    return true;
                }
                if keystroke.key == "enter" {
                    let ctx = self.vault_picker_ctx;
                    self.vault.update(cx, |v, cx| v.confirm_secret_primary(ctx, cx));
                    return true;
                }
            }
            return false;
        }
        // Global Ctrl+/ toggles the Keyboard Shortcuts preview modal from any domain,
        // except when a Code editor has focus (where Ctrl+/ toggles line comments like IDEA).
        let code_editor_wants_comment = self.domain == DomainTab::Code
            && self.active_modal.is_none()
            && self.code.read(cx).has_editor_focus(window, cx);
        if (keystroke.modifiers.control || keystroke.modifiers.platform)
            && !keystroke.modifiers.alt
            && !keystroke.modifiers.shift
            && keystroke.key == "/"
            && !code_editor_wants_comment
        {
            self.open_shortcuts_modal(window, cx);
            return true;
        }
        if matches!(self.active_modal, Some(ActiveModal::AddProject))
            && keystroke.key == "escape"
            && self.project_browser.update(cx, |b, cx| b.handle_escape(cx))
        {
            return true;
        }
        if matches!(
            self.active_modal,
            Some(
                ActiveModal::Shortcuts
                    | ActiveModal::ImagePreview { .. }
                    | ActiveModal::PptPreview { .. }
                    | ActiveModal::MermaidPreview { .. }
            )
        ) && keystroke.key == "escape"
        {
            self.close_modal(cx);
            return true;
        }
        if matches!(self.active_modal, Some(ActiveModal::MermaidPreview { .. })) {
            if let Some(viewer) = self.mermaid_preview_viewer.clone() {
                match keystroke.key.as_str() {
                    "+" | "=" => {
                        viewer.update(cx, |v, cx| v.step_zoom(1, cx));
                        return true;
                    }
                    "-" => {
                        viewer.update(cx, |v, cx| v.step_zoom(-1, cx));
                        return true;
                    }
                    "0" => {
                        viewer.update(cx, |v, cx| v.reset_zoom(cx));
                        return true;
                    }
                    _ => {}
                }
            }
            return false;
        }
        if matches!(self.active_modal, Some(ActiveModal::PptPreview { .. })) {
            if let Some(viewer) = self.ppt_preview_viewer.clone()
                && viewer.update(cx, |v, cx| v.handle_keystroke(keystroke, cx))
            {
                return true;
            }
            return false;
        }
        if matches!(self.active_modal, Some(ActiveModal::ImagePreview { .. })) {
            match keystroke.key.as_str() {
                "+" | "=" => {
                    self.adjust_image_preview_zoom(25, false, cx);
                    return true;
                }
                "-" => {
                    self.adjust_image_preview_zoom(-25, false, cx);
                    return true;
                }
                "0" => {
                    self.adjust_image_preview_zoom(0, true, cx);
                    return true;
                }
                _ => {}
            }
        }
        if self.active_modal.is_none()
            && self.bot_dock_open
            && self.bot_slot.input.read(cx).focus_handle(cx).is_focused(window)
        {
            if keystroke.key == "c"
                && (keystroke.modifiers.control || keystroke.modifiers.platform)
                && !keystroke.modifiers.shift
                && self.bot_slot.input.read(cx).selected_range().is_empty()
                && self.try_copy_window_selection(window, cx)
            {
                return true;
            }
            if self.handle_slot_composer_keystroke(TimelineSlot::Bot, keystroke, window, cx) {
                return true;
            }
            if keystroke.key == "escape" {
                self.close_bot_dock(cx);
                return true;
            }
            return false;
        }
        if matches!(
            self.active_modal,
            Some(ActiveModal::TodoDetail { .. } | ActiveModal::ContextRefPreview(_))
        ) {
            if keystroke.key == "escape" {
                self.close_modal(cx);
                return true;
            }
            if keystroke.key == "c"
                && (keystroke.modifiers.control || keystroke.modifiers.platform)
                && !keystroke.modifiers.shift
                && self.try_copy_window_selection(window, cx)
            {
                return true;
            }
            return false;
        }
        if matches!(self.active_modal, Some(ActiveModal::TodoEditor { .. })) {
            if keystroke.key == "escape" {
                self.close_modal(cx);
                return true;
            }
            if keystroke.key == "enter"
                && (keystroke.modifiers.control || keystroke.modifiers.platform)
                && !keystroke.modifiers.alt
            {
                self.confirm_todo_editor(window, cx);
                return true;
            }
            if keystroke.key == "c"
                && (keystroke.modifiers.control || keystroke.modifiers.platform)
                && !keystroke.modifiers.shift
                && self.todo_drawer.editor_mode == crate::views::markdown_editor::MarkdownEditorMode::Preview
                && self.try_copy_window_selection(window, cx)
            {
                return true;
            }
            return false;
        }
        if matches!(self.active_modal, Some(ActiveModal::ExtensionEditor)) {
            if keystroke.key == "escape"
                && !keystroke.modifiers.control
                && !keystroke.modifiers.platform
                && !keystroke.modifiers.alt
            {
                self.close_modal(cx);
                return true;
            }
            if keystroke.key == "c"
                && (keystroke.modifiers.control || keystroke.modifiers.platform)
                && !keystroke.modifiers.shift
                && self.extensions.is_skill_preview_active()
                && self.try_copy_window_selection(window, cx)
            {
                return true;
            }
            return false;
        }
        if (self.domain == DomainTab::Terminal || (self.domain == DomainTab::Agent && self.dock_open))
            && self.terminal.read(cx).has_focus(window, cx)
        {
            return false;
        }
        if self.domain == DomainTab::Terminal && self.active_modal.is_none() {
            let ctrl = keystroke.modifiers.control || keystroke.modifiers.platform;
            if keystroke.modifiers.alt && !ctrl && !keystroke.modifiers.shift && keystroke.key == "7" {
                self.toggle_terminal_ai_split(window, cx);
                return true;
            }
        }
        if self.domain == DomainTab::Code && self.active_modal.is_none() {
            let ctrl = keystroke.modifiers.control || keystroke.modifiers.platform;
            let alt = keystroke.modifiers.alt;
            let shift = keystroke.modifiers.shift;
            if alt && !ctrl && !shift && keystroke.key == "7" {
                self.toggle_code_agent_split(window, cx);
                return true;
            }
            let agent_composer_focused = self.code_agent_split_open
                && self.main_slot.input.read(cx).focus_handle(cx).is_focused(window);
            if !agent_composer_focused {
                // Allow copying dragged text inside the right-side Agent timeline when the Code editor
                // does not hold focus.
                if self.code_agent_split_open
                    && ctrl
                    && !alt
                    && !shift
                    && keystroke.key == "c"
                    && !self.code.read(cx).has_editor_focus(window, cx)
                    && !self.code.read(cx).has_diff_selection()
                    && self.try_copy_window_selection(window, cx)
                {
                    return true;
                }
                let outcome = self
                    .code
                    .update(cx, |view, cx| view.handle_keystroke(keystroke, window, cx));
                return match outcome {
                    CodeKeyOutcome::ToggleSidebar => {
                        if self.resizing.is_none() && self.can_toggle_sidebar(cx) {
                            self.toggle_sidebar(cx);
                        }
                        true
                    }
                    CodeKeyOutcome::Handled => true,
                    CodeKeyOutcome::Ignored => {
                        // Never hijack Ctrl+B in Code domain (reserved for IDEA Go to Definition).
                        false
                    }
                };
            }
        }
        if self.domain == DomainTab::Vault
            && self.active_modal.is_none()
            && keystroke.key == "escape"
            && self.vault.update(cx, |v, cx| v.handle_escape(cx))
        {
            return true;
        }
        if self.domain == DomainTab::Sql && self.active_modal.is_none() {
            let ctrl = keystroke.modifiers.control || keystroke.modifiers.platform;
            let alt = keystroke.modifiers.alt;
            let shift = keystroke.modifiers.shift;
            if alt && !ctrl && !shift && keystroke.key == "1" {
                if self.resizing.is_none() && self.can_toggle_sidebar(cx) {
                    self.toggle_sidebar(cx);
                }
                return true;
            }
            let outcome = self.sql.update(cx, |view, cx| {
                view.handle_key_down(&keystroke.key, ctrl, alt, shift, window, cx)
            });
            if outcome == SqlKeyOutcome::Handled {
                return true;
            }
        }
        if keystroke.key == "b"
            && (keystroke.modifiers.control || keystroke.modifiers.platform)
            && !keystroke.modifiers.shift
            && !keystroke.modifiers.alt
            && self.resizing.is_none()
            && self.can_toggle_sidebar(cx)
        {
            self.toggle_sidebar(cx);
            return true;
        }
        // Global UI zoom (Ctrl+= / Ctrl+- / Ctrl+0) outside focused terminal emulator,
        // which keeps its own terminal font zoom shortcut.
        if (keystroke.modifiers.control || keystroke.modifiers.platform)
            && !keystroke.modifiers.alt
            && self.active_modal.is_none()
            && self.domain != DomainTab::Terminal
            && !self.terminal.read(cx).is_terminal_focused(window)
        {
            match keystroke.key.as_str() {
                "=" | "+" => {
                    self.step_ui_font_size(1, cx);
                    return true;
                }
                "-" if !keystroke.modifiers.shift => {
                    self.step_ui_font_size(-1, cx);
                    return true;
                }
                "0" if !keystroke.modifiers.shift => {
                    self.set_ui_font_size(None, cx);
                    return true;
                }
                _ => {}
            }
        }
        let composer_focused = self.main_slot.input.read(cx).focus_handle(cx).is_focused(window);
        let agent_composer_domain = self.domain.accepts_agent_composer(
            self.code_agent_split_open,
            self.terminal_ai_open,
            self.wiki_ai_open,
            composer_focused,
        );
        // 输入框聚焦但没有框选文本时，Ctrl+C 仍会被 Textarea 自己的 Copy 动作吞掉，
        // 导致在对话区划选的文本无法复制；仅在非弹窗且输入框自身无选区时优先复制窗口文本选区。
        let composer_has_selection = agent_composer_domain
            && composer_focused
            && !self.main_slot.input.read(cx).selected_range().is_empty();
        if self.active_modal.is_none()
            && !composer_has_selection
            && keystroke.key == "c"
            && (keystroke.modifiers.control || keystroke.modifiers.platform)
            && !keystroke.modifiers.shift
            && self.try_copy_window_selection(window, cx)
        {
            return true;
        }
        if self.active_modal.is_some() || !agent_composer_domain {
            return false;
        }
        self.handle_slot_composer_keystroke(TimelineSlot::Main, keystroke, window, cx)
    }

    fn try_copy_window_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !gpui_base::TextSelection::has_selection(window, cx) {
            return false;
        }
        let text = gpui_base::TextSelection::selected_text(window, cx)
            .trim()
            .to_string();
        if text.is_empty() {
            return false;
        }
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.show_toast("已复制选中内容".to_string(), cx);
        true
    }

    fn handle_slot_composer_keystroke(
        &mut self,
        slot: TimelineSlot,
        keystroke: &Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if keystroke.modifiers.alt
            && !keystroke.modifiers.control
            && !keystroke.modifiers.platform
            && !keystroke.modifiers.shift
            && keystroke.key.eq_ignore_ascii_case("m")
        {
            self.submit_steer_prompt_for(slot, window, cx);
            return true;
        }
        if keystroke.key == "v"
            && (keystroke.modifiers.control || keystroke.modifiers.platform)
            && self.paste_clipboard_image_for(slot, cx)
        {
            return true;
        }

        let slash_items = self.current_slash_suggestions_for(slot, cx);
        if !slash_items.is_empty() {
            let len = slash_items.len();
            return match keystroke.key.as_str() {
                "up" => {
                    self.slash_selection_for_mut(slot).move_up(len);
                    cx.notify();
                    true
                }
                "down" => {
                    self.slash_selection_for_mut(slot).move_down(len);
                    cx.notify();
                    true
                }
                "tab" => {
                    let idx = self.slash_selection_for(slot).clamped(len);
                    self.complete_slash_command_for(
                        slot,
                        command_text(&slash_items[idx].name),
                        window,
                        cx,
                    );
                    true
                }
                "enter" if !keystroke.modifiers.shift => {
                    let idx = self.slash_selection_for(slot).clamped(len);
                    let selected = &slash_items[idx];
                    let draft = self.composer_input_for(slot).read(cx).value().to_string();
                    let prefix = draft.trim_start().strip_prefix('/').unwrap_or("");
                    if is_ui_meta_command(&selected.name)
                        || (slot == TimelineSlot::Main
                            && self
                                .current_agent_actions()
                                .iter()
                                .any(|c| c.name() == selected.name))
                        || !selected.name.eq_ignore_ascii_case(prefix)
                    {
                        let name = selected.name.clone();
                        self.apply_slash_command_for(slot, &name, window, cx);
                        true
                    } else {
                        false
                    }
                }
                "escape" => {
                    self.slash_selection_for_mut(slot).reset();
                    self.composer_input_for(slot).clone().update(cx, |st, cx| {
                        st.set_value("", window, cx);
                    });
                    cx.notify();
                    true
                }
                _ => false,
            };
        }

        if self.active_at_query_for(slot, cx).is_some() {
            self.ensure_at_file_cache_for(slot, cx);
        }
        let at_items = self.current_at_mentions_for(slot, cx);
        if !at_items.is_empty() {
            let len = at_items.len();
            return match keystroke.key.as_str() {
                "up" => {
                    self.slash_selection_for_mut(slot).move_up(len);
                    cx.notify();
                    true
                }
                "down" => {
                    self.slash_selection_for_mut(slot).move_down(len);
                    cx.notify();
                    true
                }
                "tab" | "enter" if !keystroke.modifiers.shift => {
                    let idx = self.slash_selection_for(slot).clamped(len);
                    let item = at_items[idx].clone();
                    self.apply_at_mention_for(slot, &item, window, cx);
                    true
                }
                "escape" => {
                    if let Some((at_pos, _)) = self.active_at_query_for(slot, cx) {
                        let draft = self.composer_input_for(slot).read(cx).value().to_string();
                        let trimmed = draft[..at_pos].to_string();
                        self.slash_selection_for_mut(slot).reset();
                        self.composer_input_for(slot).clone().update(cx, |st, cx| {
                            st.set_value(trimmed, window, cx);
                        });
                        cx.notify();
                        true
                    } else {
                        false
                    }
                }
                _ => false,
            };
        }

        let no_mods = !keystroke.modifiers.control
            && !keystroke.modifiers.alt
            && !keystroke.modifiers.shift
            && !keystroke.modifiers.platform;
        if no_mods
            && self
                .composer_input_for(slot)
                .read(cx)
                .focus_handle(cx)
                .is_focused(window)
            && matches!(keystroke.key.as_str(), "up" | "down")
        {
            return self.try_step_composer_history_for(slot, keystroke.key == "up", window, cx);
        }

        false
    }

    fn try_step_composer_history_for(
        &mut self,
        slot: TimelineSlot,
        step_up: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(sid) = self.session_id_for(slot) else {
            return false;
        };
        if self.composer_history_for(slot).session_id.as_deref() != Some(sid.as_str()) {
            self.composer_history_for_mut(slot).reset();
        }
        let (current_text, sel) = {
            let composer = self.composer_input_for(slot).read(cx);
            (composer.value().to_string(), composer.selected_range())
        };
        if !cursor_allows_history_step(
            &current_text,
            sel,
            self.composer_history_for(slot).is_browsing(),
            step_up,
        ) {
            return false;
        }
        let Some(snap) = self.service.session_snapshot(&sid) else {
            return false;
        };
        let history = collect_session_prompt_history(&snap.timeline, &snap.queued_prompts);
        if history.is_empty() {
            return false;
        }

        let (next_index, next_text) = {
            let hist = self.composer_history_for_mut(slot);
            let Some(res) = step_prompt_history(
                &history,
                hist.index,
                &mut hist.draft,
                &current_text,
                step_up,
            ) else {
                // 已在最早一条历史记录时继续按 ↑，吞掉按键避免光标跳回行首。
                return step_up && hist.index == Some(0);
            };
            res
        };

        {
            let hist = self.composer_history_for_mut(slot);
            hist.session_id = next_index.map(|_| sid);
            hist.index = next_index;
            hist.applying = true;
        }
        self.slash_selection_for_mut(slot).reset();
        self.composer_input_for(slot).clone().update(cx, |st, cx| {
            st.set_value(next_text, window, cx);
            let end = st.value().len();
            st.set_selected_range(end..end, cx);
        });
        self.composer_history_for_mut(slot).applying = false;
        cx.notify();
        true
    }
}

/// Tracks shell-style ↑/↓ prompt history navigation state for the active session composer.
#[derive(Debug, Default)]
pub(super) struct ComposerHistoryState {
    session_id: Option<String>,
    pub(super) index: Option<usize>,
    draft: Option<String>,
    pub(super) applying: bool,
}

impl ComposerHistoryState {
    pub(super) fn is_browsing(&self) -> bool {
        self.index.is_some()
    }

    pub(super) fn reset(&mut self) {
        self.session_id = None;
        self.index = None;
        self.draft = None;
    }
}

fn collect_session_prompt_history<T: AsRef<TimelineItem>>(
    timeline: &[T],
    queued_prompts: &[QueuedPrompt],
) -> Vec<String> {
    let mut history: Vec<String> = Vec::new();
    let mut push_dedup = |raw: &str| {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return;
        }
        if history.last().is_some_and(|prev| prev == trimmed) {
            return;
        }
        history.push(trimmed.to_owned());
    };
    for item in timeline {
        if let TimelineItem::UserMessage { text, .. } = item.as_ref() {
            push_dedup(text);
        }
    }
    for queued in queued_prompts {
        push_dedup(&queued.text);
    }
    history
}

fn clamp_char_boundary(text: &str, byte_idx: usize) -> usize {
    let mut pos = byte_idx.min(text.len());
    while pos > 0 && !text.is_char_boundary(pos) {
        pos -= 1;
    }
    pos
}

/// Decides whether ↑/↓ should step prompt history instead of moving the caret within the textarea.
fn cursor_allows_history_step(
    text: &str,
    sel: Range<usize>,
    browsing: bool,
    step_up: bool,
) -> bool {
    if !sel.is_empty() {
        return false;
    }
    let pos = clamp_char_boundary(text, sel.start);
    if step_up {
        let on_first_line = !text[..pos].contains('\n');
        // 连续按 ↑ 翻阅历史时，即使上一条是多行内容（光标落在末尾），也允许直接继续往前翻；
        // 一旦用户用 ← 或鼠标把光标移进正文中间，则恢复正常多行上下移动。
        on_first_line || (browsing && pos == text.len())
    } else {
        browsing && !text[pos..].contains('\n')
    }
}

fn step_prompt_history(
    history: &[String],
    current_index: Option<usize>,
    saved_draft: &mut Option<String>,
    current_text: &str,
    step_up: bool,
) -> Option<(Option<usize>, String)> {
    if history.is_empty() {
        return None;
    }
    if step_up {
        match current_index {
            None => {
                *saved_draft = Some(current_text.to_owned());
                let idx = history.len() - 1;
                Some((Some(idx), history[idx].clone()))
            }
            Some(0) => None,
            Some(idx) => {
                let next = idx.min(history.len() - 1).saturating_sub(1);
                Some((Some(next), history[next].clone()))
            }
        }
    } else {
        let idx = current_index?;
        let next = idx + 1;
        if next < history.len() {
            Some((Some(next), history[next].clone()))
        } else {
            let restored = saved_draft.take().unwrap_or_default();
            Some((None, restored))
        }
    }
}

#[cfg(test)]
mod composer_history_tests {
    use super::*;

    fn user_msg(text: &str) -> TimelineItem {
        TimelineItem::UserMessage {
            id: "m".into(),
            text: text.into(),
            image_paths: Vec::new(),
            vault_refs: Vec::new(),
        }
    }

    fn queued(text: &str) -> QueuedPrompt {
        QueuedPrompt {
            id: "q".into(),
            text: text.into(),
            wire_text: None,
            vault_refs: Vec::new(),
            referenced_session_ids: Vec::new(),
            authorized_creds: Vec::new(),
            image_paths: Vec::new(),
        }
    }

    #[test]
    fn collect_history_preserves_order_and_dedups_adjacent() {
        let timeline = vec![
            user_msg("  第一个问题  "),
            user_msg(""),
            user_msg("第一个问题"),
            TimelineItem::AssistantMessage {
                id: "a1".into(),
                text: "reply".into(),
                agent_kind: None,
            },
            user_msg("第二个问题"),
            user_msg("第一个问题"),
        ];
        let queue = vec![queued("第一个问题"), queued("排队中的问题")];

        let history = collect_session_prompt_history(&timeline, &queue);
        assert_eq!(
            history,
            vec!["第一个问题", "第二个问题", "第一个问题", "排队中的问题"]
        );
    }

    #[test]
    fn step_history_up_and_down_restores_unsent_draft() {
        let history = vec!["第一条".to_string(), "第二条".to_string()];
        let mut draft = None;

        // Fresh draft -> Up recalls newest and saves draft.
        let (idx, text) = step_prompt_history(&history, None, &mut draft, "未发送草稿", true)
            .expect("should recall newest");
        assert_eq!(idx, Some(1));
        assert_eq!(text, "第二条");
        assert_eq!(draft.as_deref(), Some("未发送草稿"));

        // Up again recalls oldest.
        let (idx, text) =
            step_prompt_history(&history, idx, &mut draft, &text, true).expect("should recall oldest");
        assert_eq!(idx, Some(0));
        assert_eq!(text, "第一条");

        // Up at oldest returns None.
        assert!(step_prompt_history(&history, idx, &mut draft, &text, true).is_none());

        // Down moves forward to newest.
        let (idx, text) =
            step_prompt_history(&history, idx, &mut draft, &text, false).expect("should step down");
        assert_eq!(idx, Some(1));
        assert_eq!(text, "第二条");

        // Down past newest restores original unsent draft.
        let (idx, text) = step_prompt_history(&history, idx, &mut draft, &text, false)
            .expect("should restore draft");
        assert_eq!(idx, None);
        assert_eq!(text, "未发送草稿");
        assert_eq!(draft, None);

        // Down when not browsing returns None.
        assert!(step_prompt_history(&history, None, &mut draft, &text, false).is_none());
    }

    #[test]
    fn cursor_gate_respects_multiline_editing_and_browsing() {
        let single = "你好世界";
        assert!(cursor_allows_history_step(single, 0..0, false, true));
        assert!(cursor_allows_history_step(single, single.len()..single.len(), false, true));
        assert!(!cursor_allows_history_step(single, single.len()..single.len(), false, false));
        assert!(!cursor_allows_history_step(single, 0..3, false, true));

        let multi = "第一行\n第二行";
        let line1_end = "第一行".len();
        let line2_mid = line1_end + 1 + "第".len();
        let end = multi.len();

        // Fresh multiline draft: line 1 triggers Up, line 2 moves caret up instead.
        assert!(cursor_allows_history_step(multi, line1_end..line1_end, false, true));
        assert!(!cursor_allows_history_step(multi, line2_mid..line2_mid, false, true));
        assert!(!cursor_allows_history_step(multi, end..end, false, true));

        // Browsing multiline history: caret at end fast-flips Up and Down; caret mid-line-2 edits normally.
        assert!(cursor_allows_history_step(multi, end..end, true, true));
        assert!(cursor_allows_history_step(multi, end..end, true, false));
        assert!(!cursor_allows_history_step(multi, line2_mid..line2_mid, true, true));
        assert!(cursor_allows_history_step(multi, line2_mid..line2_mid, true, false));
        assert!(!cursor_allows_history_step(multi, line1_end..line1_end, true, false));
    }
}
