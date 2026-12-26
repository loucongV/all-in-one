//! Cohesive real-time host telemetry dashboard inside the Host Details right island
//! (Vibrancy Obsidian / Light Mist visual language):
//! - Compact host identity header (Name, OS / cores / RAM, Uptime)
//! - 2×2 KPI bento grid (CPU, Memory, Disk, Network RX/TX)
//! - Live CPU load trend sparkline chart
//! - Unified GPU (NVIDIA) / Huawei Ascend NPU visual matrix (thin-stroke compute ring + VRAM/HBM bar)
//! - Storage mounts card with read/write throughput
//! - Active top processes card with instant CPU / Memory switch

use super::*;
use crate::charts::{
    RingGaugeConfig, SparklineConfig, area_sparkline, format_kib_binary, format_mib_binary,
    format_mib_compact, format_rate_bytes, format_uptime_cn, linear_bar, ring_gauge,
};
use crate::ui::{BadgeTone, badge, segmented_item, segmented_track, surface_shadow};
use aio_platform::ssh::metrics::{
    AscendNpuMetrics, DiskMount, HostMetrics, NvidiaGpuMetrics, ProcessMetric,
};

impl HostsView {
    pub(super) fn render_metrics_dashboard(
        &self,
        h: &Host,
        panel_width: f32,
        cx: &mut Context<Self>,
    ) -> Div {
        let id = h.id;
        let state = self.metrics_for(h);
        let loading = state.is_some_and(|m| m.loading);
        let data = state.and_then(|m| m.data.as_ref());
        let history = state.map(|m| m.cpu_history.as_slice()).unwrap_or(&[]);
        let error = state.and_then(|m| m.error.as_deref());
        let can_collect = h.can_collect_metrics_silently();

        let mut root = column()
            .w_full()
            .gap_2p5()
            .child(render_identity_banner(h, data, loading));

        if let Some(err_msg) = error {
            root = root.child(
                div()
                    .w_full()
                    .rounded(px(RADIUS_MD))
                    .bg(c(ACCENT_AMBER_BG))
                    .border_1()
                    .border_color(c(ACCENT_AMBER_BORDER))
                    .px_3()
                    .py_2()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(crate::theme::text_caption())
                            .text_color(c(ACCENT_AMBER))
                            .child(err_msg.to_owned()),
                    )
                    .child(
                        compact_button("retry-host-metrics")
                            .h(px(24.))
                            .label("重试")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.refresh_host_metrics(id, cx);
                                this.sync_metrics_poll_for_selection(cx);
                            })),
                    ),
            );
        }

        match data {
            Some(metrics) => {
                root = root
                    .child(render_kpi_grid(metrics))
                    .child(render_cpu_trend_card(metrics, history));
                if !metrics.nvidia_gpus.is_empty() {
                    root = root.child(render_nvidia_card(&metrics.nvidia_gpus, panel_width));
                }
                if !metrics.ascend_npus.is_empty() {
                    root = root.child(render_ascend_card(&metrics.ascend_npus, panel_width));
                }
                if !metrics.disks.is_empty() {
                    root = root.child(render_storage_card(metrics));
                }
                if !metrics.top_cpu_processes.is_empty() || !metrics.top_mem_processes.is_empty() {
                    root = root.child(self.render_processes_card(metrics, cx));
                }
            }
            None if loading || (can_collect && error.is_none()) => {
                root = root.child(
                    dash_card().p_3().child(
                        row()
                            .gap_2()
                            .child(dot(ACCENT_BLUE))
                            .child(
                                div()
                                    .text_size(crate::theme::text_caption())
                                    .text_color(c(TEXT_SECONDARY))
                                    .child("正在采集主机实时指标…"),
                            ),
                    ),
                );
            }
            None if !can_collect && error.is_none() => {
                root = root.child(
                    dash_card().p_3().child(
                        div()
                            .text_size(crate::theme::text_caption())
                            .text_color(c(TEXT_MUTED))
                            .child("未保存登录密码，保存密码或改用免密私钥后自动采集实时指标。"),
                    ),
                );
            }
            None => {}
        }

        root
    }

    fn render_processes_card(&self, metrics: &HostMetrics, cx: &mut Context<Self>) -> Div {
        let sort = self.metrics_proc_sort;
        let list: &[ProcessMetric] = match sort {
            ProcessSort::Cpu => {
                if metrics.top_cpu_processes.is_empty() {
                    &metrics.top_mem_processes
                } else {
                    &metrics.top_cpu_processes
                }
            }
            ProcessSort::Memory => {
                if metrics.top_mem_processes.is_empty() {
                    &metrics.top_cpu_processes
                } else {
                    &metrics.top_mem_processes
                }
            }
        };

        let header = row()
            .w_full()
            .justify_between()
            .gap_2()
            .child(
                div()
                    .text_size(crate::theme::text_caption())
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(c(TEXT_PRIMARY))
                    .child("活跃进程"),
            )
            .child(
                segmented_track()
                    .child(
                        segmented_item("host-proc-sort-cpu", sort == ProcessSort::Cpu)
                            .h(px(20.))
                            .px_2()
                            .text_size(crate::theme::text_micro())
                            .child("CPU")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.metrics_proc_sort = ProcessSort::Cpu;
                                cx.notify();
                            })),
                    )
                    .child(
                        segmented_item("host-proc-sort-mem", sort == ProcessSort::Memory)
                            .h(px(20.))
                            .px_2()
                            .text_size(crate::theme::text_micro())
                            .child("内存")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.metrics_proc_sort = ProcessSort::Memory;
                                cx.notify();
                            })),
                    ),
            );

        dash_card()
            .p_3()
            .gap_2()
            .child(header)
            .children(list.iter().take(5).enumerate().map(|(i, p)| {
                row()
                    .w_full()
                    .justify_between()
                    .gap_2()
                    .when(i > 0, |d| {
                        d.pt_1p5().border_t_1().border_color(c(BORDER_SUBTLE))
                    })
                    .child(
                        column()
                            .flex_1()
                            .gap_0p5()
                            .child(
                                div()
                                    .text_size(crate::theme::text_caption())
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(c(TEXT_PRIMARY))
                                    .truncate()
                                    .child(p.name.clone()),
                            )
                            .child(
                                div()
                                    .font_family("JetBrains Mono")
                                    .text_size(crate::theme::text_micro())
                                    .text_color(c(TEXT_MUTED))
                                    .truncate()
                                    .child(format!("{} · {} · {}", p.pid, p.user, p.state)),
                            ),
                    )
                    .child(
                        column()
                            .items_end()
                            .flex_shrink_0()
                            .gap_0p5()
                            .child(
                                div()
                                    .font_family("JetBrains Mono")
                                    .text_size(crate::theme::text_caption())
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(c(if sort == ProcessSort::Cpu {
                                        TEXT_PRIMARY
                                    } else {
                                        TEXT_SECONDARY
                                    }))
                                    .child(format!("{:.1}%", p.cpu_percent)),
                            )
                            .child(
                                div()
                                    .font_family("JetBrains Mono")
                                    .text_size(crate::theme::text_micro())
                                    .text_color(c(if sort == ProcessSort::Memory {
                                        TEXT_PRIMARY
                                    } else {
                                        TEXT_MUTED
                                    }))
                                    .child(format_kib_binary(p.rss_kib)),
                            ),
                    )
            }))
    }
}

