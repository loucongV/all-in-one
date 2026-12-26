//! Shared data-visualization primitives (circular ring gauges, area sparklines) and
//! telemetry unit formatters (binary bytes, transfer rates, Chinese uptime).
//!
//! Single Source of Truth across Local Machine Load Popover, SSH Host Metrics Dashboard,
//! and Agent Usage & Quota diagnostics modal.

use gpui::{
    AbsoluteLength, Bounds, Div, FontWeight, Hsla, IntoElement, ParentElement, PathBuilder, Pixels,
    Point, SharedString, Styled, canvas, div, fill, point, prelude::FluentBuilder as _, px,
    relative, size,
};

// -----------------------------------------------------------------------------
// Circular Vector Ring Gauge
// -----------------------------------------------------------------------------

pub struct RingGaugeConfig {
    pub diameter: f32,
    pub stroke_width: f32,
    pub segments: usize,
    pub round_caps: bool,
    /// Clamped fraction in `0.0..=1.0`, or `None` when no data is available.
    pub fraction: Option<f32>,
    pub active_color: Hsla,
    pub track_color: Hsla,
    pub center_text_size: AbsoluteLength,
    pub center_mono: bool,
    pub center_color: Hsla,
}

/// Smooth vector circular ring gauge rendered via GPUI `PathBuilder` + centered readout.
pub fn ring_gauge(cfg: RingGaugeConfig, center_label: impl Into<SharedString>) -> Div {
    let clamped = cfg.fraction.map(|f| f.clamp(0.0, 1.0));
    let stroke_w = cfg.stroke_width;
    let segments = cfg.segments.max(8);
    let round_caps = cfg.round_caps;
    let track_color = cfg.track_color;
    let active_color = cfg.active_color;

    let ring = canvas(
        |_, _, _| {},
        move |bounds: Bounds<Pixels>, _, window, _| {
            let cx = f32::from(bounds.origin.x) + f32::from(bounds.size.width) * 0.5;
            let cy = f32::from(bounds.origin.y) + f32::from(bounds.size.height) * 0.5;
            let radius = (f32::from(bounds.size.width).min(f32::from(bounds.size.height)) * 0.5
                - stroke_w * 0.5
                - 0.5)
                .max(4.0);
            let tau = std::f32::consts::TAU;
            let start = -std::f32::consts::FRAC_PI_2;

            let mut track = PathBuilder::stroke(px(stroke_w));
            for i in 0..=segments {
                let angle = start + tau * (i as f32 / segments as f32);
                let pt = point(px(cx + radius * angle.cos()), px(cy + radius * angle.sin()));
                if i == 0 {
                    track.move_to(pt);
                } else {
                    track.line_to(pt);
                }
            }
            if let Ok(path) = track.build() {
                window.paint_path(path, track_color);
            }

            if let Some(frac) = clamped
                && frac > 0.005
            {
                let sweep = tau * frac;
                let arc_steps = ((sweep / tau) * segments as f32).ceil().max(2.0) as usize;
                let mut arc = PathBuilder::stroke(px(stroke_w));
                for i in 0..=arc_steps {
                    let angle = start + sweep * (i as f32 / arc_steps as f32);
                    let pt = point(px(cx + radius * angle.cos()), px(cy + radius * angle.sin()));
                    if i == 0 {
                        arc.move_to(pt);
                    } else {
                        arc.line_to(pt);
                    }
                }
                if let Ok(path) = arc.build() {
                    window.paint_path(path, active_color);
                }
                if round_caps && frac < 0.995 {
                    let cap_r = stroke_w * 0.5;
                    for angle in [start, start + sweep] {
                        let px_x = cx + radius * angle.cos() - cap_r;
                        let px_y = cy + radius * angle.sin() - cap_r;
                        window.paint_quad(
                            fill(
                                Bounds::new(
                                    point(px(px_x), px(px_y)),
                                    size(px(stroke_w), px(stroke_w)),
                                ),
                                active_color,
                            )
                            .corner_radii(px(cap_r)),
                        );
                    }
                }
            }
        },
    )
    .size_full();

    div()
        .relative()
        .w(px(cfg.diameter))
        .h(px(cfg.diameter))
        .flex_shrink_0()
        .child(ring)
        .child(
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .when(cfg.center_mono, |d| d.font_family("JetBrains Mono"))
                .text_size(cfg.center_text_size)
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(cfg.center_color)
                .child(center_label.into()),
        )
}

