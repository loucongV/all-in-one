use std::{cell::Cell as Measure, rc::Rc};

use super::controls::{menu_item, tool};
use super::*;
use aio_terminal::{Color, CursorShape, Flags, Frame, NamedColor, Size};

const SURFACE_PAD_LEFT: f32 = 16.0;
const SURFACE_PAD_RIGHT: f32 = 10.0;
const SURFACE_PAD_Y: f32 = 8.0;

/// Estimates initial PTY `cols × rows` from target container pixel dimensions before
/// the first GPUI canvas paint has measured font metrics.
pub(super) fn estimate_size_for_pixels(pane_w: f32, pane_h: f32, font_size_px: f32) -> Size {
    let font_px = font_size_px.clamp(10.0, 32.0);
    let cell_w = (font_px * 0.56).max(4.0);
    let cell_h = (font_px * 1.42).round().max(8.0);
    let grid_w = (pane_w - SURFACE_PAD_LEFT - SURFACE_PAD_RIGHT).max(cell_w * 12.0);
    let grid_h = (pane_h - SURFACE_PAD_Y * 2.0).max(cell_h * 4.0);
    Size {
        cols: (grid_w / cell_w).floor().clamp(12., 1024.) as u16,
        rows: (grid_h / cell_h).floor().clamp(4., 512.) as u16,
        cell_width: cell_w.round() as u16,
        cell_height: cell_h as u16,
    }
}

#[derive(Clone, Copy)]
pub(super) struct Geometry {
    pub bounds: Bounds<Pixels>,
    width: f32,
    height: f32,
}

impl Geometry {
    /// Projects the target PTY dimensions for a newly opened or split pane so shells
    /// start with accurate `cols × rows` from frame 0 instead of reflowing from `100×26`.
    pub(super) fn projected_size(&self, split: Option<Axis>) -> Size {
        let raw_w = f32::from(self.bounds.size.width);
        let raw_h = f32::from(self.bounds.size.height);
        let (target_w, target_h) = match split {
            Some(Axis::Horizontal) => ((raw_w - 4.0) * 0.5, raw_h),
            Some(Axis::Vertical) => (raw_w, (raw_h - 32.0) * 0.5),
            None => (raw_w, raw_h),
        };
        Size {
            cols: (target_w / self.width).floor().clamp(12., 1024.) as u16,
            rows: (target_h / self.height).floor().clamp(4., 512.) as u16,
            cell_width: self.width.round().max(4.) as u16,
            cell_height: self.height.round().max(8.) as u16,
        }
    }

    fn cell(&self, position: Point<Pixels>) -> (usize, usize, bool) {
        let x = f32::from(position.x - self.bounds.left()) / self.width;
        let y = f32::from(position.y - self.bounds.top()) / self.height;
        (x as usize, y as usize, x.fract() > 0.5)
    }

    /// Computes `(left_px, top_px)` inside the terminal surface for the floating selection
    /// bubble, mirroring `code::editor_chrome::selection_toolbar_position`: anchored right above
    /// the selection when space permits, falling back just below the selection near the top edge.
    fn selection_bubble_position(
        &self,
        anchor_col: usize,
        vis_top: usize,
        vis_bottom: usize,
    ) -> Option<(f32, f32)> {
        compute_selection_bubble_position(
            anchor_col,
            vis_top,
            vis_bottom,
            self.width,
            self.height,
            f32::from(self.bounds.size.width),
            f32::from(self.bounds.size.height),
        )
    }
}

