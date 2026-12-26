use std::sync::Arc;

use aio_agent::AgentKind;
use aio_workbench::{
    PromptDelivery, WIKI_PROJECT_ID, WikiAiTaskKind, build_wiki_ai_prompt,
};
use gpui::{Context, Window};

use super::{AioApp, DomainTab};

impl AioApp {
    pub fn enter_wiki_domain(&mut self, cx: &mut Context<Self>) {
        if self.selected_project_id.as_deref() != Some(WIKI_PROJECT_ID) {
            self.agent_last_project_id = self.selected_project_id.clone();
            self.agent_last_session_id = self.selected_session_id.clone();
        }
        let _ = self.service.ensure_wiki_project();
        self.selected_project_id = Some(WIKI_PROJECT_ID.to_owned());
        self.at_file_cache = None;

        let target_sid = self
            .wiki_session_id
            .clone()
            .filter(|sid| {
                self.service.session_snapshot(sid).is_some_and(|s| {
                    s.record.project_id == WIKI_PROJECT_ID && !s.record.archived
                })
            })
            .or_else(|| {
                self.service
                    .list_sessions(Some(WIKI_PROJECT_ID))
                    .into_iter()
                    .find(|s| !s.archived)
                    .map(|s| s.id)
            })
            .or_else(|| self.service.create_wiki_session(None, None).ok().map(|r| r.id));

        self.wiki_session_id = target_sid.clone();
        self.selected_session_id = target_sid.clone();
        self.close_terminal_dock(cx);
        self.refresh_current_agent(false);
        if let Some(sid) = target_sid {
            self.scroll_timeline_to_bottom(cx);
            self.connect_session(sid, cx);
        }
    }

    pub fn leave_wiki_domain(&mut self, cx: &mut Context<Self>) {
        if self.selected_project_id.as_deref() == Some(WIKI_PROJECT_ID) {
            self.wiki_session_id = self.selected_session_id.clone();
        }
        self.wiki_composer_mode = None;
        self.at_file_cache = None;
        self.selected_project_id = self.agent_last_project_id.clone();
        self.selected_session_id = self.agent_last_session_id.clone();
        self.refresh_current_agent(false);
        cx.notify();
    }

    pub fn set_wiki_ai_open(&mut self, open: bool, cx: &mut Context<Self>) {
        if self.wiki_ai_open != open {
            self.wiki_ai_open = open;
            self.save_ui_prefs();
            cx.notify();
        }
    }

    pub fn select_wiki_session(
        &mut self,
        sid: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.wiki_session_id = Some(sid.clone());
        self.selected_project_id = Some(WIKI_PROJECT_ID.to_owned());
        self.selected_session_id = Some(sid.clone());
        self.scroll_timeline_to_bottom(cx);
        self.refresh_current_agent(false);
        self.connect_session(sid, cx);
        self.focus_composer(window, cx);
        cx.notify();
    }

    pub fn create_wiki_session(
        &mut self,
        agent_kind: Option<AgentKind>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self.service.create_wiki_session(agent_kind, None) {
            Ok(rec) => {
                self.wiki_session_id = Some(rec.id.clone());
                self.selected_project_id = Some(WIKI_PROJECT_ID.to_owned());
                self.selected_session_id = Some(rec.id.clone());
                self.scroll_timeline_to_bottom(cx);
                self.refresh_current_agent(false);
                self.connect_session(rec.id, cx);
                self.focus_composer(window, cx);
                cx.notify();
            }
            Err(err) => {
                self.show_toast(format!("新建知识库会话失败：{err}"), cx);
            }
        }
    }

