use std::{cell::Cell as Measure, rc::Rc};

use super::controls::{menu_item, tool};
use super::*;
use aio_terminal::{Color, CursorShape, Flags, Frame, NamedColor, Size};

#[derive(Clone, Copy)]
pub(super) struct Geometry {
    pub bounds: Bounds<Pixels>,
    width: f32,
    height: f32,
}

impl Geometry {
    fn cell(&self, position: Point<Pixels>) -> (usize, usize, bool) {
        let x = f32::from(position.x - self.bounds.left()) / self.width;
        let y = f32::from(position.y - self.bounds.top()) / self.height;
        (x as usize, y as usize, x.fract() > 0.5)
    }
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
        let surface = div()
            .id(("terminal-screen", id))
            .flex_1()
            .min_h_0()
            .min_w_0()
            .w_full()
            .overflow_hidden()
            .bg(c(crate::theme::TERMINAL_BG))
            .text_color(c(crate::theme::TERMINAL_FG))
            .cursor_text()
            .pl(px(22.))
            .pr(px(10.))
            .py(px(8.))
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
                if ev.modifiers.control {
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
                        if let Err(error) = term.resize(viewport) {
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
                                    bounds.left() - px(14.),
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
                        let cursor = window.with_content_mask(Some(ContentMask { bounds }), |w| {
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
            .context_menu(move |menu, _, _| {
                menu.item(
                    menu_item(&weak, "让 AI 排查选中内容", |this, _, cx| {
                        this.trigger_ai_for_selection(true, cx);
                    })
                    .icon(IconName::Sparkles),
                )
                .item(menu_item(
                    &weak,
                    "引用到 AI 对话   Ctrl+L",
                    |this, _, cx| this.trigger_ai_for_selection(false, cx),
                ))
                .separator()
                .item(menu_item(
                    &weak,
                    "复制      Ctrl+Shift+C",
                    |this, _, cx| this.copy(cx),
                ))
                .item(menu_item(
                    &weak,
                    "粘贴      Ctrl+Shift+V",
                    |this, w, cx| this.paste_clipboard(w, cx),
                ))
                .separator()
                .item(menu_item(&weak, "搜索输出", |this, w, cx| {
                    this.open_search(w, cx)
                }))
                .item(menu_item(&weak, "左右分屏", |this, w, cx| {
                    this.duplicate(Some(Axis::Horizontal), w, cx)
                }))
                .item(menu_item(&weak, "上下分屏", |this, w, cx| {
                    this.duplicate(Some(Axis::Vertical), w, cx)
                }))
                .item(menu_item(&weak, "关闭面板", move |this, w, cx| {
                    this.close_panes(vec![id], w, cx)
                }))
            });
        body.child(surface).into_any_element()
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
        let mut cursor = None;
        let line_height = px(self.height);
        let mut glyphs = HashMap::new();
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
            if cell.selected {
                background = TERMINAL_SELECTION;
            }
            if cell.cursor.is_some() {
                cursor = Some(rect);
                if focused && cell.cursor == Some(CursorShape::Block) {
                    foreground = crate::theme::TERMINAL_BG;
                    background = crate::theme::TERMINAL_FG;
                }
            }
            if background != crate::theme::TERMINAL_BG {
                window.paint_quad(fill(rect, c(background)));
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
            let mut text = cell.text;
            if cell.cursor.is_some() && !marked.is_empty() {
                text = marked.replace(['\r', '\n'], "");
            }
            if text == " " || text.is_empty() {
                continue;
            }
            let style = cell.flags & (Flags::BOLD_ITALIC | Flags::DIM);
            let line = glyphs
                .entry((text, foreground, style.bits()))
                .or_insert_with_key(|(text, _, _)| {
                    // DirectWrite's `generate_font_fallbacks` only inspects system-installed fonts
                    // and ignores in-memory fonts registered via `add_fonts`. Route Nerd Font
                    // Private-Use glyphs directly to our bundled `Symbols Nerd Font Mono` face so
                    // Starship / Powerlevel10k / Oh-My-Posh prompts render cleanly on Windows.
                    let font = if is_nerd_font_symbol(text) {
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
                        len: text.len(),
                        font,
                        color,
                        background_color: None,
                        underline: None,
                        strikethrough: None,
                    };
                    window
                        .text_system()
                        .shape_line(text.clone().into(), font_size, &[run], None)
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