fn compute_selection_bubble_position(
    anchor_col: usize,
    vis_top: usize,
    vis_bottom: usize,
    cell_w: f32,
    cell_h: f32,
    grid_w: f32,
    grid_h: f32,
) -> Option<(f32, f32)> {
    if cell_w <= 0.0 || cell_h <= 0.0 || grid_w <= 40.0 || grid_h <= 20.0 {
        return None;
    }
    crate::views::agent_stage::compute_quote_bubble_anchor(
        crate::views::agent_stage::QuoteBubbleBounds {
            sel_left: SURFACE_PAD_LEFT + anchor_col as f32 * cell_w,
            sel_top: SURFACE_PAD_Y + vis_top as f32 * cell_h,
            sel_bottom: SURFACE_PAD_Y + (vis_bottom + 1) as f32 * cell_h,
            container_w: grid_w + SURFACE_PAD_LEFT + SURFACE_PAD_RIGHT,
            container_h: grid_h + SURFACE_PAD_Y * 2.0,
            min_x: 10.0,
        },
    )
}

impl TerminalView {
    pub(super) fn render_layout(
        &self,
        layout: &Layout,
        path: Vec<bool>,
        headers: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Layout::Split {
            axis,
            ratio,
            first,
            second,
        } = layout
        else {
            let Layout::Pane(id) = layout else {
                unreachable!()
            };
            return self.render_pane(*id, headers, cx);
        };
        let horizontal = *axis == Axis::Horizontal;
        let axis = *axis;
        let mut left = path.clone();
        left.push(false);
        let mut right = path.clone();
        right.push(true);
        let bounds = Rc::new(Measure::new(Bounds::default()));
        let measure = bounds.clone();
        div()
            .relative()
            .size_full()
            .min_h_0()
            .min_w_0()
            .flex()
            .when(!horizontal, |d| d.flex_col())
            .child(
                canvas(move |bounds, _, _| measure.set(bounds), |_, _, _, _| {})
                    .absolute()
                    .inset_0(),
            )
            .child(
                div()
                    .min_w_0()
                    .min_h_0()
                    .overflow_hidden()
                    .when(horizontal, |d| d.w(relative(*ratio)).h_full())
                    .when(!horizontal, |d| d.h(relative(*ratio)).w_full())
                    .child(self.render_layout(first, left, headers, cx)),
            )
            .child(
                div()
                    .id(SharedString::from(format!("pane-seam-{path:?}")))
                    .flex_shrink_0()
                    .bg(c(BORDER_SUBTLE))
                    .hover(|s| s.bg(c(ACCENT_BLUE)))
                    .when(horizontal, |d| d.w(px(4.)).h_full().cursor_col_resize())
                    .when(!horizontal, |d| d.h(px(4.)).w_full().cursor_row_resize())
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            this.drag = Some(SplitDrag {
                                path: path.clone(),
                                axis,
                                bounds: bounds.get(),
                            });
                            cx.stop_propagation();
                        }),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .overflow_hidden()
                    .when(horizontal, |d| d.h_full())
                    .when(!horizontal, |d| d.w_full())
                    .child(self.render_layout(second, right, headers, cx)),
            )
            .into_any_element()
    }

    fn render_pane(&self, id: PaneId, headers: bool, cx: &mut Context<Self>) -> AnyElement {
        let pane = &self.workspace.panes[&id];
        let active = self.workspace.active_id() == Some(id);
        let view = cx.entity();
        let weak = view.downgrade();
        let problem = match &pane.terminal {
            Ok(term) => term.exit.clone(),
            Err(e) => Some(e.clone()),
        };
        let mut font = font(self.font_family());
        // The symbol face has no Latin metrics. Keep cell width tied to the primary font.
        font.fallbacks = Some(FontFallbacks::from_fonts(vec![
            super::settings::SYMBOL_FONT.into(),
        ]));
        let font_size = px(self.settings.font_size.clamp(10, 32) as f32);
        let host = pane.launch.target.host();
        let mut body = div()
            .id(("terminal-pane", id))
            .size_full()
            .min_w_0()
            .min_h_0()
            .flex()
            .flex_col()
            .overflow_hidden()
            .when(headers, |d| {
                let (badge, caption, details) = if let Some(host) = host {
                    let mut details = vec![pane.launch.target.environment_label()];
                    if !host.group.is_empty() {
                        details.push(host.group.clone());
                    }
                    if let Some(delay) = self.latency.get(&host.id) {
                        details.push(format!("{} ms", delay.as_millis()));
                    }
                    if let Some(path) = &pane.launch.cwd {
                        details.push(path.clone());
                    }
                    (format!("#{id}"), host.name.clone(), details.join(" · "))
                } else {
                    let order = self
                        .workspace
                        .tab()
                        .and_then(|t| t.layout.ids().iter().position(|&p| p == id))
                        .unwrap_or_default()
                        + 1;
                    let caption = format!(
                        "{}   {}",
                        pane.launch.target.label(),
                        pane.launch.cwd.as_deref().unwrap_or("~")
                    );
                    (order.to_string(), caption.clone(), caption)
                };
                d.child(
                    div()
                        .id(("pane-top", id))
                        .flex()
                        .items_center()
                        .gap_2()
                        .h(px(28.))
                        .flex_shrink_0()
                        .px_2()
                        .bg(c(if active { BG_CARD } else { BG_PANEL }))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, ev: &MouseDownEvent, w, cx| {
                                this.workspace.focus(id);
                                this.focus_grid(w, cx);
                                if ev.click_count == 2 {
                                    this.zoom(cx);
                                }
                            }),
                        )
                        .on_mouse_down(
                            MouseButton::Right,
                            cx.listener(move |this, _, _, cx| {
                                this.workspace.focus(id);
                                cx.notify();
                            }),
                        )
                        .child(
                            div()
                                .rounded_sm()
                                .px_1()
                                .bg(c(if active { ACCENT_BLUE } else { BG_ACTIVE }))
                                .child(badge),
                        )
                        .child(
                            div()
                                .id(("pane-title", id))
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_color(c(TEXT_SECONDARY))
                                .child(caption)
                                .tooltip(move |window, cx| {
                                    gpui_component::tooltip::Tooltip::new(details.clone())
                                        .build(window, cx)
                                }),
                        )
                        .child(
                            tool(("pane-zoom", id), IconName::Maximize2, "最大化面板").on_click(
                                cx.listener(move |this, _, _, cx| {
                                    this.workspace.focus(id);
                                    this.zoom(cx);
                                }),
                            ),
                        )
                        .child(tool(("pane-close", id), IconName::X, "关闭面板").on_click(
                            cx.listener(move |this, _, w, cx| this.close_panes(vec![id], w, cx)),
                        )),
                )
            });
        if let Some(message) = problem {
            body = body.child(
                div()
                    .flex()
                    .flex_shrink_0()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .py_1()
                    .bg(c(BG_PANEL))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_color(c(ACCENT_AMBER))
                            .child(message),
                    )
                    .child(
                        Button::new(("restart-terminal", id))
                            .xsmall()
                            .secondary()
                            .label(if host.is_some() {
                                "重新连接"
                            } else {
                                "重新启动"
                            })
                            .on_click(cx.listener(move |this, _, w, cx| {
                                this.workspace.restart(id, &this.settings);
                                this.workspace.focus(id);
                                this.focus_grid(w, cx);
                            })),
                    ),
            );
        }
        let selection_bubble = if active
            && self.dialog.is_none()
            && !self.searching
            && !self.selecting
            && let Ok(term) = &pane.terminal
            && let Some(((col, top, bottom), line_count)) = term.selection_bubble_info()
            && let Some(geometry) = self.bounds.get(&id)
            && let Some((pill_x, pill_y)) = geometry.selection_bubble_position(col, top, bottom)
        {
            Some((pill_x, pill_y, line_count))
        } else {
            None
        };
        let surface = div()
            .id(("terminal-screen", id))
            .relative()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .w_full()
            .overflow_hidden()
            .bg(c(crate::theme::TERMINAL_BG))
            .text_color(c(crate::theme::TERMINAL_FG))
            .cursor_text()
            .pl(px(SURFACE_PAD_LEFT))
            .pr(px(SURFACE_PAD_RIGHT))
            .py(px(SURFACE_PAD_Y))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, ev: &MouseDownEvent, w, cx| {
                    this.workspace.focus(id);
                    this.focus_grid(w, cx);
                    if let (Some(term), Some(geometry)) =
                        (this.workspace.terminal(), this.bounds.get(&id))
                    {
                        let (x, y, right) = geometry.cell(ev.position);
                        if (ev.modifiers.control || ev.modifiers.platform)
                            && let Some(link) = term.link(x, y)
                        {
                            cx.open_url(&link);
                        } else if ev.modifiers.shift || !term.mouse(x, y, 0, false) {
                            this.selecting = true;
                            term.select(x, y, right, ev.click_count);
                        }
                    }
                    cx.stop_propagation();
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, _, _, cx| {
                    this.workspace.focus(id);
                    cx.notify();
                }),
            )
            .on_mouse_move(cx.listener(move |this, ev: &MouseMoveEvent, _, cx| {
                if ev.pressed_button == Some(MouseButton::Left)
                    && this.drag.is_none()
                    && this.workspace.active_id() == Some(id)
                    && let (Some(term), Some(geometry)) =
                        (this.workspace.terminal(), this.bounds.get(&id))
                {
                    let (x, y, right) = geometry.cell(ev.position);
                    if ev.modifiers.shift || !term.mouse(x, y, 32, false) {
                        term.select(x, y, right, 0);
                    }
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(move |this, ev: &MouseUpEvent, _, cx| {
                    this.selecting = false;
                    if this.workspace.active_id() == Some(id)
                        && let (Some(term), Some(geometry)) =
                            (this.workspace.terminal(), this.bounds.get(&id))
                    {
                        let (x, y, _) = geometry.cell(ev.position);
                        if !ev.modifiers.shift {
                            term.mouse(x, y, 0, true);
                        }
                        if this.settings.copy_on_select {
                            this.copy(cx);
                        }
                        cx.notify();
                    }
                }),
            )
            .on_scroll(cx.listener(move |this, ev: &ScrollEvent, _, cx| {
                let delta = f32::from(ev.delta.pixel_delta(px(40.)).y);
                if delta == 0. {
                    return;
                }
                if ev.modifiers.control || ev.modifiers.platform {
                    this.set_zoom(if delta > 0. { 1 } else { -1 }, cx);
                } else if let (Some(pane), Some(geometry)) =
                    (this.workspace.panes.get(&id), this.bounds.get(&id))
                    && let Ok(term) = &pane.terminal
                {
                    let (x, y, _) = geometry.cell(ev.position);
                    if ev.modifiers.shift
                        || !term.mouse(x, y, if delta > 0. { 64 } else { 65 }, false)
                    {
                        term.scroll(
                            (delta.signum()
                                * (delta.abs() / geometry.height).round().clamp(1., 60.))
                                as i32,
                        );
                    }
                }
                cx.stop_propagation();
                cx.notify();
            }))
            .on_drop(cx.listener(move |this, files: &ExternalPaths, w, cx| {
                this.workspace.focus(id);
                let Target::Shell(shell) = &this.workspace.panes[&id].launch.target else {
                    this.notice = Some("远程终端无法访问拖入的本地文件".into());
                    cx.notify();
                    return;
                };
                let paths = files
                    .paths()
                    .iter()
                    .map(|p| shell.dropped_path(p))
                    .collect::<Vec<_>>();
                this.insert_text(paths.join(" "), w, cx);
            }))
            .child(
                canvas(
                    |_, _, _| {},
                    move |bounds, _, window, cx| {
                        let width = f32::from(
                            window
                                .text_system()
                                .ch_advance(window.text_system().resolve_font(&font), font_size)
                                .unwrap_or(px(8.)),
                        )
                        .max(4.);
                        let height = (f32::from(font_size) * 1.42).round();
                        let viewport = Size {
                            cols: (f32::from(bounds.size.width) / width)
                                .floor()
                                .clamp(2., 1024.) as u16,
                            rows: (f32::from(bounds.size.height) / height)
                                .floor()
                                .clamp(1., 512.) as u16,
                            cell_width: width.round() as u16,
                            cell_height: height as u16,
                        };
                        let geometry = Geometry {
                            bounds,
                            width,
                            height,
                        };
                        let state = view.read(cx);
                        let focused =
                            active && state.focus.is_focused(window) && state.dialog.is_none();
                        if focused {
                            window.handle_input(
                                &state.focus,
                                ElementInputHandler::new(bounds, view.clone()),
                                cx,
                            );
                        }
                        let Some(term) = state
                            .workspace
                            .panes
                            .get(&id)
                            .and_then(|p| p.terminal.as_ref().ok())
                        else {
                            return;
                        };
                        let dragging = state.drag.is_some()
                            || state.files.resize.is_some()
                            || state
                                .external_resizing
                                .load(std::sync::atomic::Ordering::Relaxed);
                        if let Err(error) = term.resize_coalesced(viewport, dragging) {
                            view.update(cx, |this, _| this.notice = Some(error.to_string()));
                            return;
                        }
                        let frame = term.frame();
                        // Keep decorations outside the PTY grid and its selection coordinates.
                        for command in &frame.commands {
                            let color = if command.exit_code == 0 {
                                ACCENT_GREEN
                            } else {
                                ACCENT_RED
                            };
                            let dot = Bounds::new(
                                point(
                                    bounds.left() - px(11.),
                                    bounds.top() + px((command.row as f32 + 0.5) * height - 3.),
                                ),
                                size(px(6.), px(6.)),
                            );
                            window.paint_quad(fill(dot, c(color)).corner_radii(px(3.)));
                        }
                        let marked = if focused {
                            state.marked.clone()
                        } else {
                            String::new()
                        };
                        // Allow a small right-side margin inside `SURFACE_PAD_RIGHT` so
                        // Nerd Font / italic glyphs on the last column are never sliced in half.
                        let mask_bounds = Bounds::new(
                            bounds.origin,
                            size(
                                bounds.size.width + px(SURFACE_PAD_RIGHT),
                                bounds.size.height,
                            ),
                        );
                        let cursor =
                            window.with_content_mask(Some(ContentMask { bounds: mask_bounds }), |w| {
                                geometry.paint(frame, (font, font_size), focused, &marked, w, cx)
                            });
                        view.update(cx, |this, _| {
                            this.bounds.insert(id, geometry);
                            if active {
                                this.cursor = cursor;
                            }
                        });
                    },
                )
                .size_full(),
            )
            // Floating selection bubble anchored directly at the selected terminal text (same UX as Code).
            .when_some(selection_bubble, |d, (pill_x, pill_y, line_count)| {
                d.child(self.render_selection_quote_popover(id, pill_x, pill_y, line_count, cx))
            });
        // Attach the context menu on the entire pane (`body`, covering both pane header and
        // terminal screen) and explicitly bind `id` on every action so right-clicking any
        // split pane (even unfocused) always acts on that exact pane.
        body.child(surface)
            .context_menu(move |menu, _, _| {
                menu.item(
                    menu_item(&weak, "引用到 AI 对话   Ctrl+Shift+L", move |this, _, cx| {
                        this.workspace.focus(id);
                        this.trigger_quote_selection_to_ai(cx);
                    })
                    .icon(IconName::Sparkles),
                )
                .separator()
                .item(menu_item(
                    &weak,
                    "复制      Ctrl+Shift+C",
                    move |this, _, cx| {
                        this.workspace.focus(id);
                        this.copy(cx);
                    },
                ))
                .item(menu_item(
                    &weak,
                    "粘贴      Ctrl+Shift+V",
                    move |this, w, cx| {
                        this.workspace.focus(id);
                        this.paste_clipboard(w, cx);
                    },
                ))
                .separator()
                .item(menu_item(
                    &weak,
                    "搜索输出   Ctrl+Shift+F",
                    move |this, w, cx| {
                        this.workspace.focus(id);
                        this.open_search(w, cx);
                    },
                ))
                .item(menu_item(
                    &weak,
                    "左右分屏   Ctrl+Shift+D",
                    move |this, w, cx| {
                        this.workspace.focus(id);
                        this.duplicate(Some(Axis::Horizontal), w, cx);
                    },
                ))
                .item(menu_item(
                    &weak,
                    "上下分屏   Ctrl+Shift+E",
                    move |this, w, cx| {
                        this.workspace.focus(id);
                        this.duplicate(Some(Axis::Vertical), w, cx);
                    },
                ))
                .item(menu_item(&weak, "关闭面板", move |this, w, cx| {
                    this.close_panes(vec![id], w, cx)
                }))
            })
            .into_any_element()
    }
}

impl Geometry {
    fn paint(
        &self,
        frame: Frame,
        (base, font_size): (Font, Pixels),
        focused: bool,
        marked: &str,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Bounds<Pixels>> {
        #[derive(Hash, PartialEq, Eq)]
        enum GlyphKey {
            Single(char),
            Multi(String),
        }

        let mut cursor = None;
        let line_height = px(self.height);
        let default_bg = crate::theme::TERMINAL_BG;

        // Pass 1: Coalesce contiguous same-row, same-background cells into horizontal quads
        // so colored bars, selections, and full-screen TUI apps emit far fewer GPU quads.
        let mut active_bg_span: Option<(usize, usize, usize, u32)> = None; // (row, start_col, end_col, bg)
        let flush_bg_span = |span: Option<(usize, usize, usize, u32)>, window: &mut Window| {
            if let Some((row, start_col, end_col, bg)) = span {
                let origin = self.bounds.origin
                    + point(
                        px(start_col as f32 * self.width),
                        px(row as f32 * self.height),
                    );
                let width = px((end_col - start_col) as f32 * self.width);
                window.paint_quad(fill(Bounds::new(origin, size(width, line_height)), c(bg)));
            }
        };

        for cell in &frame.cells {
            let mut foreground = color(cell.fg);
            let mut background = color(cell.bg);
            if cell.flags.contains(Flags::INVERSE) {
                std::mem::swap(&mut foreground, &mut background);
            }
            if cell.selected {
                background = TERMINAL_SELECTION;
            }
            if cell.cursor.is_some() && focused && cell.cursor == Some(CursorShape::Block) {
                background = crate::theme::TERMINAL_FG;
            }
            if background == default_bg {
                continue;
            }
            let span_cols = if cell.flags.contains(Flags::WIDE_CHAR) {
                2
            } else {
                1
            };
            match active_bg_span {
                Some((row, start_col, end_col, bg))
                    if row == cell.row && end_col == cell.col && bg == background =>
                {
                    active_bg_span = Some((row, start_col, cell.col + span_cols, bg));
                }
                other => {
                    flush_bg_span(other, window);
                    active_bg_span = Some((cell.row, cell.col, cell.col + span_cols, background));
                }
            }
        }
        flush_bg_span(active_bg_span, window);

        // Pass 2: Cursor carets, underlines/strikeouts, and shaped glyph runs (zero heap String
        // allocation on single-char cache hits).
        let mut glyphs: HashMap<(GlyphKey, u32, u16), gpui::ShapedLine> = HashMap::new();
        for cell in frame.cells {
            let origin = self.bounds.origin
                + point(
                    px(cell.col as f32 * self.width),
                    px(cell.row as f32 * self.height),
                );
            let width = px(if cell.flags.contains(Flags::WIDE_CHAR) {
                self.width * 2.
            } else {
                self.width
            });
            let rect = Bounds::new(origin, size(width, line_height));
            let mut foreground = color(cell.fg);
            let mut background = color(cell.bg);
            if cell.flags.contains(Flags::INVERSE) {
                std::mem::swap(&mut foreground, &mut background);
            }
            if cell.cursor.is_some() {
                cursor = Some(rect);
                if focused && cell.cursor == Some(CursorShape::Block) {
                    foreground = crate::theme::TERMINAL_BG;
                }
            }
            if let Some(shape) = cell.cursor
                && (!focused || shape != CursorShape::Block)
            {
                let caret = if shape == CursorShape::Beam && focused {
                    Bounds::new(origin, size(px(2.), line_height))
                } else {
                    Bounds::new(point(origin.x, rect.bottom() - px(2.)), size(width, px(2.)))
                };
                window.paint_quad(fill(
                    caret,
                    c(if focused {
                        crate::theme::TERMINAL_FG
                    } else {
                        crate::theme::TERMINAL_MUTED
                    }),
                ));
            }
            if cell
                .flags
                .intersects(Flags::ALL_UNDERLINES | Flags::STRIKEOUT)
            {
                let y = if cell.flags.contains(Flags::STRIKEOUT) {
                    rect.center().y
                } else {
                    rect.bottom() - px(2.)
                };
                window.paint_quad(fill(
                    Bounds::new(point(origin.x, y), size(width, px(1.))),
                    c(foreground),
                ));
            }

            let glyph_key = if cell.cursor.is_some() && !marked.is_empty() {
                let text = marked.replace(['\r', '\n'], "");
                if text.is_empty() || text == " " {
                    continue;
                }
                GlyphKey::Multi(text)
            } else if cell.zerowidth.is_none() {
                if cell.c == ' ' {
                    continue;
                }
                GlyphKey::Single(cell.c)
            } else {
                let mut text = String::new();
                cell.push_text_to(&mut text);
                if text == " " || text.is_empty() {
                    continue;
                }
                GlyphKey::Multi(text)
            };

            let style = cell.flags & (Flags::BOLD_ITALIC | Flags::DIM);
            let line = glyphs
                .entry((glyph_key, foreground, style.bits()))
                .or_insert_with_key(|(key, _, _)| {
                    let mut single_buf = [0u8; 4];
                    let text_str: &str = match key {
                        GlyphKey::Single(ch) => ch.encode_utf8(&mut single_buf),
                        GlyphKey::Multi(s) => s.as_str(),
                    };
                    // DirectWrite's `generate_font_fallbacks` only inspects system-installed fonts
                    // and ignores in-memory fonts registered via `add_fonts`. Route Nerd Font
                    // Private-Use glyphs directly to our bundled `Symbols Nerd Font Mono` face so
                    // Starship / Powerlevel10k / Oh-My-Posh prompts render cleanly on Windows.
                    let is_symbol = is_nerd_font_symbol(text_str);
                    let font = if is_symbol {
                        gpui::font(super::settings::SYMBOL_FONT)
                    } else {
                        let mut font = base.clone();
                        if style.contains(Flags::BOLD) {
                            font.weight = FontWeight::BOLD;
                        }
                        if style.contains(Flags::ITALIC) {
                            font.style = FontStyle::Italic;
                        }
                        font
                    };
                    let color = if style.contains(Flags::DIM) {
                        c(foreground).opacity(0.65)
                    } else {
                        c(foreground)
                    };
                    let run = TextRun {
                        len: text_str.len(),
                        font,
                        color,
                        background_color: None,
                        underline: None,
                        strikethrough: None,
                    };
                    let shaped_size = if is_symbol {
                        px((f32::from(font_size) * 0.88).max(9.0))
                    } else {
                        font_size
                    };
                    window.text_system().shape_line(
                        SharedString::from(text_str.to_owned()),
                        shaped_size,
                        &[run],
                        None,
                    )
                });
            let _ = line.paint(origin, line_height, TextAlign::Left, None, window, cx);
        }
        if frame.history > 0 && frame.offset > 0 {
            let height = f32::from(self.bounds.size.height);
            let thumb = (height * height / (height + frame.history as f32 * self.height)).max(16.);
            let top = (height - thumb) * (1. - frame.offset as f32 / frame.history as f32);
            window.paint_quad(fill(
                Bounds::new(
                    point(self.bounds.right() - px(3.), self.bounds.top() + px(top)),
                    size(px(3.), px(thumb)),
                ),
                c(crate::theme::TERMINAL_MUTED),
            ));
        }
        cursor
    }
}

fn is_nerd_font_symbol(text: &str) -> bool {
    text.chars().next().is_some_and(|ch| {
        matches!(
            ch as u32,
            0xE000..=0xF8FF | 0xF0000..=0xFFFFF | 0x23FB..=0x23FE | 0x2B58
        )
    })
}

fn color(color: Color) -> u32 {
    match color {
        Color::Spec(rgb) => u32::from_be_bytes([0, rgb.r, rgb.g, rgb.b]),
        Color::Named(NamedColor::Background) => crate::theme::TERMINAL_BG,
        Color::Named(name) => TERMINAL_ANSI
            .get(name as usize)
            .copied()
            .unwrap_or(crate::theme::TERMINAL_FG),
        Color::Indexed(index @ 0..=15) => TERMINAL_ANSI[index as usize],
        Color::Indexed(index @ 16..=231) => {
            let idx = index - 16;
            let level = |n: u8| if n == 0 { 0 } else { 55 + 40 * n };
            u32::from_be_bytes([0, level(idx / 36), level((idx / 6) % 6), level(idx % 6)])
        }
        Color::Indexed(index) => u32::from(8 + (index - 232) * 10) * 0x010101,
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Axis, Bounds, Geometry, SURFACE_PAD_LEFT, SURFACE_PAD_RIGHT,
        compute_selection_bubble_position, point, px, size,
    };

    #[test]
    fn selection_bubble_anchors_above_selection_and_flips_below_near_top_edge() {
        // Middle of terminal (row 5, col 4): places directly above row 5.
        let (x_mid, y_mid) =
            compute_selection_bubble_position(4, 5, 6, 8.0, 20.0, 800.0, 400.0).unwrap();
        assert_eq!(x_mid, SURFACE_PAD_LEFT + 32.0);
        // sel_top = 8 + 5*20 = 108; y = 108 - 28 - 6 = 74.
        assert_eq!(y_mid, 74.0);

        // Top row (row 0): not enough room above -> flips right below row 0.
        let (_, y_top) =
            compute_selection_bubble_position(2, 0, 0, 8.0, 20.0, 800.0, 400.0).unwrap();
        // sel_bottom = 8 + 20 = 28; y = 28 + 6 = 34.
        assert_eq!(y_top, 34.0);

        // Near right edge: clamps cleanly inside surface width.
        let (x_right, _) =
            compute_selection_bubble_position(95, 5, 5, 8.0, 20.0, 800.0, 400.0).unwrap();
        assert_eq!(x_right, 800.0 + SURFACE_PAD_LEFT + SURFACE_PAD_RIGHT - 132.0 - 10.0);
    }

    #[test]
    fn projected_size_halves_relevant_dimension_for_splits() {
        let geom = Geometry {
            bounds: Bounds::new(point(px(0.), px(0.)), size(px(804.), px(432.))),
            width: 8.0,
            height: 20.0,
        };
        let full = geom.projected_size(None);
        assert_eq!((full.cols, full.rows), (100, 21));

        let horiz = geom.projected_size(Some(Axis::Horizontal));
        assert_eq!((horiz.cols, horiz.rows), (50, 21));

        let vert = geom.projected_size(Some(Axis::Vertical));
        assert_eq!((vert.cols, vert.rows), (100, 10));
    }
}
