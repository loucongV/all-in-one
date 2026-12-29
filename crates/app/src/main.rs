#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

mod app_view;
mod charts;
mod theme;
mod ui;
mod views;

use std::sync::Arc;

use aio_platform::{Database, logging};
use aio_workbench::WorkbenchService;
use gpui::{
    AppContext, Application, Bounds, KeyBinding, Menu, MenuItem, QuitMode,
    WindowBackgroundAppearance, WindowBounds, WindowDecorations, WindowOptions, actions, point,
    px, size,
};
use gpui_component::Root;
use gpui_component::theme::Theme;

use crate::app_view::AioApp;

actions!(aio, [Quit]);

fn main() -> anyhow::Result<()> {
    if aio_platform::ssh::answer_askpass()? {
        return Ok(());
    }
    logging::init_logging();

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .thread_name("aio-io")
        .build()?;
    let db = Database::open_default()?;
    let registry = aio_workbench::AgentRegistry::new([
        Arc::new(aio_agent_agy::Agy) as Arc<dyn aio_agent::AgentProvider>,
        Arc::new(aio_agent_codex::Codex),
        Arc::new(aio_agent_claude::Claude),
        Arc::new(aio_agent_kimi::Kimi),
    ])?;
    let service = WorkbenchService::new(db, runtime.handle().clone(), registry)?;

    let service_for_ui = Arc::clone(&service);
    let app: Application = gpui_platform::application()
        .with_quit_mode(QuitMode::LastWindowClosed)
        .with_assets(gpui_kit_assets::AllAssets);
    app.run(move |cx| {
        gpui_component::init(cx);
        gpui_component::set_locale("zh-CN");
        cx.on_action(|_: &Quit, cx| cx.quit());
        cx.bind_keys([
            KeyBinding::new("cmd-q", Quit, None),
            #[cfg(target_os = "macos")]
            KeyBinding::new(
                "cmd-alt-enter",
                gpui_component::input::ReplaceAll,
                Some("SearchPanel"),
            ),
            #[cfg(not(target_os = "macos"))]
            KeyBinding::new(
                "ctrl-alt-enter",
                gpui_component::input::ReplaceAll,
                Some("SearchPanel"),
            ),
            #[cfg(not(target_os = "macos"))]
            KeyBinding::new(
                "alt-p",
                gpui_component::input::ReplaceNext,
                Some("SearchPanel"),
            ),
            #[cfg(not(target_os = "macos"))]
            KeyBinding::new(
                "alt-a",
                gpui_component::input::ReplaceAll,
                Some("SearchPanel"),
            ),
        ]);
        cx.bind_keys(views::terminal::tab_bindings());
        cx.set_menus(vec![
            Menu::new("All-in-One").items([MenuItem::action("Quit All-in-One", Quit)]),
        ]);
        if let Err(error) = cx.text_system().add_fonts(vec![std::borrow::Cow::Borrowed(
            include_bytes!("../assets/terminal/SymbolsNerdFontMono-Regular.ttf"),
        )]) {
            tracing::warn!(%error, "无法加载终端符号字体");
        }
        {
            // Match Windows 11 WinUI 3 / Chrome / VS Code by defaulting to grayscale glyph
            // anti-aliasing on Windows so 100% DPI 1080p and OLED/BGR monitors stay free of
            // ClearType RGB color fringing (users can toggle back live in Settings -> 外观).
            #[cfg(target_os = "windows")]
            cx.set_text_rendering_mode(gpui::TextRenderingMode::Grayscale);

            let initial_prefs = service_for_ui.load_ui_prefs();
            theme::apply_theme_mode(initial_prefs.theme_mode, cx);

            let installed = cx.text_system().all_font_names();
            // On macOS keep GPUI's native `.SystemUIFont` (`.AppleSystemUIFont`, SF Pro with
            // CoreText's native PingFang SC CJK cascade) instead of overriding with a single font.
            let preferred_ui_font = if cfg!(target_os = "macos") {
                None
            } else {
                [
                    "Inter",
                    "PingFang SC",
                    "Segoe UI Variable Text",
                    "Segoe UI",
                    "Microsoft YaHei UI",
                    "Microsoft YaHei",
                    "Noto Sans SC",
                ]
                .into_iter()
                .find(|name| installed.iter().any(|f| f == name))
            };

            let preferred_mono_font = [
                "JetBrains Mono",
                "Fira Code",
                "Cascadia Mono",
                "SF Mono",
                "Menlo",
            ]
            .into_iter()
            .find(|name| installed.iter().any(|f| f == name));

            let initial_ui_font_size = initial_prefs
                .ui_font_size
                .unwrap_or(theme::UI_FONT_SIZE_DEFAULT);

            Theme::update(cx, |theme| {
                if let Some(font) = preferred_ui_font {
                    theme.font_family = font.into();
                }
                if let Some(font) = preferred_mono_font {
                    theme.mono_font_family = font.into();
                }
            });
            theme::apply_ui_font_size(initial_ui_font_size, cx);
        }

        let default_size = if let Some(display) = cx.primary_display() {
            let db = display.bounds().size;
            let w = (f32::from(db.width) * 0.88).clamp(840.0, 1280.0);
            let h = (f32::from(db.height) * 0.86).clamp(580.0, 820.0);
            size(px(w), px(h))
        } else {
            size(px(1200.0), px(780.0))
        };
        let bounds = Bounds::centered(None, default_size, cx);
        let opts = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            window_min_size: Some(size(px(760.0), px(520.0))),
            is_movable: true,
            is_resizable: true,
            is_minimizable: true,
            app_id: Some(aio_platform::profile::app_namespace()),
            // Native desktop vibrancy backdrop: Windows 11 uses `MicaAltBackdrop` (safely
            // ignored on Windows 10), macOS uses `Blurred`, and Linux keeps `Transparent` for
            // client-side rounded corners. `AioApp` paints a single translucent `BG_SHELL`
            // tint on top so wallpaper luminance softly bleeds into chrome & sidebars while
            // the rounded inner workspace island (`BG_CANVAS`) stays razor-sharp and opaque.
            window_background: if cfg!(target_os = "windows") {
                WindowBackgroundAppearance::MicaAltBackdrop
            } else if cfg!(target_os = "macos") {
                WindowBackgroundAppearance::Blurred
            } else {
                WindowBackgroundAppearance::Transparent
            },
            window_decorations: Some(WindowDecorations::Client),
            titlebar: Some(gpui::TitlebarOptions {
                title: Some(
                    match aio_platform::profile::profile_badge() {
                        Some(badge) => format!("All-in-One · {badge}"),
                        None => "All-in-One".to_string(),
                    }
                    .into(),
                ),
                appears_transparent: true,
                traffic_light_position: cfg!(target_os = "macos")
                    .then(|| point(px(12.0), px(12.0))),
            }),
            ..Default::default()
        };
        let svc = Arc::clone(&service_for_ui);
        cx.spawn(async move |cx| {
            let res = cx
                .open_window(opts, move |window, cx| {
                    let view = cx.new(|cx| AioApp::new(svc, window, cx));
                    cx.new(|cx| Root::new(view, window, cx))
                })
                .await;
            match res {
                Ok(_) => tracing::info!("All-in-One GPUI window opened successfully"),
                Err(err) => {
                    tracing::error!(%err, "failed to open All-in-One GPUI window");
                    eprintln!("ERROR: failed to open GPUI window: {err:#}");
                }
            }
        })
        .detach();
        cx.activate(true);
    });

    service.shutdown_all();
    drop(runtime);
    Ok(())
}
