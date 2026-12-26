use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use aio_platform::sys_metrics::{LocalDiskUsage, LocalMachineMetrics, LocalMetricsSampler};
use gpui::{
    Context, FontWeight, InteractiveElement, IntoElement, MouseButton, ParentElement, Styled,
    Window, div, prelude::FluentBuilder as _, px,
};

use crate::app_view::AioApp;
use crate::charts::{
    SparklineConfig, area_sparkline, format_bytes_binary, format_rate_bytes, format_uptime_cn,
    linear_bar,
};
use crate::theme::{
    ACCENT_AMBER, ACCENT_BLUE, ACCENT_GREEN, ACCENT_RED, BG_ACTIVE, BG_CANVAS, BG_HOVER, BG_INPUT,
    BG_PANEL, BORDER_STRONG, BORDER_SUBTLE, IconName, RADIUS_LG, TEXT_MUTED, TEXT_PRIMARY,
    TEXT_SECONDARY, TITLEBAR_HEIGHT, c, icon, is_light_theme, text_caption, text_micro,
    text_subtitle, text_ui,
};
use crate::ui::{icon_badge_box, popover_shadow, subtle_chip, surface_card};

const CPU_HISTORY_CAP: usize = 30;
const INITIAL_DELTA_DELAY_MS: u64 = 250;
const POLL_INTERVAL_MS: u64 = 1500;

#[derive(Default)]
pub struct MachineLoadPopoverState {
    open: bool,
    generation: u64,
    metrics: Option<LocalMachineMetrics>,
    cpu_history: VecDeque<f32>,
}

impl MachineLoadPopoverState {
    pub fn is_open(&self) -> bool {
        self.open
    }

    fn push_sample(&mut self, snap: LocalMachineMetrics, record_cpu: bool) {
        if record_cpu {
            if self.cpu_history.len() >= CPU_HISTORY_CAP {
                self.cpu_history.pop_front();
            }
            self.cpu_history.push_back(snap.cpu_usage_pct);
        }
        self.metrics = Some(snap);
    }
}

impl AioApp {
    pub fn toggle_machine_load_popover(&mut self, cx: &mut Context<Self>) {
        if self.machine_popover.open {
            self.close_machine_load_popover(cx);
            return;
        }
        self.machine_popover.open = true;
        self.machine_popover.cpu_history.clear();
        self.machine_popover.generation = self.machine_popover.generation.wrapping_add(1);
        let generation = self.machine_popover.generation;
        self.spawn_machine_load_poller(generation, cx);
        cx.notify();
    }

    pub fn close_machine_load_popover(&mut self, cx: &mut Context<Self>) {
        if !self.machine_popover.open {
            return;
        }
        self.machine_popover.open = false;
        self.machine_popover.generation = self.machine_popover.generation.wrapping_add(1);
        cx.notify();
    }

    fn spawn_machine_load_poller(&self, generation: u64, cx: &mut Context<Self>) {
        let runtime = self.service.runtime().clone();
        cx.spawn(async move |this, cx| {
            let sampler = match runtime
                .spawn_blocking(|| Arc::new(Mutex::new(LocalMetricsSampler::new())))
                .await
            {
                Ok(s) => s,
                Err(_) => return,
            };

            // Step 1: Immediate baseline sample so hostname/OS/RAM/disks appear right away.
            let sampler_init = sampler.clone();
            if let Ok(first) = runtime
                .spawn_blocking(move || {
                    sampler_init
                        .lock()
                        .ok()
                        .map(|mut s| s.sample())
                })
                .await
                && let Some(snap) = first
            {
                let alive = this
                    .update(cx, |this, cx| {
                        if !this.machine_popover.open
                            || this.machine_popover.generation != generation
                        {
                            return false;
                        }
                        this.machine_popover.push_sample(snap, false);
                        cx.notify();
                        true
                    })
                    .unwrap_or(false);
                if !alive {
                    return;
                }
            }

            // Step 2: Short delta wait (~250ms) so live CPU % and Network RX/TX populate promptly,
            // then continue polling every 1.5s until the popover closes.
            let mut next_delay = Duration::from_millis(INITIAL_DELTA_DELAY_MS);
            loop {
                cx.background_executor().timer(next_delay).await;
                next_delay = Duration::from_millis(POLL_INTERVAL_MS);

                let still_open = this
                    .update(cx, |this, _| {
                        this.machine_popover.open && this.machine_popover.generation == generation
                    })
                    .unwrap_or(false);
                if !still_open {
                    break;
                }

                let sampler_tick = sampler.clone();
                let Ok(Some(snap)) = runtime
                    .spawn_blocking(move || sampler_tick.lock().ok().map(|mut s| s.sample()))
                    .await
                else {
                    break;
                };

                let keep_going = this
                    .update(cx, |this, cx| {
                        if !this.machine_popover.open
                            || this.machine_popover.generation != generation
                        {
                            return false;
                        }
                        this.machine_popover.push_sample(snap, true);
                        cx.notify();
                        true
                    })
                    .unwrap_or(false);
                if !keep_going {
                    break;
                }
            }
        })
        .detach();
    }

