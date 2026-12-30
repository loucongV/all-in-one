//! File type icons, directory role glyphs, HTTP method badges, tab disambiguation,
//! and IDEA project monogram helpers for `CodeWorkbenchView`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use aio_code::{HttpMethod, TreeDirRole};
use gpui::prelude::FluentBuilder as _;
use gpui::{IntoElement, ParentElement, Styled, div, px};

use crate::theme::{
    ACCENT_AMBER, ACCENT_AMBER_BG, ACCENT_BLUE, ACCENT_BLUE_BG, ACCENT_GREEN, ACCENT_RED,
    ACCENT_RED_BG, BG_CARD, IconName, TEXT_MUTED, TEXT_SECONDARY, TREE_DIR_EXCLUDED,
    TREE_DIR_MODULE, TREE_DIR_MODULE_BADGE, TREE_DIR_NORMAL, TREE_DIR_RESOURCES_BADGE,
    TREE_DIR_RESOURCES_ROOT, TREE_DIR_SOURCE_ROOT, TREE_DIR_TEST_ROOT, TREE_FILE_DATA,
    TREE_FILE_GO, TREE_FILE_IMAGE, TREE_FILE_JS_TS, TREE_FILE_JVM, TREE_FILE_MARKUP,
    TREE_FILE_MAVEN, TREE_FILE_PYTHON, TREE_FILE_RUST, TREE_FILE_SPRING_CONFIG, TREE_FILE_TEXT,
    TREE_TEXT_DOTFILE, c, icon,
};

pub(super) fn is_markdown_path(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| matches!(ext.to_ascii_lowercase().as_str(), "md" | "markdown" | "mdx"))
}

pub(super) fn is_svg_path(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("svg"))
}

pub(super) fn is_previewable_markup_path(path: &Path) -> bool {
    is_markdown_path(path) || is_svg_path(path)
}

pub(super) fn file_name_of(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string_lossy().into_owned())
}

pub(super) fn render_dir_icon(role: TreeDirRole, expanded: bool, row_bg: gpui::Hsla) -> gpui::AnyElement {
    let base_icon = if expanded {
        IconName::FolderOpen
    } else {
        IconName::Folder
    };
    let color = match role {
        TreeDirRole::Normal => c(TREE_DIR_NORMAL),
        TreeDirRole::Module => c(TREE_DIR_MODULE),
        TreeDirRole::SourceRoot => c(TREE_DIR_SOURCE_ROOT),
        TreeDirRole::TestSourceRoot => c(TREE_DIR_TEST_ROOT),
        TreeDirRole::ResourcesRoot => c(TREE_DIR_RESOURCES_ROOT),
        TreeDirRole::Excluded => c(TREE_DIR_EXCLUDED),
    };
    let badge_color = match role {
        TreeDirRole::Module => Some(c(TREE_DIR_MODULE_BADGE)),
        TreeDirRole::ResourcesRoot => Some(c(TREE_DIR_RESOURCES_BADGE)),
        _ => None,
    };

    div()
        .relative()
        .w(px(15.0))
        .h(px(15.0))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .child(icon(base_icon, 13.5).text_color(color))
        .when_some(badge_color, |d, badge| {
            d.child(
                div()
                    .absolute()
                    .bottom(px(0.5))
                    .right(px(0.5))
                    .w(px(6.0))
                    .h(px(6.0))
                    .rounded(px(1.5))
                    .bg(row_bg)
                    .border_1()
                    .border_color(badge),
            )
        })
        .into_any_element()
}

pub(super) fn render_http_method_badge(method: HttpMethod) -> gpui::AnyElement {
    let (bg, fg) = match method {
        HttpMethod::Get => (crate::theme::ACCENT_GREEN_BG, ACCENT_GREEN),
        HttpMethod::Post => (ACCENT_BLUE_BG, ACCENT_BLUE),
        HttpMethod::Put => (ACCENT_AMBER_BG, ACCENT_AMBER),
        HttpMethod::Delete => (ACCENT_RED_BG, ACCENT_RED),
        HttpMethod::Patch => (crate::theme::ACCENT_PURPLE_BG, crate::theme::ACCENT_PURPLE),
        HttpMethod::Head | HttpMethod::Options | HttpMethod::Any => (BG_CARD, TEXT_SECONDARY),
    };
    div()
        .min_w(px(38.0))
        .h(px(17.0))
        .px_1()
        .flex_shrink_0()
        .rounded(px(3.0))
        .bg(c(bg))
        .flex()
        .items_center()
        .justify_center()
        .text_size(crate::theme::text_micro())
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_color(c(fg))
        .child(method.as_str())
        .into_any_element()
}

