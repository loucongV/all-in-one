use std::path::{Path, PathBuf};
use std::sync::Arc;

use aio_platform::ExecutionEnv;
use aio_workbench::PreviewContent;
use gpui::{Context, Window};
use gpui_component::input::Position;

use super::{AioApp, DomainTab, InspectorTab, parse_preview_target};
use crate::views::code::EditorPane;

impl AioApp {
    pub fn open_preview(
        &mut self,
        raw_path: String,
        is_diff: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(sid) = self.selected_session_id.clone() else {
            return;
        };
        let (clean, target_range) = parse_preview_target(&raw_path);
        // In Knowledge Base split mode, clicking a Markdown file link inside the AI reply opens
        // that document directly in the center Wiki reader instead of opening a Code inspector.
        if self.domain == DomainTab::Vault && self.wiki_ai_open && !is_diff {
            let wiki_root = self.service.wiki_root();
            let candidate_rel = if is_absolute_any_os_path(&clean) {
                let env = self.current_project_env();
                let host = resolve_attachment_host_path_for_env(&env, &clean);
                host.strip_prefix(&wiki_root)
                    .ok()
                    .map(|p| p.to_string_lossy().replace('\\', "/"))
            } else {
                Some(clean.trim_start_matches("./").replace('\\', "/"))
            };
            if let Some(rel) = candidate_rel
                && rel.ends_with(".md")
                && wiki_root.join(&rel).is_file()
            {
                self.vault.update(cx, |v, cx| {
                    v.reload_wiki(cx);
                    v.open_wiki_doc_by_path(rel, cx);
                });
                return;
            }
        }
        // In Code + Agent side-by-side split mode, clicking a file/line link in an Agent reply
        // opens and jumps directly inside the left Code editor instead of opening the Inspector.
        if self.domain == DomainTab::Code && self.code_agent_split_open && !is_diff {
            let env = self.current_project_env();
            let resolved_str = if is_absolute_any_os_path(&clean) {
                clean.clone()
            } else if let Some(cwd) = self.current_snapshot().map(|s| s.record.cwd) {
                join_env_path(&cwd, &clean)
            } else if let Some(ws_root) = self.code.read(cx).active_workspace_root() {
                ws_root.join(&clean).to_string_lossy().into_owned()
            } else {
                clean.clone()
            };
            if is_image_path_ext(&resolved_str) {
                self.open_image_preview_for(
                    crate::views::agent_stage::TimelineSlot::Main,
                    resolved_str,
                    cx,
                );
                return;
            }
            let host_path = resolve_attachment_host_path_for_env(&env, &resolved_str);
            let target_pos = target_range.map(|(start_line, _)| (start_line.saturating_sub(1), 0));
            self.code.update(cx, |view, cx| {
                view.open_file(host_path, EditorPane::Primary, target_pos, true, window, cx);
            });
            return;
        }
        // In Agent conversations, clicking a `.pptx` / `.ppt` link opens the interactive PPT
        // viewer in the right-side Inspector split pane by default (with a fullscreen expand
        // button in its toolbar). Outside Agent domain, fall back to the fullscreen modal.
        if !is_diff && aio_code::is_ppt_path_str(&clean) {
            let env = self.current_project_env();
            let resolved_str = if is_absolute_any_os_path(&clean) {
                clean.clone()
            } else if let Some(cwd) = self.current_snapshot().map(|s| s.record.cwd) {
                join_env_path(&cwd, &clean)
            } else {
                clean.clone()
            };
            let host_path = resolve_attachment_host_path_for_env(&env, &resolved_str);
            if self.domain == DomainTab::Agent {
                self.open_ppt_in_inspector(host_path, resolved_str, cx);
            } else {
                self.open_ppt_preview_host(host_path, resolved_str, cx);
            }
            return;
        }
        self.inspector_ppt_viewer = None;
        self.preview_load_seq = self.preview_load_seq.wrapping_add(1);
        let seq = self.preview_load_seq;

        self.close_other_right_splits(super::RightSplitSlot::Inspector, cx);
        self.inspector_open = true;
        self.inspector_tab = InspectorTab::Preview;
        self.preview_raw = false;
        self.preview_target_range = target_range;
        if let Ok(mut guard) = self.preview_highlight_lines.write() {
            *guard = target_range;
        }
        self.preview = Some(PreviewContent::Text {
            path: clean.clone(),
            content: "加载中...".to_string(),
            is_diff: false,
        });
        self.preview_editor.update(cx, |st, cx| {
            st.set_value("加载中...", window, cx);
        });
        cx.notify();

        let svc = Arc::clone(&self.service);
        let should_locate_first_change = !is_diff && target_range.is_none();
        cx.spawn_in(window, async move |this, cx| {
            let rt = svc.runtime().clone();
            let (content, auto_changed_range) = rt
                .spawn(async move {
                    if is_diff {
                        (svc.load_file_diff(&sid, &clean).await, None)
                    } else {
                        let preview = svc.load_preview(&sid, &clean).await;
                        let auto_range = if should_locate_first_change
                            && matches!(preview, PreviewContent::Text { is_diff: false, .. })
                        {
                            match svc.load_file_diff(&sid, &clean).await {
                                PreviewContent::Text { content: diff_text, .. } => {
                                    let parsed = aio_code::parse_unified_diff(&diff_text);
                                    parsed.hunks.first().map(|h| {
                                        let s = h.new_start_line.max(1);
                                        let e = s.saturating_add(h.new_line_count.saturating_sub(1));
                                        (s, e)
                                    })
                                }
                                _ => None,
                            }
                        } else {
                            None
                        };
                        (preview, auto_range)
                    }
                })
                .await
                .unwrap_or_else(|e| {
                    (
                        PreviewContent::Error {
                            path: raw_path,
                            message: e.to_string(),
                        },
                        None,
                    )
                });
            let effective_range = target_range.or(auto_changed_range);
            let _ = this.update_in(cx, |app, window, cx| {
                if app.preview_load_seq != seq {
                    return;
                }
                if let PreviewContent::Text {
                    ref path,
                    ref content,
                    is_diff: false,
                } = content
                {
                    app.preview_target_range = effective_range;
                    if let Ok(mut guard) = app.preview_highlight_lines.write() {
                        *guard = effective_range;
                    }
                    let lang_id = app
                        .code
                        .read(cx)
                        .detect_language_id(std::path::Path::new(path), content.lines().next());
                    let text_for_editor = content.clone();
                    app.preview_editor.update(cx, |st, cx| {
                        st.set_highlighter(lang_id, cx);
                        st.set_readonly(true, cx);
                        st.set_value(text_for_editor, window, cx);
                        if let Some((start_line, _)) = effective_range {
                            st.set_cursor_position(
                                Position {
                                    line: start_line.saturating_sub(1),
                                    character: 0,
                                },
                                window,
                                cx,
                            );
                        }
                    });
                    if let Some((start_line, _)) = effective_range {
                        let target_0based = start_line.saturating_sub(1);
                        cx.on_next_frame(window, move |app, window, cx| {
                            if app.preview_load_seq != seq {
                                return;
                            }
                            app.preview_editor.update(cx, |st, cx| {
                                st.set_cursor_position(
                                    Position {
                                        line: target_0based,
                                        character: 0,
                                    },
                                    window,
                                    cx,
                                );
                            });
                            cx.notify();
                        });
                    }
                }
                app.preview = Some(content);
                cx.notify();
            });
        })
        .detach();
    }