    pub fn delete_wiki_session(&mut self, sid: String, cx: &mut Context<Self>) {
        let remaining_next = self
            .service
            .list_sessions(Some(WIKI_PROJECT_ID))
            .into_iter()
            .find(|s| !s.archived && s.id != sid)
            .map(|s| s.id);
        if self.wiki_session_id.as_deref() == Some(sid.as_str()) {
            self.wiki_session_id = remaining_next.clone();
        }
        if self.selected_session_id.as_deref() == Some(sid.as_str()) {
            self.selected_session_id = remaining_next.clone();
            self.refresh_current_agent(false);
            if let Some(next_id) = remaining_next {
                self.scroll_timeline_to_bottom(cx);
                self.connect_session(next_id, cx);
            }
        }
        let svc = Arc::clone(&self.service);
        cx.spawn(async move |this, cx| {
            let rt = svc.runtime().clone();
            let _ = rt
                .spawn(async move { svc.remove_session(&sid, false).await })
                .await;
            let _ = this.update(cx, |app, cx| {
                app.show_toast("已删除知识库会话", cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub fn toggle_wiki_composer_mode(
        &mut self,
        kind: WikiAiTaskKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.wiki_composer_mode == Some(kind) {
            self.wiki_composer_mode = None;
        } else {
            self.wiki_composer_mode = Some(kind);
        }
        self.focus_composer(window, cx);
        cx.notify();
    }

    pub fn handle_wiki_root_changed(&mut self, cx: &mut Context<Self>) {
        self.wiki_root_pref = self.service.load_ui_prefs().wiki_root;
        self.at_file_cache = None;
        self.at_file_cache_inflight_cwd = None;
        if self.domain == DomainTab::Vault {
            let _ = self.service.ensure_wiki_project();
            // Create a fresh session pointing at the new wiki_root directory so the CLI cwd matches.
            if let Ok(rec) = self.service.create_wiki_session(None, None) {
                self.wiki_session_id = Some(rec.id.clone());
                self.selected_project_id = Some(WIKI_PROJECT_ID.to_owned());
                self.selected_session_id = Some(rec.id.clone());
                self.refresh_current_agent(false);
                self.connect_session(rec.id, cx);
            }
        }
        cx.notify();
    }

    pub(super) fn vault_secret_titles(&self) -> Vec<String> {
        self.service
            .list_vault_entries()
            .into_iter()
            .filter(|e| e.kind == aio_workbench::VaultEntryKind::Secret)
            .map(|e| e.title)
            .collect()
    }

    pub fn trigger_wiki_ingest(
        &mut self,
        raw_paths: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.wiki_ai_open {
            self.wiki_ai_open = true;
            self.save_ui_prefs();
        }
        let sid = match self.ensure_active_wiki_session(cx) {
            Some(sid) => sid,
            None => {
                self.show_toast("请先在设置中启用至少一个 AI Agent", cx);
                return;
            }
        };
        let secret_titles = self.vault_secret_titles();
        let display_text = if raw_paths.is_empty() {
            "整理收件箱".to_owned()
        } else {
            format!("整理收件箱：{}", raw_paths.join("、"))
        };
        let wire_text = build_wiki_ai_prompt(
            WikiAiTaskKind::Ingest,
            "",
            &raw_paths,
            &secret_titles,
        );
        self.banner_message = None;
        let outcome = self.service.spawn_send_prompt_masked(
            sid,
            display_text,
            wire_text,
            Vec::new(),
            Vec::new(),
            PromptDelivery::QueueIfBusy,
        );
        self.notify_prompt_dispatch_outcome(outcome, cx);
        self.scroll_timeline_to_bottom(cx);
        self.focus_composer(window, cx);
        cx.notify();
    }

    pub(super) fn ensure_active_wiki_session(&mut self, cx: &mut Context<Self>) -> Option<String> {
        let existing = self.selected_session_id.clone().filter(|sid| {
            self.service.session_snapshot(sid).is_some_and(|s| {
                s.record.project_id == WIKI_PROJECT_ID && !s.record.archived
            })
        });
        if let Some(sid) = existing {
            return Some(sid);
        }
        let rec = self.service.create_wiki_session(None, None).ok()?;
        self.wiki_session_id = Some(rec.id.clone());
        self.selected_project_id = Some(WIKI_PROJECT_ID.to_owned());
        self.selected_session_id = Some(rec.id.clone());
        self.refresh_current_agent(false);
        self.connect_session(rec.id.clone(), cx);
        Some(rec.id)
    }
}