    pub fn render_machine_load_popover(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let macos_traffic_light_pad = cfg!(target_os = "macos") && !window.is_fullscreen();
        let anchor_left = if macos_traffic_light_pad { 76.0 } else { 12.0 };
        let snap = self.machine_popover.metrics.as_ref();
        let cpu_history = &self.machine_popover.cpu_history;

        div()
            .id("machine-load-backdrop")
            .absolute()
            .inset_0()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.close_machine_load_popover(cx)),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, _, _, cx| this.close_machine_load_popover(cx)),
            )
            .child(
                div()
                    .id("machine-load-popover")
                    .absolute()
                    .top(px(TITLEBAR_HEIGHT + 4.0))
                    .left(px(anchor_left))
                    .w(px(380.0))
                    .rounded(px(RADIUS_LG))
                    .bg(c(BG_CANVAS))
                    .border_1()
                    .border_color(c(BORDER_STRONG))
                    .shadow(popover_shadow())
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                    .child(render_popover_header(snap))
                    .child(render_popover_body(snap, cpu_history)),
            )
    }
}

fn render_popover_header(snap: Option<&LocalMachineMetrics>) -> gpui::Div {
    let hostname = snap
        .map(|m| m.hostname.clone())
        .unwrap_or_else(|| "本机负载".to_owned());
    let subtitle = snap
        .map(|m| format!("{} · {} · {} 核", m.os_display, m.arch, m.cpu_cores))
        .unwrap_or_else(|| "正在采集本机系统信息…".to_owned());
    let uptime = snap.map(|m| format_uptime_cn(m.uptime_secs, false));

    div()
        .px_4()
        .py_3()
        .rounded_t(px(RADIUS_LG - 1.0))
        .bg(c(BG_PANEL))
        .border_b_1()
        .border_color(c(BORDER_SUBTLE))
        .flex()
        .items_center()
        .justify_between()
        .gap_2p5()
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .gap_2p5()
                .child(icon_badge_box(28.0, IconName::Server, 14.0, ACCENT_BLUE))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap_0p5()
                        .child(
                            div()
                                .text_size(text_ui())
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(c(TEXT_PRIMARY))
                                .truncate()
                                .child(hostname),
                        )
                        .child(
                            div()
                                .text_size(text_micro())
                                .text_color(c(TEXT_MUTED))
                                .truncate()
                                .child(subtitle),
                        ),
                ),
        )
        .when_some(uptime, |row, up| {
            row.child(
                subtle_chip()
                    .h(px(22.0))
                    .px_2()
                    .gap_1p5()
                    .text_size(text_micro())
                    .child(
                        div()
                            .size(px(5.5))
                            .rounded_full()
                            .bg(c(ACCENT_GREEN)),
                    )
                    .child(up),
            )
        })
}

fn render_popover_body(snap: Option<&LocalMachineMetrics>, cpu_history: &VecDeque<f32>) -> gpui::Div {
    let Some(m) = snap else {
        return div()
            .p_5()
            .flex()
            .items_center()
            .justify_center()
            .gap_2()
            .text_size(text_caption())
            .text_color(c(TEXT_MUTED))
            .child(icon(IconName::Activity, 14.0).text_color(c(ACCENT_BLUE)))
            .child("正在读取系统负载…");
    };

    div()
        .p_3p5()
        .flex()
        .flex_col()
        .gap_2p5()
        .child(
            // Row 1: CPU + Memory side-by-side cards
            div()
                .w_full()
                .flex()
                .items_stretch()
                .gap_2p5()
                .child(render_cpu_card(m, cpu_history))
                .child(render_memory_card(m)),
        )
        .child(render_network_card(m))
        .when(!m.disks.is_empty(), |col| {
            col.child(render_disks_card(&m.disks))
        })
}

