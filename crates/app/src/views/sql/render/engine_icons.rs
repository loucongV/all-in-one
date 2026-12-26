//! Crisp multi-color SVG brand icons for all supported database engines (`DbPreset`).

use std::sync::{Arc, LazyLock};

use aio_db::DbPreset;
use aio_db::ide_db::DataSource;
use gpui::{AnyElement, Image, ImageFormat, IntoElement, ParentElement, Styled, div, px};

use crate::theme::{ACCENT_BLUE, ACCENT_GREEN, BG_SIDEBAR, IconName, c, icon};

fn load_svg(bytes: &'static [u8]) -> Arc<Image> {
    Arc::new(Image::from_bytes(ImageFormat::Svg, bytes.to_vec()))
}

fn preset_svg_bytes(preset: DbPreset) -> &'static [u8] {
    match preset {
        DbPreset::Mysql => include_bytes!("../../../../assets/db/mysql.svg"),
        DbPreset::Tidb => include_bytes!("../../../../assets/db/tidb.svg"),
        DbPreset::Postgres => include_bytes!("../../../../assets/db/postgresql.svg"),
        DbPreset::Clickhouse => include_bytes!("../../../../assets/db/clickhouse.svg"),
        DbPreset::Redis => include_bytes!("../../../../assets/db/redis.svg"),
        DbPreset::Sqlite => include_bytes!("../../../../assets/db/sqlite.svg"),
        DbPreset::SqlServer => include_bytes!("../../../../assets/db/sqlserver.svg"),
        DbPreset::Oracle => include_bytes!("../../../../assets/db/oracle.svg"),
    }
}

fn preset_image(preset: DbPreset) -> &'static Arc<Image> {
    static MYSQL: LazyLock<Arc<Image>> = LazyLock::new(|| load_svg(preset_svg_bytes(DbPreset::Mysql)));
    static TIDB: LazyLock<Arc<Image>> = LazyLock::new(|| load_svg(preset_svg_bytes(DbPreset::Tidb)));
    static POSTGRES: LazyLock<Arc<Image>> =
        LazyLock::new(|| load_svg(preset_svg_bytes(DbPreset::Postgres)));
    static CLICKHOUSE: LazyLock<Arc<Image>> =
        LazyLock::new(|| load_svg(preset_svg_bytes(DbPreset::Clickhouse)));
    static REDIS: LazyLock<Arc<Image>> = LazyLock::new(|| load_svg(preset_svg_bytes(DbPreset::Redis)));
    static SQLITE: LazyLock<Arc<Image>> =
        LazyLock::new(|| load_svg(preset_svg_bytes(DbPreset::Sqlite)));
    static SQLSERVER: LazyLock<Arc<Image>> =
        LazyLock::new(|| load_svg(preset_svg_bytes(DbPreset::SqlServer)));
    static ORACLE: LazyLock<Arc<Image>> =
        LazyLock::new(|| load_svg(preset_svg_bytes(DbPreset::Oracle)));

    match preset {
        DbPreset::Mysql => &MYSQL,
        DbPreset::Tidb => &TIDB,
        DbPreset::Postgres => &POSTGRES,
        DbPreset::Clickhouse => &CLICKHOUSE,
        DbPreset::Redis => &REDIS,
        DbPreset::Sqlite => &SQLITE,
        DbPreset::SqlServer => &SQLSERVER,
        DbPreset::Oracle => &ORACLE,
    }
}

/// Renders the multi-color brand icon for a database engine preset.
pub fn db_engine_icon(preset: DbPreset, size: f32) -> gpui::Img {
    let snapped = size.round().max(12.0);
    gpui::img(preset_image(preset).clone())
        .size(px(snapped))
        .flex_shrink_0()
}

/// Renders the brand icon for a `DataSource`, falling back to a generic database glyph for
/// non-preset drivers.
pub fn db_source_icon(source: &DataSource, size: f32) -> AnyElement {
    if let Some(preset) = DbPreset::from_source(source) {
        db_engine_icon(preset, size).into_any_element()
    } else {
        icon(IconName::Database, size)
            .text_color(c(ACCENT_BLUE))
            .into_any_element()
    }
}

/// Renders an engine icon with an optional bottom-right DataGrip-style status/env indicator dot.
pub fn db_engine_icon_with_status(
    base_icon: AnyElement,
    size: f32,
    connected: bool,
    env_color: Option<u32>,
) -> AnyElement {
    let badge_color = env_color.or(connected.then_some(ACCENT_GREEN));
    let Some(dot_color) = badge_color else {
        return base_icon;
    };
    let snapped = size.round().max(12.0);
    div()
        .relative()
        .size(px(snapped))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .child(base_icon)
        .child(
            div()
                .absolute()
                .right(px(-1.5))
                .bottom(px(-1.5))
                .w(px(6.5))
                .h(px(6.5))
                .rounded_full()
                .bg(c(dot_color))
                .border_1()
                .border_color(c(BG_SIDEBAR)),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_db_presets_embed_valid_svg_icons() {
        for preset in DbPreset::ALL {
            let bytes = preset_svg_bytes(preset);
            let text = std::str::from_utf8(bytes).expect("db engine SVG must be valid UTF-8");
            assert!(
                text.trim_start().starts_with("<svg"),
                "{preset:?} icon must start with <svg"
            );
            assert!(
                text.trim_end().ends_with("</svg>"),
                "{preset:?} icon must end with </svg>"
            );
            assert!(
                !text.contains("<text"),
                "{preset:?} icon must not depend on system fonts via <text>"
            );
        }
    }
}
