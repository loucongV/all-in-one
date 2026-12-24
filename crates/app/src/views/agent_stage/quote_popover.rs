use std::collections::HashMap;
use std::path::Path;
use std::rc::Rc;

use aio_platform::ExecutionEnv;
use aio_workbench::{SessionStatus, WorkbenchService};
use gpui::{
    Anchor, AnyElement, App, ElementId, InteractiveElement, IntoElement, MouseButton,
    ParentElement, SharedString, Stateful, StatefulInteractiveElement, Styled, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::Sizable as _;
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::popover::Popover;

use crate::theme::{
    ACCENT_BLUE, ACCENT_BLUE_BG, BG_ACTIVE, BG_CARD, BG_HOVER, BG_PANEL, BORDER_SUBTLE, IconName,
    TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY, c, icon, status_color,
};
use crate::ui::{menu_panel, menu_section_header, popover_shadow};

/// Viewport-relative geometry used to anchor the floating "✨ 引用到会话 ▾" bubble directly
/// above (or below, near the top edge) a text selection across Code, Markdown Preview, and Terminal.
#[derive(Debug, Clone, Copy)]
pub struct QuoteBubbleBounds {
    pub sel_left: f32,
    pub sel_top: f32,
    pub sel_bottom: f32,
    pub container_w: f32,
    pub container_h: f32,
    pub min_x: f32,
}

const QUOTE_PILL_W: f32 = 132.0;
const QUOTE_PILL_H: f32 = 28.0;
const QUOTE_PILL_GAP: f32 = 6.0;

/// Computes `(left_px, top_px)` for the shared floating quote bubble: prefers directly above
/// `sel_top`, flips below `sel_bottom` near the top edge, and clamps horizontally inside the pane.
pub fn compute_quote_bubble_anchor(b: QuoteBubbleBounds) -> Option<(f32, f32)> {
    if b.container_w <= 40.0
        || b.container_h <= 20.0
        || b.sel_bottom < 0.0
        || b.sel_top > b.container_h
    {
        return None;
    }
    let y = if b.sel_top >= QUOTE_PILL_H + QUOTE_PILL_GAP + 2.0 {
        b.sel_top - QUOTE_PILL_H - QUOTE_PILL_GAP
    } else {
        (b.sel_bottom + QUOTE_PILL_GAP)
            .clamp(4.0, (b.container_h - QUOTE_PILL_H - 6.0).max(4.0))
    };
    let max_x = (b.container_w - QUOTE_PILL_W - 10.0).max(b.min_x);
    let x = b.sel_left.clamp(b.min_x, max_x);
    Some((x, y))
}

/// Shared positioned overlay wrapper for the floating quote bubble that keeps pointer interaction
/// isolated from the underlying editor, preview, or terminal selection layer.
pub fn floating_quote_bubble_overlay(
    id: impl Into<ElementId>,
    left_px: f32,
    top_px: f32,
    content: impl IntoElement,
) -> Stateful<gpui::Div> {
    div()
        .id(id)
        .absolute()
        .left(px(left_px))
        .top(px(top_px))
        .cursor_default()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_mouse_up(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_mouse_move(|_, _, cx| cx.stop_propagation())
        .child(content)
}

/// Lazy session loader closure passed to floating quote popovers so session/project
/// queries execute only when a popover actually opens (zero per-frame work while closed).
pub type QuoteSessionLoader = Rc<dyn Fn(&App) -> Vec<QuoteSessionItem>>;

fn normalize_comparable_key(path: &Path) -> String {
    let normalized = aio_code::normalize_comparable_path(path);
    let trimmed = normalized.trim_end_matches('/');
    if cfg!(windows) || trimmed.as_bytes().get(1) == Some(&b':') {
        trimmed.to_ascii_lowercase()
    } else {
        trimmed.to_owned()
    }
}

fn path_contains(parent: &str, child: &str) -> bool {
    parent == child
        || (child.len() > parent.len()
            && child.starts_with(parent)
            && child.as_bytes().get(parent.len()) == Some(&b'/'))
}

/// Resolves the best-matching project ID for `target_path` (supporting worktree session CWDs,
/// exact matches, and parent/child containment) from pre-loaded projects and sessions.
fn resolve_matching_project_id(
    target_path: &Path,
    projects: &[aio_workbench::ProjectRecord],
    sessions: &[aio_workbench::SessionRecord],
) -> Option<String> {
    let target_norm = normalize_comparable_key(target_path);
    if target_norm.is_empty() {
        return None;
    }
    let proj_envs: HashMap<&str, &ExecutionEnv> = projects
        .iter()
        .map(|p| (p.id.as_str(), &p.env))
        .collect();
    // Match Worktree sessions directly so a Worktree opened in Code or Terminal still
    // resolves back to its parent project for quoting & split session grouping.
    for sess in sessions {
        let env = proj_envs
            .get(sess.project_id.as_str())
            .copied()
            .unwrap_or(&ExecutionEnv::Local);
        let sess_norm = normalize_comparable_key(&env.to_host_path(&sess.cwd));
        if !sess_norm.is_empty() && path_contains(&sess_norm, &target_norm) {
            return Some(sess.project_id.clone());
        }
        let raw_norm = normalize_comparable_key(Path::new(&sess.cwd));
        if !raw_norm.is_empty() && path_contains(&raw_norm, &target_norm) {
            return Some(sess.project_id.clone());
        }
    }
    // Prefer exact project root match first, then parent/child containment.
    let mut best: Option<(u8, String)> = None;
    for proj in projects {
        let host_norm = normalize_comparable_key(&proj.env.to_host_path(&proj.root_path));
        let raw_norm = normalize_comparable_key(Path::new(&proj.root_path));
        let rank = [host_norm.as_str(), raw_norm.as_str()]
            .into_iter()
            .filter(|k| !k.is_empty())
            .filter_map(|proj_norm| {
                if proj_norm == target_norm {
                    Some(0u8)
                } else if path_contains(proj_norm, &target_norm)
                    || path_contains(&target_norm, proj_norm)
                {
                    Some(1u8)
                } else {
                    None
                }
            })
            .min();
        if let Some(r) = rank
            && best.as_ref().is_none_or(|(br, _)| r < *br)
        {
            best = Some((r, proj.id.clone()));
        }
    }
    best.map(|(_, id)| id)
}

/// Resolves the best-matching project ID for `target_path` in a single projects+sessions pass.
pub fn matching_project_id_for_path(
    service: &WorkbenchService,
    target_path: &Path,
) -> Option<String> {
    let projects = service.list_projects();
    let sessions = service.list_sessions(None);
    resolve_matching_project_id(target_path, &projects, &sessions)
}

/// Builds the full list of non-archived [`QuoteSessionItem`]s in a single projects+sessions pass,
/// marking workspace-matching sessions relative to `target_path` and highlighting `active_sid`.
pub fn build_quote_session_items_for_path(
    service: &WorkbenchService,
    target_path: Option<&Path>,
    active_sid: Option<&str>,
) -> Vec<QuoteSessionItem> {
    let projects = service.list_projects();
    let sessions = service.list_sessions(None);
    let matching_pid =
        target_path.and_then(|p| resolve_matching_project_id(p, &projects, &sessions));
    let project_names: HashMap<String, String> =
        projects.into_iter().map(|p| (p.id, p.name)).collect();

    sessions
        .into_iter()
        .filter(|s| !s.archived)
        .map(|s| QuoteSessionItem {
            matches_workspace: matching_pid.as_deref() == Some(s.project_id.as_str()),
            is_active: active_sid == Some(s.id.as_str()),
            project_name: project_names
                .get(&s.project_id)
                .cloned()
                .unwrap_or_default(),
            agent_name: s.agent_kind.name(),
            status: s.status,
            id: s.id,
            title: s.title,
        })
        .collect()
}

/// Session entry rendered inside the shared "引用到会话" floating picker popover.
#[derive(Debug, Clone)]
pub struct QuoteSessionItem {
    pub id: String,
    pub title: String,
    pub project_name: String,
    pub agent_name: &'static str,
    pub status: SessionStatus,
    pub matches_workspace: bool,
    pub is_active: bool,
}

/// Configuration for the shared "引用到会话" trigger & target-session picker popover
/// used identically across Code Workbench and Terminal Workspace.
pub struct QuoteSessionPopoverSpec {
    pub popover_id: SharedString,
    pub trigger_id: SharedString,
    pub list_id: SharedString,
    pub item_id_prefix: &'static str,
    pub new_session_id: SharedString,
    pub tooltip: &'static str,
    pub badge_icon: IconName,
    pub header_badge: String,
    pub matching_group_label: &'static str,
    pub compact_breadcrumb: bool,
}

/// Renders the unified "✨ 引用到会话 v" floating popover trigger + session picker menu.
/// `load_sessions` is invoked lazily only when the popover opens.
pub fn render_quote_to_session_popover(
    spec: QuoteSessionPopoverSpec,
    load_sessions: impl Fn(&App) -> Vec<QuoteSessionItem> + 'static,
    on_select_session: impl Fn(String, &mut Window, &mut App) + 'static,
    on_new_session: impl Fn(&mut Window, &mut App) + 'static,
) -> AnyElement {
    let QuoteSessionPopoverSpec {
        popover_id,
        trigger_id,
        list_id,
        item_id_prefix,
        new_session_id,
        tooltip,
        badge_icon,
        header_badge,
        matching_group_label,
        compact_breadcrumb,
    } = spec;
    let trigger_h = if compact_breadcrumb { 20.0 } else { 28.0 };
    let load_sessions = Rc::new(load_sessions);
    let on_select_session = Rc::new(on_select_session);
    let on_new_session = Rc::new(on_new_session);

    Popover::new(popover_id)
        .anchor(Anchor::TopLeft)
        .appearance(false)
        .trigger(
            Button::new(trigger_id)
                .ghost()
                .xsmall()
                .compact()
                .h(px(trigger_h))
                .px(px(if compact_breadcrumb { 6.0 } else { 10.0 }))
                .rounded(px(if compact_breadcrumb { 4.0 } else { 8.0 }))
                .bg(if compact_breadcrumb {
                    c(BG_CARD)
                } else {
                    c(BG_PANEL)
                })
                .border_1()
                .border_color(if compact_breadcrumb {
                    c(BORDER_SUBTLE)
                } else {
                    c(ACCENT_BLUE)
                })
                .when(!compact_breadcrumb, |b| b.shadow(popover_shadow()))
                .tooltip(tooltip)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .text_size(if compact_breadcrumb {
                            crate::theme::text_micro()
                        } else {
                            crate::theme::text_caption()
                        })
                        .font_weight(if compact_breadcrumb {
                            gpui::FontWeight::NORMAL
                        } else {
                            gpui::FontWeight::SEMIBOLD
                        })
                        .text_color(if compact_breadcrumb {
                            c(TEXT_SECONDARY)
                        } else {
                            c(TEXT_PRIMARY)
                        })
                        .child(
                            icon(
                                IconName::Sparkles,
                                if compact_breadcrumb { 11.0 } else { 12.0 },
                            )
                            .text_color(c(ACCENT_BLUE)),
                        )
                        .child("引用到会话")
                        .child(icon(IconName::ChevronDown, 12.0).text_color(c(TEXT_MUTED))),
                ),
        )
        .content(move |_, _, cx| {
            let pop = cx.entity();
            let sessions = (load_sessions)(cx);
            let (matching, others): (Vec<_>, Vec<_>) =
                sessions.into_iter().partition(|sess| sess.matches_workspace);

            let render_group =
                |group_label: &'static str, group_sessions: &[QuoteSessionItem]| {
                    let rows: Vec<_> = group_sessions
                        .iter()
                        .map(|sess| {
                            let pop_item = pop.clone();
                            let on_select = Rc::clone(&on_select_session);
                            let sid = sess.id.clone();
                            let title = sess.title.clone();
                            let subtitle = if sess.project_name.is_empty() {
                                sess.agent_name.to_string()
                            } else {
                                format!("{} · {}", sess.project_name, sess.agent_name)
                            };
                            let is_active = sess.is_active;
                            let status = sess.status;
                            div()
                                .id(SharedString::from(format!("{item_id_prefix}{}", sess.id)))
                                .w_full()
                                .px_2p5()
                                .py_1p5()
                                .rounded_lg()
                                .cursor_pointer()
                                .bg(if is_active {
                                    c(BG_ACTIVE)
                                } else {
                                    c(BG_CARD)
                                })
                                .hover(|s| s.bg(c(BG_HOVER)))
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap_2()
                                .on_click(move |_, window, cx| {
                                    pop_item.update(cx, |st, cx| {
                                        st.dismiss(window, cx);
                                    });
                                    (on_select)(sid.clone(), window, cx);
                                })
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .child(
                                            div()
                                                .flex_shrink_0()
                                                .w(px(7.0))
                                                .h(px(7.0))
                                                .rounded_full()
                                                .bg(status_color(status)),
                                        )
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .flex()
                                                .flex_col()
                                                .child(
                                                    div()
                                                        .truncate()
                                                        .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
                                                        .font_weight(if is_active {
                                                            gpui::FontWeight::SEMIBOLD
                                                        } else {
                                                            gpui::FontWeight::NORMAL
                                                        })
                                                        .text_color(c(TEXT_PRIMARY))
                                                        .child(title),
                                                )
                                                .child(
                                                    div()
                                                        .truncate()
                                                        .text_size(crate::theme::text_micro())
                                                        .text_color(c(TEXT_MUTED))
                                                        .child(subtitle),
                                                ),
                                        ),
                                )
                                .when(is_active, |d| {
                                    d.child(
                                        div()
                                            .flex_shrink_0()
                                            .px_1p5()
                                            .py(px(1.0))
                                            .rounded_sm()
                                            .bg(c(ACCENT_BLUE_BG))
                                            .text_size(crate::theme::text_caption())
                                            .text_color(c(ACCENT_BLUE))
                                            .child("当前"),
                                    )
                                })
                        })
                        .collect();

                    div()
                        .w_full()
                        .flex()
                        .flex_col()
                        .gap_0p5()
                        .child(menu_section_header(group_label, None))
                        .children(rows)
                };

            let pop_new = pop.clone();
            let on_new = Rc::clone(&on_new_session);
            let empty = matching.is_empty() && others.is_empty();

            menu_panel()
                .w(px(308.0))
                .child(
                    div()
                        .px_2()
                        .py_1()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .items_center()
                                .gap_1p5()
                                .child(icon(badge_icon, 12.0).text_color(c(ACCENT_BLUE)))
                                .child(
                                    div()
                                        .truncate()
                                        .text_size(crate::theme::text_caption())
                                        .font_weight(gpui::FontWeight::SEMIBOLD)
                                        .text_color(c(TEXT_PRIMARY))
                                        .child(header_badge.clone()),
                                ),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .text_size(crate::theme::text_caption())
                                .text_color(c(TEXT_MUTED))
                                .child("选择目标会话"),
                        ),
                )
                .child(div().h(px(1.0)).w_full().bg(c(BORDER_SUBTLE)))
                .child(
                    div()
                        .id(list_id.clone())
                        .max_h(px(280.0))
                        .overflow_y_scroll()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .when(!matching.is_empty(), |d| {
                            d.child(render_group(matching_group_label, &matching))
                        })
                        .when(!others.is_empty(), |d| {
                            d.child(render_group(
                                if matching.is_empty() {
                                    "全部会话"
                                } else {
                                    "其他工作区会话"
                                },
                                &others,
                            ))
                        })
                        .when(empty, |d| {
                            d.child(
                                div()
                                    .px_2p5()
                                    .py_3()
                                    .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
                                    .text_color(c(TEXT_MUTED))
                                    .child("暂无可选会话，请点击下方新建"),
                            )
                        }),
                )
                .child(div().h(px(1.0)).w_full().bg(c(BORDER_SUBTLE)))
                .child(
                    div()
                        .id(new_session_id.clone())
                        .w_full()
                        .px_2p5()
                        .py_1p5()
                        .rounded_lg()
                        .cursor_pointer()
                        .hover(|s| s.bg(c(BG_HOVER)))
                        .flex()
                        .items_center()
                        .gap_2()
                        .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(c(ACCENT_BLUE))
                        .on_click(move |_, window, cx| {
                            pop_new.update(cx, |st, cx| {
                                st.dismiss(window, cx);
                            });
                            (on_new)(window, cx);
                        })
                        .child(icon(IconName::Plus, 12.0).text_color(c(ACCENT_BLUE)))
                        .child("新建会话并引用"),
                )
        })
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::{QuoteBubbleBounds, compute_quote_bubble_anchor};

    #[test]
    fn quote_bubble_anchors_above_selection_flips_near_top_and_clamps_right() {
        // Middle of pane: places directly above sel_top.
        let (x, y) = compute_quote_bubble_anchor(QuoteBubbleBounds {
            sel_left: 54.0,
            sel_top: 108.0,
            sel_bottom: 148.0,
            container_w: 832.0,
            container_h: 416.0,
            min_x: 10.0,
        })
        .unwrap();
        assert_eq!((x, y), (54.0, 74.0));

        // Near top edge: flips directly below sel_bottom.
        let (_, y_top) = compute_quote_bubble_anchor(QuoteBubbleBounds {
            sel_left: 38.0,
            sel_top: 8.0,
            sel_bottom: 28.0,
            container_w: 832.0,
            container_h: 416.0,
            min_x: 10.0,
        })
        .unwrap();
        assert_eq!(y_top, 34.0);

        // Near right edge: clamps cleanly inside container width.
        let (x_right, _) = compute_quote_bubble_anchor(QuoteBubbleBounds {
            sel_left: 782.0,
            sel_top: 108.0,
            sel_bottom: 128.0,
            container_w: 832.0,
            container_h: 416.0,
            min_x: 10.0,
        })
        .unwrap();
        assert_eq!(x_right, 832.0 - 132.0 - 10.0);
    }
}