fn render_cpu_card(m: &LocalMachineMetrics, history: &VecDeque<f32>) -> gpui::Div {
    let pct = m.cpu_usage_pct;
    let accent = usage_tone_color(f64::from(pct) / 100.0, ACCENT_BLUE);
    let sub_line = if let Some([l1, l5, l15]) = m.load_avg {
        format!("负载 {l1:.2} · {l5:.2} · {l15:.2}")
    } else {
        m.cpu_brand.clone()
    };

    surface_card()
        .flex_1()
        .min_w_0()
        .p_3()
        .gap_2()
        .child(
            div()
                .flex()
                .items_baseline()
                .justify_between()
                .gap_1()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1p5()
                        .child(icon(IconName::Cpu, 12.0).text_color(c(TEXT_MUTED)))
                        .child(
                            div()
                                .text_size(text_caption())
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(c(TEXT_SECONDARY))
                                .child("CPU"),
                        ),
                )
                .child(
                    div()
                        .font_family("JetBrains Mono")
                        .text_size(text_subtitle())
                        .font_weight(FontWeight::BOLD)
                        .text_color(c(accent))
                        .child(format!("{pct:.0}%")),
                ),
        )
        .child(render_cpu_sparkline(history, pct, accent))
        .child(
            div()
                .text_size(text_micro())
                .text_color(c(TEXT_MUTED))
                .truncate()
                .child(sub_line),
        )
}

fn render_cpu_sparkline(history: &VecDeque<f32>, current_pct: f32, accent: u32) -> gpui::Div {
    let points: Vec<f32> = if history.len() >= 2 {
        history.iter().copied().collect()
    } else {
        vec![current_pct, current_pct]
    };
    let chart = area_sparkline(
        points,
        SparklineConfig {
            y_max: 100.0,
            min_fraction: 0.02,
            stroke_width: 1.75,
            pad_top: 1.5,
            pad_bottom: 1.5,
            line_color: c(accent),
            fill_color: c(accent).opacity(if is_light_theme() { 0.14 } else { 0.18 }),
            midline_color: c(BORDER_SUBTLE),
            baseline_color: None,
        },
    );

    div()
        .w_full()
        .h(px(30.0))
        .rounded(px(4.0))
        .bg(c(BG_INPUT))
        .overflow_hidden()
        .child(chart)
}

fn render_memory_card(m: &LocalMachineMetrics) -> gpui::Div {
    let ratio = m.mem_used_ratio();
    let pct = ratio * 100.0;
    let accent = usage_tone_color(ratio, ACCENT_GREEN);
    let track_bg = if is_light_theme() { BG_HOVER } else { BG_ACTIVE };

    let sub_line = if m.swap_total_bytes > 0 && m.swap_used_bytes > 0 {
        format!(
            "{} / {} · Swap {}",
            format_bytes_binary(m.mem_used_bytes),
            format_bytes_binary(m.mem_total_bytes),
            format_bytes_binary(m.swap_used_bytes)
        )
    } else {
        format!(
            "{} / {}",
            format_bytes_binary(m.mem_used_bytes),
            format_bytes_binary(m.mem_total_bytes)
        )
    };

    surface_card()
        .flex_1()
        .min_w_0()
        .p_3()
        .justify_between()
        .gap_2()
        .child(
            div()
                .flex()
                .items_baseline()
                .justify_between()
                .gap_1()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1p5()
                        .child(icon(IconName::Gauge, 12.0).text_color(c(TEXT_MUTED)))
                        .child(
                            div()
                                .text_size(text_caption())
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(c(TEXT_SECONDARY))
                                .child("内存"),
                        ),
                )
                .child(
                    div()
                        .font_family("JetBrains Mono")
                        .text_size(text_subtitle())
                        .font_weight(FontWeight::BOLD)
                        .text_color(c(accent))
                        .child(format!("{pct:.0}%")),
                ),
        )
        .child(
            div()
                .w_full()
                .h(px(30.0))
                .flex()
                .flex_col()
                .justify_center()
                .gap_1p5()
                .child(linear_bar(ratio as f32, 6.0, c(track_bg), c(accent)))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .text_size(text_micro())
                        .text_color(c(TEXT_MUTED))
                        .child(format!(
                            "可用 {}",
                            format_bytes_binary(m.mem_total_bytes.saturating_sub(m.mem_used_bytes))
                        ))
                        .child(format!("共 {}", format_bytes_binary(m.mem_total_bytes))),
                ),
        )
        .child(
            div()
                .text_size(text_micro())
                .text_color(c(TEXT_MUTED))
                .truncate()
                .child(sub_line),
        )
}