pub(super) fn badge_glyph(text: &'static str, bg: u32, fg: u32, round: bool) -> gpui::AnyElement {
    div()
        .w(px(14.0))
        .h(px(14.0))
        .flex_shrink_0()
        .when(round, |d| d.rounded_full())
        .when(!round, |d| d.rounded(px(3.0)))
        .bg(c(bg))
        .flex()
        .items_center()
        .justify_center()
        .text_size(crate::theme::text_micro())
        .font_weight(gpui::FontWeight::BOLD)
        .text_color(c(fg))
        .child(text)
        .into_any_element()
}

pub(super) fn render_file_icon(name: &str, is_dotfile: bool) -> gpui::AnyElement {
    let lower = name.to_ascii_lowercase();
    if lower == "pom.xml" {
        return div()
            .w(px(14.0))
            .h(px(14.0))
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_center()
            .text_size(crate::theme::text_caption())
            .font_weight(gpui::FontWeight::BOLD)
            .italic()
            .text_color(c(TREE_FILE_MAVEN))
            .child("m")
            .into_any_element();
    }
    if (lower.starts_with("application") || lower.starts_with("bootstrap"))
        && (lower.ends_with(".yml") || lower.ends_with(".yaml") || lower.ends_with(".properties"))
    {
        return badge_glyph("S", crate::theme::ACCENT_GREEN_BG, TREE_FILE_SPRING_CONFIG, true);
    }
    if lower == "dockerfile" || lower.starts_with("dockerfile.") {
        return badge_glyph("D", ACCENT_BLUE_BG, TREE_FILE_GO, false);
    }
    if lower == ".gitignore" || lower == ".dockerignore" {
        return badge_glyph("/", crate::theme::BG_HOVER, TEXT_MUTED, true);
    }
    let ext = Path::new(&lower)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("");
    match ext {
        "java" => badge_glyph("C", ACCENT_BLUE_BG, TREE_FILE_JVM, true),
        "kt" | "kts" => badge_glyph("K", crate::theme::ACCENT_PURPLE_BG, TREE_FILE_DATA, true),
        "go" => badge_glyph("Go", ACCENT_BLUE_BG, TREE_FILE_GO, false),
        "rs" => badge_glyph("Rs", ACCENT_AMBER_BG, TREE_FILE_RUST, false),
        "ts" | "tsx" => badge_glyph("TS", ACCENT_BLUE_BG, TREE_FILE_JS_TS, false),
        "js" | "jsx" => badge_glyph("JS", ACCENT_AMBER_BG, ACCENT_AMBER, false),
        "py" => badge_glyph("Py", ACCENT_BLUE_BG, TREE_FILE_PYTHON, false),
        "sh" | "bash" | "zsh" => icon(IconName::Terminal, 13.0)
            .text_color(c(TREE_FILE_SPRING_CONFIG))
            .into_any_element(),
        "xml" | "html" | "htm" => icon(IconName::Code, 13.0)
            .text_color(c(TREE_FILE_MARKUP))
            .into_any_element(),
        "json" => icon(IconName::Braces, 13.0)
            .text_color(c(ACCENT_AMBER))
            .into_any_element(),
        "yml" | "yaml" | "toml" | "properties" => icon(IconName::FileCode, 13.0)
            .text_color(c(TREE_FILE_DATA))
            .into_any_element(),
        "png" | "jpg" | "jpeg" | "gif" | "svg" | "webp" => icon(IconName::Image, 13.0)
            .text_color(c(TREE_FILE_IMAGE))
            .into_any_element(),
        "pptx" | "ppt" | "ppsx" | "pps" => icon(IconName::Presentation, 13.0)
            .text_color(c(ACCENT_AMBER))
            .into_any_element(),
        "md" => icon(IconName::FileText, 13.0)
            .text_color(c(TREE_FILE_PYTHON))
            .into_any_element(),
        _ if is_dotfile => icon(IconName::FileText, 13.0)
            .text_color(c(TREE_TEXT_DOTFILE))
            .into_any_element(),
        _ => icon(IconName::FileText, 13.0)
            .text_color(c(TREE_FILE_TEXT))
            .into_any_element(),
    }
}