    pub fn refresh_changed_files(&mut self, cx: &mut Context<Self>) {
        let Some(sid) = self.selected_session_id.clone() else {
            self.changed_files.clear();
            return;
        };
        let svc = Arc::clone(&self.service);
        cx.spawn(async move |this, cx| {
            let rt = svc.runtime().clone();
            let res = rt
                .spawn(async move { svc.changed_files(&sid).await })
                .await;
            if let Ok(Ok(files)) = res {
                let _ = this.update(cx, |app, cx| {
                    app.changed_files = files;
                    cx.notify();
                });
            }
        })
        .detach();
    }
}

pub(crate) fn resolve_attachment_host_path_for_env(
    env: &ExecutionEnv,
    raw_path: &str,
) -> PathBuf {
    if aio_platform::env::is_windows_host_path(raw_path) {
        return PathBuf::from(raw_path);
    }
    if env.is_wsl()
        && !cfg!(windows)
        && std::path::Path::new(raw_path).starts_with(aio_platform::env::clipboard_temp_dir())
    {
        return PathBuf::from(raw_path);
    }
    env.to_host_path(raw_path)
}

pub(super) fn is_absolute_any_os_path(path: &str) -> bool {
    let bytes = path.as_bytes();
    path.starts_with('/')
        || path.starts_with('\\')
        || (bytes.len() >= 3
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && (bytes[2] == b'\\' || bytes[2] == b'/'))
}

pub(super) fn join_env_path(base: &str, rel: &str) -> String {
    let clean_rel = rel.trim_start_matches("./").trim_start_matches(".\\");
    if base.contains('\\') && !base.starts_with('/') {
        let b = base.trim_end_matches(['\\', '/']);
        format!("{b}\\{}", clean_rel.replace('/', "\\"))
    } else {
        let b = base.trim_end_matches('/');
        format!("{b}/{}", clean_rel.replace('\\', "/"))
    }
}

pub(super) fn is_image_path_ext(path: &str) -> bool {
    Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| {
            matches!(
                ext.to_ascii_lowercase().as_str(),
                "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "svg"
            )
        })
}