fn dash_card() -> Div {
    column()
        .w_full()
        .bg(c(BG_CARD))
        .rounded(px(RADIUS_MD + 2.))
        .border_1()
        .border_color(c(BORDER_SUBTLE))
        .shadow(surface_shadow())
        .flex_shrink_0()
}

fn render_identity_banner(h: &Host, data: Option<&HostMetrics>, loading: bool) -> Div {
    let mut sub_parts = Vec::new();
    if let Some(m) = data {
        if let Some(os) = &m.os_name {
            sub_parts.push(os.clone());
        }
        let mut hw = Vec::new();
        if let Some(cores) = m.cpu.as_ref().and_then(|c| c.cores) {
            hw.push(format!("{cores} 核"));
        }
        if let Some(mem) = &m.memory {
            hw.push(format_mib_binary(mem.total_mib));
        }
        if !hw.is_empty() {
            sub_parts.push(hw.join(" · "));
        }
    } else {
        if !h.user.is_empty() {
            sub_parts.push(format!("{}@:{}", h.user, h.port));
        } else {
            sub_parts.push(format!("端口 {}", h.port));
        }
        sub_parts.push(h.auth.label().into());
        sub_parts.push(filters::group_label(&h.group).to_owned());
    }

    let uptime_text = data
        .and_then(|m| m.uptime_secs)
        .map(|secs| format_uptime_cn(secs, true));

    let mut banner = column()
        .w_full()
        .px_1()
        .pt_0p5()
        .pb_1()
        .gap_1p5()
        .flex_shrink_0()
        .child(
            row()
                .w_full()
                .justify_between()
                .gap_2()
                .child(
                    row()
                        .min_w_0()
                        .flex_1()
                        .gap_2p5()
                        .child(
                            div()
                                .relative()
                                .w(px(32.))
                                .h(px(32.))
                                .flex_shrink_0()
                                .rounded(px(RADIUS_MD))
                                .bg(c(BG_CARD))
                                .border_1()
                                .border_color(c(BORDER_SUBTLE))
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(
                                    icon(IconName::Server, 15.)
                                        .text_color(c(TEXT_SECONDARY)),
                                )
                                .when(data.is_some(), |d| {
                                    d.child(
                                        div()
                                            .absolute()
                                            .right(px(-2.))
                                            .bottom(px(-2.))
                                            .w(px(8.))
                                            .h(px(8.))
                                            .rounded_full()
                                            .bg(c(ACCENT_GREEN))
                                            .border_1()
                                            .border_color(c(BG_PANEL)),
                                    )
                                }),
                        )
                        .child(
                            column()
                                .flex_1()
                                .gap_0p5()
                                .child(
                                    row()
                                        .min_w_0()
                                        .gap_1p5()
                                        .child(
                                            title(h.name.clone())
                                                .text_size(crate::theme::text_ui())
                                                .truncate(),
                                        )
                                        .when(h.name != h.address, |d| {
                                            d.child(
                                                div()
                                                    .flex_shrink_0()
                                                    .px_1p5()
                                                    .py(px(1.))
                                                    .rounded_sm()
                                                    .bg(c(BG_INPUT))
                                                    .border_1()
                                                    .border_color(c(BORDER_SUBTLE))
                                                    .font_family("JetBrains Mono")
                                                    .text_size(crate::theme::text_micro())
                                                    .text_color(c(TEXT_SECONDARY))
                                                    .child(h.address.clone()),
                                            )
                                        }),
                                )
                                .child(
                                    div()
                                        .text_size(crate::theme::text_micro())
                                        .text_color(c(TEXT_MUTED))
                                        .truncate()
                                        .child(sub_parts.join(" · ")),
                                ),
                        ),
                )
                .child(
                    column()
                        .items_end()
                        .flex_shrink_0()
                        .gap_0p5()
                        .when_some(uptime_text, |d, up| {
                            d.child(
                                div()
                                    .text_size(crate::theme::text_micro())
                                    .text_color(c(TEXT_MUTED))
                                    .child("运行时间"),
                            )
                            .child(
                                div()
                                    .font_family("JetBrains Mono")
                                    .text_size(crate::theme::text_caption())
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(c(TEXT_PRIMARY))
                                    .child(up),
                            )
                        })
                        .when(data.is_none() && loading, |d| {
                            d.child(badge("采集中…", BadgeTone::Blue))
                        }),
                ),
        );

    if !h.tags.is_empty() || !h.notes.is_empty() {
        banner = banner.child(
            row()
                .w_full()
                .flex_wrap()
                .gap_1()
                .children(h.tags.iter().map(|t| chip(t.clone())))
                .when(!h.notes.is_empty(), |d| {
                    d.child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(crate::theme::text_micro())
                            .text_color(c(TEXT_MUTED))
                            .child(h.notes.clone()),
                    )
                }),
        );
    }

    banner
}