fn file_icon_and_color(name: &str, is_dotfile: bool) -> (IconName, u32) {
    let lower = name.to_ascii_lowercase();
    if lower == "pom.xml" {
        return (IconName::FileCode, TREE_FILE_MAVEN);
    }
    if (lower.starts_with("application") || lower.starts_with("bootstrap"))
        && (lower.ends_with(".yml") || lower.ends_with(".yaml") || lower.ends_with(".properties"))
    {
        return (IconName::FileCode, TREE_FILE_SPRING_CONFIG);
    }
    let ext = Path::new(&lower)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("");
    match ext {
        "java" | "kt" | "kts" => (IconName::FileCode, TREE_FILE_JVM),
        "xml" | "html" | "htm" => (IconName::Code, TREE_FILE_MARKUP),
        "go" => (IconName::FileCode, TREE_FILE_GO),
        "rs" => (IconName::FileCode, TREE_FILE_RUST),
        "ts" | "tsx" | "js" | "jsx" | "vue" => (IconName::FileCode, TREE_FILE_JS_TS),
        "py" => (IconName::FileCode, TREE_FILE_PYTHON),
        "yml" | "yaml" | "json" | "toml" | "properties" => (IconName::FileCode, TREE_FILE_DATA),
        "png" | "jpg" | "jpeg" | "gif" | "svg" | "webp" => (IconName::Image, TREE_FILE_IMAGE),
        "pptx" | "ppt" | "ppsx" | "pps" => (IconName::Presentation, ACCENT_AMBER),
        "md" | "txt" | "sql" | "sh" => (IconName::FileText, TREE_FILE_TEXT),
        _ if is_dotfile => (IconName::FileText, TEXT_MUTED),
        _ => (IconName::FileText, TREE_FILE_TEXT),
    }
}

pub(super) fn file_icon_for(name: &str) -> IconName {
    file_icon_and_color(name, name.starts_with('.')).0
}

pub(super) fn disambiguate_tab_names(tabs: &[PathBuf], ws_root: Option<PathBuf>) -> HashMap<PathBuf, String> {
    let mut counts: HashMap<String, usize> = HashMap::new();
    for p in tabs {
        *counts.entry(file_name_of(p)).or_default() += 1;
    }
    let mut out = HashMap::with_capacity(tabs.len());
    for p in tabs {
        let base = file_name_of(p);
        let label = if counts.get(&base).copied().unwrap_or(0) > 1 {
            let ctx = ws_root
                .as_ref()
                .and_then(|root| super::strip_workspace_prefix(p, root))
                .and_then(|rel| rel.split('/').next().map(ToOwned::to_owned))
                .or_else(|| {
                    p.parent()
                        .and_then(|d| d.file_name())
                        .map(|n| n.to_string_lossy().into_owned())
                });
            match ctx {
                Some(prefix) if prefix != base => format!("{base} · {prefix}"),
                _ => base,
            }
        } else {
            base
        };
        out.insert(p.clone(), label);
    }
    out
}

/// IDEA New UI project monogram badge: uppercase first letter + deterministic muted color.
pub(super) fn project_badge_style(name: &str) -> (String, u32) {
    const PALETTE: &[u32] = &[
        0xD4A847, // IDEA warm amber
        0x5B93E8, // blue
        0x6AB078, // sage green
        0x9B7AE0, // lavender
        0x4EB0B8, // teal
        0xD9786C, // coral
    ];
    let first = name
        .chars()
        .find(|c| c.is_alphanumeric())
        .map(|c| c.to_uppercase().to_string())
        .unwrap_or_else(|| "P".to_owned());
    let hash = name
        .bytes()
        .fold(0usize, |acc, b| acc.wrapping_mul(31).wrapping_add(b as usize));
    (first, PALETTE[hash % PALETTE.len()])
}