fn render_network_card(m: &LocalMachineMetrics) -> gpui::Div {
    surface_card()
        .w_full()
        .px_3()
        .py_2p5()
        .flex_row()
        .items_center()
        .justify_between()
        .gap_3()
        .child(
            div()
                .flex()
                .items_center()
                .gap_1p5()
                .child(icon(IconName::Activity, 12.0).text_color(c(TEXT_MUTED)))
                .child(
                    div()
                        .text_size(text_caption())
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(c(TEXT_SECONDARY))
                        .child("网络吞吐"),
                ),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap_3()
                .font_family("JetBrains Mono")
                .text_size(text_micro())
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .child(div().text_color(c(ACCENT_GREEN)).child("↓"))
                        .child(
                            div()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(c(TEXT_PRIMARY))
                                .child(format_rate_bytes(m.net_rx_bytes_per_sec)),
                        ),
                )
                .child(div().w_px().h(px(10.0)).bg(c(BORDER_SUBTLE)))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .child(div().text_color(c(ACCENT_BLUE)).child("↑"))
                        .child(
                            div()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(c(TEXT_PRIMARY))
                                .child(format_rate_bytes(m.net_tx_bytes_per_sec)),
                        ),
                ),
        )
}

fn render_disks_card(disks: &[LocalDiskUsage]) -> gpui::Div {
    let track_bg = if is_light_theme() { BG_HOVER } else { BG_ACTIVE };

    surface_card()
        .w_full()
        .p_3()
        .gap_2()
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1p5()
                        .child(icon(IconName::Database, 12.0).text_color(c(TEXT_MUTED)))
                        .child(
                            div()
                                .text_size(text_caption())
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(c(TEXT_SECONDARY))
                                .child("磁盘存储"),
                        ),
                )
                .child(
                    div()
                        .text_size(text_micro())
                        .text_color(c(TEXT_MUTED))
                        .child(format!("{} 个卷", disks.len())),
                ),
        )
        .children(disks.iter().map(|d| {
            let ratio = d.used_ratio();
            let pct = ratio * 100.0;
            let bar_col = usage_tone_color(ratio, ACCENT_BLUE);
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .text_size(text_micro())
                        .child(
                            div()
                                .min_w_0()
                                .flex()
                                .items_center()
                                .gap_1p5()
                                .child(
                                    div()
                                        .font_family("JetBrains Mono")
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(c(TEXT_PRIMARY))
                                        .truncate()
                                        .child(d.mount.clone()),
                                )
                                .when(!d.fs_type.is_empty(), |row| {
                                    row.child(
                                        div()
                                            .text_size(text_micro())
                                            .text_color(c(TEXT_MUTED))
                                            .child(d.fs_type.clone()),
                                    )
                                }),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .flex()
                                .items_center()
                                .gap_1p5()
                                .font_family("JetBrains Mono")
                                .child(
                                    div()
                                        .text_color(c(TEXT_MUTED))
                                        .child(format!(
                                            "{} / {}",
                                            format_bytes_binary(d.used_bytes),
                                            format_bytes_binary(d.total_bytes)
                                        )),
                                )
                                .child(
                                    div()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(c(if ratio >= 0.85 {
                                            bar_col
                                        } else {
                                            TEXT_SECONDARY
                                        }))
                                        .child(format!("{pct:.0}%")),
                                ),
                        ),
                )
                .child(linear_bar(ratio as f32, 4.0, c(track_bg), c(bar_col)))
        }))
}

fn usage_tone_color(ratio: f64, base: u32) -> u32 {
    if ratio >= 0.85 {
        ACCENT_RED
    } else if ratio >= 0.65 {
        ACCENT_AMBER
    } else {
        base
    }
}