fn render_kpi_grid(metrics: &HostMetrics) -> Div {
    let cpu_pct = metrics.cpu.as_ref().and_then(|c| c.usage_percent);
    let cpu_sub = {
        let mut parts = Vec::new();
        if let Some(cores) = metrics.cpu.as_ref().and_then(|c| c.cores) {
            parts.push(format!("{cores} 核"));
        }
        if let Some((l1, _, _)) = metrics.cpu.as_ref().and_then(|c| c.load_avg) {
            parts.push(format!("负载 {l1:.2}"));
        }
        if parts.is_empty() {
            "—".into()
        } else {
            parts.join(" · ")
        }
    };

    let mem_pct = metrics.memory.as_ref().map(|m| m.usage_percent());
    let mem_sub = metrics
        .memory
        .as_ref()
        .map(|m| {
            format!(
                "{} / {}",
                format_mib_binary(m.used_mib),
                format_mib_binary(m.total_mib)
            )
        })
        .unwrap_or_else(|| "—".into());

    let disk_pct = metrics.storage_percent();
    let disk_sub = metrics
        .storage_totals_kib()
        .map(|(u, t)| format!("{} / {}", format_kib_binary(u), format_kib_binary(t)))
        .unwrap_or_else(|| "—".into());

    let cpu_card = kpi_gauge_card(
        IconName::Cpu,
        "CPU",
        cpu_pct,
        cpu_pct.map(capacity_bar_color).unwrap_or(ACCENT_BLUE),
        cpu_sub,
    );
    let mem_card = kpi_gauge_card(
        IconName::Gauge,
        "内存",
        mem_pct,
        mem_pct.map(capacity_bar_color).unwrap_or(ACCENT_BLUE),
        mem_sub,
    );
    let disk_card = kpi_gauge_card(
        IconName::Database,
        "磁盘",
        disk_pct,
        disk_pct.map(capacity_bar_color).unwrap_or(ACCENT_BLUE),
        disk_sub,
    );

    let net_card = {
        let (rx_str, tx_str, sub_str) = match &metrics.network {
            Some(net) => (
                format!("↓ {}", format_rate_bytes(net.rx_bytes_per_sec)),
                format!("↑ {}", format_rate_bytes(net.tx_bytes_per_sec)),
                format!("{} 个活动网卡", net.active_interfaces),
            ),
            None => ("↓ —".into(), "↑ —".into(), "暂无网卡数据".into()),
        };
        dash_card()
            .flex_1()
            .min_w_0()
            .p_3()
            .gap_2()
            .child(
                row()
                    .gap_1p5()
                    .child(icon(IconName::Activity, 12.5).text_color(c(TEXT_MUTED)))
                    .child(
                        div()
                            .text_size(crate::theme::text_micro())
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(c(TEXT_SECONDARY))
                            .child("网络"),
                    ),
            )
            .child(
                row()
                    .w_full()
                    .justify_between()
                    .gap_1()
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .font_family("JetBrains Mono")
                            .text_size(crate::theme::text_micro())
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c(ACCENT_GREEN))
                            .child(rx_str),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .font_family("JetBrains Mono")
                            .text_size(crate::theme::text_micro())
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c(ACCENT_BLUE))
                            .child(tx_str),
                    ),
            )
            .child(
                div()
                    .text_size(crate::theme::text_micro())
                    .text_color(c(TEXT_MUTED))
                    .truncate()
                    .child(sub_str),
            )
    };

    column()
        .w_full()
        .gap_2()
        .child(div().w_full().flex().gap_2().child(cpu_card).child(mem_card))
        .child(div().w_full().flex().gap_2().child(disk_card).child(net_card))
}