// -----------------------------------------------------------------------------
// Area + Stroke Trend Sparkline
// -----------------------------------------------------------------------------

pub struct SparklineConfig {
    pub y_max: f32,
    pub min_fraction: f32,
    pub stroke_width: f32,
    pub pad_top: f32,
    pub pad_bottom: f32,
    pub line_color: Hsla,
    pub fill_color: Hsla,
    pub midline_color: Hsla,
    pub baseline_color: Option<Hsla>,
}

/// Vector area + stroke sparkline canvas with a subtle 50% midline guide and optional baseline.
pub fn area_sparkline(samples: Vec<f32>, cfg: SparklineConfig) -> impl IntoElement {
    let y_max = cfg.y_max.max(1.0);
    canvas(
        |_, _, _| {},
        move |bounds: Bounds<Pixels>, _, window, _| {
            let x0 = f32::from(bounds.origin.x);
            let y0 = f32::from(bounds.origin.y);
            let w = f32::from(bounds.size.width).max(1.0);
            let h = f32::from(bounds.size.height).max(1.0);
            let usable_h = (h - cfg.pad_top - cfg.pad_bottom).max(4.0);

            let mid_y = y0 + cfg.pad_top + usable_h * 0.5;
            let base_y = y0 + h - cfg.pad_bottom;

            window.paint_quad(fill(
                Bounds {
                    origin: point(px(x0), px(mid_y)),
                    size: size(px(w), px(1.0)),
                },
                cfg.midline_color,
            ));
            if let Some(base_col) = cfg.baseline_color {
                window.paint_quad(fill(
                    Bounds {
                        origin: point(px(x0), px(base_y)),
                        size: size(px(w), px(1.0)),
                    },
                    base_col,
                ));
            }

            if samples.is_empty() {
                return;
            }

            let y_for = |val: f32| -> Pixels {
                let frac = (val / y_max).clamp(cfg.min_fraction, 1.0);
                px(y0 + cfg.pad_top + usable_h * (1.0 - frac))
            };

            let pts: Vec<Point<Pixels>> = if samples.len() == 1 {
                let py = y_for(samples[0]);
                vec![point(px(x0), py), point(px(x0 + w), py)]
            } else {
                let step = w / (samples.len() - 1) as f32;
                samples
                    .iter()
                    .enumerate()
                    .map(|(i, &val)| point(px(x0 + i as f32 * step), y_for(val)))
                    .collect()
            };

            let mut area = PathBuilder::fill();
            area.move_to(point(pts[0].x, px(base_y)));
            for p in &pts {
                area.line_to(*p);
            }
            area.line_to(point(pts[pts.len() - 1].x, px(base_y)));
            area.close();
            if let Ok(path) = area.build() {
                window.paint_path(path, cfg.fill_color);
            }

            let mut stroke = PathBuilder::stroke(px(cfg.stroke_width));
            stroke.move_to(pts[0]);
            for p in &pts[1..] {
                stroke.line_to(*p);
            }
            if let Ok(path) = stroke.build() {
                window.paint_path(path, cfg.line_color);
            }
        },
    )
    .size_full()
}

// -----------------------------------------------------------------------------
// Horizontal Linear Capacity Meter
// -----------------------------------------------------------------------------

/// Compact rounded horizontal progress bar shared across local and remote host telemetry cards.
pub fn linear_bar(ratio: f32, height: f32, track_color: Hsla, fill_color: Hsla) -> Div {
    let clamped = ratio.clamp(0.0, 1.0);
    div()
        .w_full()
        .h(px(height))
        .rounded_full()
        .bg(track_color)
        .overflow_hidden()
        .child(
            div()
                .h_full()
                .w(relative(clamped))
                .rounded_full()
                .bg(fill_color),
        )
}

// -----------------------------------------------------------------------------
// Telemetry Unit Formatters (Consistent Binary IEC Units)
// -----------------------------------------------------------------------------

const KIB: f64 = 1024.0;
const MIB: f64 = KIB * 1024.0;
const GIB: f64 = MIB * 1024.0;
const TIB: f64 = GIB * 1024.0;

/// Formats raw byte counts using consistent binary IEC units (`KiB` / `MiB` / `GiB` / `TiB`).
pub fn format_bytes_binary(bytes: u64) -> String {
    let b = bytes as f64;
    if b >= TIB {
        format!("{:.2} TiB", b / TIB)
    } else if b >= GIB {
        format!("{:.1} GiB", b / GIB)
    } else if b >= MIB {
        format!("{:.0} MiB", b / MIB)
    } else {
        format!("{:.0} KiB", b / KIB)
    }
}