fn kpi_gauge_card(
    sym: IconName,
    label: &'static str,
    pct: Option<f32>,
    bar_accent: u32,
    sub: String,
) -> Div {
    let pct_str = pct
        .map(|v| {
            if v >= 100.0 || (v - v.round()).abs() < 0.05 {
                format!("{:.0}%", v)
            } else {
                format!("{:.1}%", v)
            }
        })
        .unwrap_or_else(|| "—".into());
    let num_color = pct.map(capacity_text_color).unwrap_or(TEXT_PRIMARY);

    dash_card()
        .flex_1()
        .min_w_0()
        .p_3()
        .gap_2()
        .child(
            row()
                .w_full()
                .justify_between()
                .gap_1()
                .child(
                    row()
                        .min_w_0()
                        .gap_1p5()
                        .child(icon(sym, 12.5).text_color(c(TEXT_MUTED)))
                        .child(
                            div()
                                .text_size(crate::theme::text_micro())
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(c(TEXT_SECONDARY))
                                .truncate()
                                .child(label),
                        ),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .font_family("JetBrains Mono")
                        .text_size(crate::theme::text_caption())
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(c(num_color))
                        .child(pct_str),
                ),
        )
        .child(progress_bar(pct.unwrap_or(0.0), bar_accent))
        .child(
            div()
                .font_family("JetBrains Mono")
                .text_size(crate::theme::text_micro())
                .text_color(c(TEXT_MUTED))
                .truncate()
                .child(sub),
        )
}