/// Formats KiB counts (`df` / `rss_kib`) using consistent binary IEC units.
pub fn format_kib_binary(kib: u64) -> String {
    let mib = kib as f64 / KIB;
    if mib >= MIB {
        format!("{:.1} TiB", mib / MIB)
    } else if mib >= KIB {
        format!("{:.1} GiB", mib / KIB)
    } else if mib >= 1.0 {
        format!("{mib:.1} MiB")
    } else {
        format!("{kib} KiB")
    }
}

/// Formats MiB counts (RAM / VRAM / HBM) using consistent binary IEC units.
pub fn format_mib_binary(mib: u64) -> String {
    if mib >= 1024 * 1024 {
        format!("{:.1} TiB", mib as f64 / MIB)
    } else if mib >= 1024 {
        format!("{:.1} GiB", mib as f64 / KIB)
    } else {
        format!("{mib} MiB")
    }
}

/// Compact MiB readout (`24.0G`, `128G`, `512M`, `1.2T`) for dense GPU/NPU telemetry tiles.
pub fn format_mib_compact(mib: u64) -> String {
    if mib >= 1024 * 1024 {
        format!("{:.1}T", mib as f64 / MIB)
    } else if mib >= 1024 {
        let g = mib as f64 / KIB;
        if g >= 100.0 {
            format!("{g:.0}G")
        } else {
            format!("{g:.1}G")
        }
    } else {
        format!("{mib}M")
    }
}

/// Formats byte throughput (`B/s`, `KB/s`, `MB/s`, `GB/s`) using base-1024 scaling.
pub fn format_rate_bytes(bytes_per_sec: f64) -> String {
    let v = bytes_per_sec.max(0.0);
    if v >= GIB {
        format!("{:.2} GB/s", v / GIB)
    } else if v >= MIB {
        format!("{:.1} MB/s", v / MIB)
    } else if v >= KIB {
        format!("{:.1} KB/s", v / KIB)
    } else {
        format!("{v:.0} B/s")
    }
}

/// Formats uptime in Chinese:
/// - `compact = false`: `"已运行 3 天 4 时"` / `"已运行 1 时 30 分"` / `"已运行 1 分"`
/// - `compact = true`: `"3 天"` / `"4 小时"` / `"12 分钟"`
pub fn format_uptime_cn(secs: u64, compact: bool) -> String {
    let mins = secs / 60;
    let hours = mins / 60;
    let days = hours / 24;
    if compact {
        if days > 0 {
            format!("{days} 天")
        } else if hours > 0 {
            format!("{hours} 小时")
        } else {
            format!("{mins} 分钟")
        }
    } else if days >= 1 {
        format!("已运行 {days} 天 {} 时", hours % 24)
    } else if hours >= 1 {
        format!("已运行 {hours} 时 {} 分", mins % 60)
    } else {
        format!("已运行 {} 分", mins.max(1))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_binary_bytes_rates_and_uptime_consistently() {
        assert_eq!(format_bytes_binary(512 * 1024 * 1024), "512 MiB");
        assert_eq!(format_bytes_binary(16 * 1024 * 1024 * 1024), "16.0 GiB");
        assert_eq!(
            format_bytes_binary(2 * 1024 * 1024 * 1024 * 1024),
            "2.00 TiB"
        );
        assert_eq!(format_kib_binary(2 * 1024 * 1024 * 1024), "2.0 TiB");
        assert_eq!(format_kib_binary(512), "512 KiB");
        assert_eq!(format_mib_binary(24 * 1024), "24.0 GiB");
        assert_eq!(format_mib_compact(24 * 1024), "24.0G");
        assert_eq!(format_mib_compact(128 * 1024), "128G");
        assert_eq!(format_rate_bytes(0.0), "0 B/s");
        assert_eq!(format_rate_bytes(1536.0), "1.5 KB/s");
        assert_eq!(format_rate_bytes(2.5 * 1024.0 * 1024.0), "2.5 MB/s");
        assert_eq!(format_uptime_cn(90 * 60, false), "已运行 1 时 30 分");
        assert_eq!(
            format_uptime_cn(3 * 86400 + 4 * 3600, false),
            "已运行 3 天 4 时"
        );
        assert_eq!(format_uptime_cn(3 * 86400 + 4 * 3600, true), "3 天");
        assert_eq!(format_uptime_cn(2 * 3600, true), "2 小时");
    }
}