fn render_cpu_trend_card(metrics: &HostMetrics, history: &[f32]) -> Div {
    let samples: Vec<f32> = if history.is_empty() {
        metrics
            .cpu
            .as_ref()
            .and_then(|c| c.usage_percent)
            .map(|v| vec![v])
            .unwrap_or_default()
    } else {
        history.to_vec()
    };

    let peak = samples.iter().copied().fold(0.0_f32, f32::max);
    let y_max = if peak <= 45.0 { 50.0_f32 } else { 100.0_f32 };

    let load_pills = metrics
        .cpu
        .as_ref()
        .and_then(|c| c.load_avg)
        .map(|(l1, l5, l15)| format!("1m {l1:.2} · 5m {l5:.2} · 15m {l15:.2}"));

    let chart = div()
        .w_full()
        .h(px(44.))
        .child(area_sparkline(
            samples,
            SparklineConfig {
                y_max,
                min_fraction: 0.0,
                stroke_width: 1.75,
                pad_top: 4.0,
                pad_bottom: 2.0,
                line_color: c(ACCENT_BLUE),
                fill_color: c(ACCENT_BLUE).opacity(0.13),
                midline_color: c(BORDER_SUBTLE).opacity(0.65),
                baseline_color: Some(c(BORDER_SUBTLE)),
            },
        ));

    dash_card()
        .p_3()
        .gap_2()
        .child(
            row()
                .w_full()
                .justify_between()
                .gap_2()
                .child(
                    row()
                        .gap_1p5()
                        .child(icon(IconName::Activity, 13.).text_color(c(TEXT_MUTED)))
                        .child(
                            div()
                                .text_size(crate::theme::text_caption())
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(c(TEXT_PRIMARY))
                                .child("CPU 负载趋势"),
                        ),
                )
                .child(
                    div()
                        .font_family("JetBrains Mono")
                        .text_size(crate::theme::text_micro())
                        .text_color(c(TEXT_MUTED))
                        .truncate()
                        .child(load_pills.unwrap_or_else(|| format!("上限 {:.0}%", y_max))),
                ),
        )
        .child(chart)
}

struct AccelCardItem {
    slot: String,
    model: String,
    short_model: String,
    util_pct: Option<f32>,
    mem_label: &'static str,
    mem_used_mib: Option<u64>,
    mem_total_mib: Option<u64>,
    mem_pct: Option<f32>,
    temp_c: Option<u32>,
    power_w: Option<f32>,
    healthy: bool,
    health_label: Option<String>,
}

fn render_nvidia_card(gpus: &[NvidiaGpuMetrics], panel_width: f32) -> Div {
    let items: Vec<AccelCardItem> = gpus
        .iter()
        .map(|gpu| {
            let short = gpu
                .name
                .strip_prefix("NVIDIA ")
                .unwrap_or(&gpu.name)
                .strip_prefix("GeForce ")
                .unwrap_or(gpu.name.strip_prefix("NVIDIA ").unwrap_or(&gpu.name))
                .to_owned();
            AccelCardItem {
                slot: format!("#{}", gpu.index),
                model: gpu.name.clone(),
                short_model: short,
                util_pct: gpu.utilization_percent,
                mem_label: "显存",
                mem_used_mib: gpu.memory_used_mib,
                mem_total_mib: gpu.memory_total_mib,
                mem_pct: gpu.memory_percent(),
                temp_c: gpu.temperature_c,
                power_w: gpu.power_draw_w,
                healthy: true,
                health_label: None,
            }
        })
        .collect();
    render_accelerator_matrix("nv-gpu", IconName::Zap, "GPU 显卡", &items, panel_width)
}

fn render_ascend_card(npus: &[AscendNpuMetrics], panel_width: f32) -> Div {
    let multi_chip = npus.iter().any(|n| n.chip_id > 0);
    let items: Vec<AccelCardItem> = npus
        .iter()
        .map(|npu| {
            let slot = if multi_chip {
                format!("#{}·C{}", npu.npu_id, npu.chip_id)
            } else {
                format!("#{}", npu.npu_id)
            };
            let full = if npu.name.to_ascii_lowercase().starts_with("ascend") {
                npu.name.clone()
            } else {
                format!("Ascend {}", npu.name)
            };
            AccelCardItem {
                slot,
                model: full,
                short_model: npu.name.clone(),
                util_pct: npu.aicore_percent,
                mem_label: npu.memory_kind.label(),
                mem_used_mib: npu.memory_used_mib,
                mem_total_mib: npu.memory_total_mib,
                mem_pct: npu.memory_percent(),
                temp_c: npu.temperature_c,
                power_w: npu.power_w,
                healthy: npu.is_healthy(),
                health_label: (!npu.is_healthy()).then(|| npu.health.clone()),
            }
        })
        .collect();
    render_accelerator_matrix(
        "ascend-npu",
        IconName::Sparkles,
        "华为昇腾 NPU",
        &items,
        panel_width,
    )
}

fn render_accelerator_matrix(
    id_prefix: &'static str,
    sym: IconName,
    title_label: &'static str,
    items: &[AccelCardItem],
    panel_width: f32,
) -> Div {
    let uniform_model = items.first().and_then(|first| {
        items
            .iter()
            .all(|it| it.short_model == first.short_model)
            .then(|| first.short_model.clone())
    });

    let util_vals: Vec<f32> = items.iter().filter_map(|i| i.util_pct).collect();
    let avg_util =
        (!util_vals.is_empty()).then(|| util_vals.iter().sum::<f32>() / util_vals.len() as f32);
    let total_mem_used: u64 = items.iter().filter_map(|i| i.mem_used_mib).sum();
    let total_mem_cap: u64 = items.iter().filter_map(|i| i.mem_total_mib).sum();

    let mut meta_bits = Vec::new();
    if let Some(m) = &uniform_model {
        meta_bits.push(format!("{}× {m}", items.len()));
    } else {
        meta_bits.push(format!("{} 卡", items.len()));
    }
    if let Some(avg) = avg_util {
        meta_bits.push(format!("均算力 {avg:.0}%"));
    }
    if total_mem_cap > 0 {
        meta_bits.push(format!(
            "{}/{}",
            format_mib_compact(total_mem_used),
            format_mib_compact(total_mem_cap)
        ));
    }

    let header = row()
        .w_full()
        .justify_between()
        .gap_2()
        .child(
            row()
                .flex_shrink_0()
                .gap_1p5()
                .child(icon(sym, 13.).text_color(c(TEXT_MUTED)))
                .child(
                    div()
                        .text_size(crate::theme::text_caption())
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(c(TEXT_PRIMARY))
                        .child(title_label),
                ),
        )
        .child(
            div()
                .min_w_0()
                .truncate()
                .font_family("JetBrains Mono")
                .text_size(crate::theme::text_micro())
                .text_color(c(TEXT_MUTED))
                .child(meta_bits.join(" · ")),
        );

    let use_two_col = items.len() >= 2 && panel_width >= 310.0;
    let show_power_inline = !use_two_col || panel_width >= 400.0;
    let show_model_per_tile = uniform_model.is_none() || !use_two_col;

    let mut grid = column().w_full();
    if use_two_col {
        for (chunk_idx, chunk) in items.chunks(2).enumerate() {
            let mut r = div()
                .w_full()
                .flex()
                .items_stretch()
                .pt_2p5()
                .when(chunk_idx > 0, |d| d.mt_2p5())
                .border_t_1()
                .border_color(c(BORDER_SUBTLE));
            for (offset, item) in chunk.iter().enumerate() {
                if offset > 0 {
                    r = r.child(
                        div()
                            .w(px(1.))
                            .mx_2p5()
                            .my_0p5()
                            .flex_shrink_0()
                            .bg(c(BORDER_SUBTLE)),
                    );
                }
                let idx = chunk_idx * 2 + offset;
                r = r.child(render_accel_tile(
                    id_prefix,
                    idx,
                    item,
                    true,
                    show_power_inline,
                    show_model_per_tile,
                ));
            }
            if chunk.len() == 1 {
                r = r
                    .child(
                        div()
                            .w(px(1.))
                            .mx_2p5()
                            .my_0p5()
                            .flex_shrink_0()
                            .bg(c(BORDER_SUBTLE)),
                    )
                    .child(div().flex_1().min_w_0());
            }
            grid = grid.child(r);
        }
    } else {
        for (idx, item) in items.iter().enumerate() {
            grid = grid.child(
                div()
                    .w_full()
                    .pt_2p5()
                    .when(idx > 0, |d| d.mt_2p5())
                    .border_t_1()
                    .border_color(c(BORDER_SUBTLE))
                    .child(render_accel_tile(
                        id_prefix,
                        idx,
                        item,
                        false,
                        show_power_inline,
                        show_model_per_tile,
                    )),
            );
        }
    }

    dash_card().p_3().gap_2().child(header).child(grid)
}

fn render_accel_tile(
    id_prefix: &'static str,
    idx: usize,
    item: &AccelCardItem,
    compact_tile: bool,
    show_power_inline: bool,
    show_model_in_tile: bool,
) -> Stateful<Div> {
    // High GPU/NPU compute utilization (e.g. 100%) indicates active workload rather than an error.
    let util = item.util_pct.unwrap_or(0.0);
    let util_ring_color = if !item.healthy {
        ACCENT_AMBER
    } else if util >= 80.0 {
        ACCENT_GREEN
    } else {
        ACCENT_BLUE
    };

    let mem_pct = item.mem_pct.unwrap_or(0.0);
    let mem_bar_color = capacity_bar_color(mem_pct);
    let mem_num_color = capacity_text_color(mem_pct);

    let mut env_bits = Vec::new();
    if let Some(t) = item.temp_c {
        env_bits.push(format!("{t}°C"));
    }
    if show_power_inline
        && let Some(w) = item.power_w
    {
        env_bits.push(format!("{w:.0}W"));
    }

    let mem_ratio_text = match (item.mem_used_mib, item.mem_total_mib) {
        (Some(u), Some(t)) => {
            if compact_tile {
                format!("{}/{}", format_mib_compact(u), format_mib_compact(t))
            } else {
                format!("{} / {}", format_mib_binary(u), format_mib_binary(t))
            }
        }
        _ => "—".into(),
    };

    let mut tip_parts = vec![format!("{} · {}", item.slot, item.model)];
    if let Some(u) = item.util_pct {
        tip_parts.push(format!("算力 {u:.0}%"));
    }
    if let (Some(u), Some(t)) = (item.mem_used_mib, item.mem_total_mib) {
        tip_parts.push(format!(
            "{} {} / {}",
            item.mem_label,
            format_mib_binary(u),
            format_mib_binary(t)
        ));
    }
    if let Some(t) = item.temp_c {
        tip_parts.push(format!("{t}°C"));
    }
    if let Some(w) = item.power_w {
        tip_parts.push(format!("{w:.1}W"));
    }
    if let Some(h) = &item.health_label {
        tip_parts.push(format!("健康状态: {h}"));
    }
    let tooltip_text = tip_parts.join(" · ");

    let ring_size = if compact_tile { 42.0 } else { 46.0 };
    let util_label = item
        .util_pct
        .map(|v| format!("{v:.0}%"))
        .unwrap_or_else(|| "—".into());

    div()
        .id((id_prefix, idx))
        .flex_1()
        .min_w_0()
        .rounded(px(RADIUS_SM + 2.))
        .px_1()
        .py_0p5()
        .hover(|s| s.bg(c(BG_HOVER)))
        .flex()
        .flex_col()
        .gap_2()
        .tooltip(move |w, cx| {
            gpui_component::tooltip::Tooltip::new(tooltip_text.clone()).build(w, cx)
        })
        .child(
            row()
                .w_full()
                .justify_between()
                .gap_1()
                .child(
                    row()
                        .min_w_0()
                        .flex_1()
                        .gap_1()
                        .child(
                            div()
                                .flex_shrink_0()
                                .font_family("JetBrains Mono")
                                .text_size(crate::theme::text_micro())
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(c(TEXT_SECONDARY))
                                .child(item.slot.clone()),
                        )
                        .when(!item.healthy, |d| d.child(dot(ACCENT_AMBER)))
                        .when(show_model_in_tile, |d| {
                            d.child(
                                div()
                                    .min_w_0()
                                    .flex_1()
                                    .truncate()
                                    .text_size(crate::theme::text_micro())
                                    .text_color(c(TEXT_MUTED))
                                    .child(item.short_model.clone()),
                            )
                        }),
                )
                .when(!env_bits.is_empty(), |d| {
                    d.child(
                        div()
                            .flex_shrink_0()
                            .font_family("JetBrains Mono")
                            .text_size(crate::theme::text_micro())
                            .text_color(c(if item.temp_c.is_some_and(|t| t >= 85) {
                                ACCENT_RED
                            } else if item.temp_c.is_some_and(|t| t >= 78) {
                                ACCENT_AMBER
                            } else {
                                TEXT_MUTED
                            }))
                            .child(env_bits.join(" ")),
                    )
                }),
        )
        .child(
            row()
                .w_full()
                .gap_2p5()
                .child(
                    column()
                        .items_center()
                        .flex_shrink_0()
                        .gap_0p5()
                        .child(donut_gauge(ring_size, util, util_ring_color, util_label))
                        .child(
                            div()
                                .text_size(crate::theme::text_micro())
                                .text_color(c(TEXT_MUTED))
                                .child("算力"),
                        ),
                )
                .child(
                    column()
                        .flex_1()
                        .gap_1p5()
                        .child(
                            row()
                                .w_full()
                                .justify_between()
                                .gap_1()
                                .child(
                                    div()
                                        .text_size(crate::theme::text_micro())
                                        .text_color(c(TEXT_MUTED))
                                        .child(item.mem_label),
                                )
                                .child(
                                    div()
                                        .font_family("JetBrains Mono")
                                        .text_size(crate::theme::text_micro())
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(c(mem_num_color))
                                        .child(
                                            item.mem_pct
                                                .map(|v| format!("{v:.0}%"))
                                                .unwrap_or_else(|| "—".into()),
                                        ),
                                ),
                        )
                        .child(progress_bar(mem_pct, mem_bar_color))
                        .child(
                            div()
                                .font_family("JetBrains Mono")
                                .text_size(crate::theme::text_micro())
                                .text_color(c(TEXT_MUTED))
                                .truncate()
                                .child(mem_ratio_text),
                        ),
                ),
        )
}

/// Thin-stroke vector circular ring gauge backed by [`crate::charts::ring_gauge`].
fn donut_gauge(diameter: f32, pct: f32, accent: u32, center_label: String) -> Div {
    let clamped = pct.clamp(0.0, 100.0);
    ring_gauge(
        RingGaugeConfig {
            diameter,
            stroke_width: 2.75,
            segments: 28,
            round_caps: false,
            fraction: (clamped > 0.5).then_some(clamped / 100.0),
            active_color: c(accent),
            track_color: c(BG_INPUT),
            center_text_size: px(9.5).into(),
            center_mono: true,
            center_color: c(if clamped > 0.5 {
                TEXT_PRIMARY
            } else {
                TEXT_MUTED
            }),
        },
        center_label,
    )
}

fn render_storage_card(metrics: &HostMetrics) -> Div {
    let total_pct = metrics.storage_percent().unwrap_or(0.0);
    let io_text = metrics.disk_io.as_ref().map(|io| {
        format!(
            "读 {} · 写 {}",
            format_rate_bytes(io.read_bytes_per_sec),
            format_rate_bytes(io.write_bytes_per_sec)
        )
    });
    let visible_limit = 4;
    let extra_count = metrics.disks.len().saturating_sub(visible_limit);
    let extra_all_normal = metrics
        .disks
        .iter()
        .skip(visible_limit)
        .all(|d| d.usage_percent() < 85.0);

    let header = row()
        .w_full()
        .justify_between()
        .gap_2()
        .child(
            div()
                .flex_shrink_0()
                .text_size(crate::theme::text_caption())
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(c(TEXT_PRIMARY))
                .child(format!("存储空间 · 已用 {:.0}%", total_pct)),
        )
        .when_some(io_text, |d, io| {
            d.child(
                div()
                    .min_w_0()
                    .truncate()
                    .font_family("JetBrains Mono")
                    .text_size(crate::theme::text_micro())
                    .text_color(c(TEXT_MUTED))
                    .child(io),
            )
        });

    dash_card()
        .p_3()
        .gap_2p5()
        .child(header)
        .children(metrics.disks.iter().take(visible_limit).map(render_mount_row))
        .when(extra_count > 0, |d| {
            d.child(
                div()
                    .text_size(crate::theme::text_micro())
                    .text_color(c(if extra_all_normal {
                        TEXT_MUTED
                    } else {
                        ACCENT_AMBER
                    }))
                    .child(if extra_all_normal {
                        format!("另有 {extra_count} 个挂载点 · 均正常")
                    } else {
                        format!("另有 {extra_count} 个挂载点（存在高占用）")
                    }),
            )
        })
}

fn render_mount_row(mount: &DiskMount) -> Div {
    let pct = mount.usage_percent();
    let bar_color = capacity_bar_color(pct);
    let num_color = capacity_text_color(pct);
    column()
        .gap_1()
        .child(
            row()
                .w_full()
                .justify_between()
                .gap_2()
                .child(
                    column()
                        .flex_1()
                        .gap_0p5()
                        .child(
                            div()
                                .font_family("JetBrains Mono")
                                .text_size(crate::theme::text_caption())
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(c(TEXT_PRIMARY))
                                .truncate()
                                .child(mount.mount_point.clone()),
                        )
                        .child(
                            div()
                                .font_family("JetBrains Mono")
                                .text_size(crate::theme::text_micro())
                                .text_color(c(TEXT_MUTED))
                                .child(format!(
                                    "{} / {}",
                                    format_kib_binary(mount.used_kib),
                                    format_kib_binary(mount.total_kib)
                                )),
                        ),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .font_family("JetBrains Mono")
                        .text_size(crate::theme::text_caption())
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(c(num_color))
                        .child(format!("{pct:.0}%")),
                ),
        )
        .child(progress_bar(pct, bar_color))
}

/// Restrained semantic bar accent for capacity metrics (Memory, VRAM/HBM, Disk).
fn capacity_bar_color(pct: f32) -> u32 {
    if pct >= 95.0 {
        ACCENT_RED
    } else if pct >= 80.0 {
        ACCENT_AMBER
    } else {
        ACCENT_BLUE
    }
}

/// Keeps percentage text calm (`TEXT_PRIMARY`) at normal levels, escalating only under real pressure.
fn capacity_text_color(pct: f32) -> u32 {
    if pct >= 95.0 {
        ACCENT_RED
    } else if pct >= 85.0 {
        ACCENT_AMBER
    } else {
        TEXT_PRIMARY
    }
}

fn progress_bar(pct: f32, bar_color: u32) -> Div {
    linear_bar(pct / 100.0, 3.5, c(BG_INPUT), c(bar_color))
}
