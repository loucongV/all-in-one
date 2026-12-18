mod app_view;
mod theme;
mod views;

use std::sync::Arc;

use aio_platform::{Database, ExecutionEnv, logging};
use aio_workbench::WorkbenchService;
use gpui::{
    AppContext, Application, Bounds, WindowBackgroundAppearance, WindowBounds, WindowDecorations,
    WindowOptions, px, size,
};
use gpui_component::Root;
use gpui_component::theme::{Theme, ThemeMode};

use crate::app_view::AioApp;
use crate::theme::{BORDER_SUBTLE, c};

fn main() -> anyhow::Result<()> {
    logging::init_logging();

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .thread_name("aio-io")
        .build()?;
    let db = Database::open_default()?;
    let service = WorkbenchService::new(db, runtime.handle().clone())?;

    if let Ok(cwd) = std::env::current_dir() {
        let _ = service.ensure_default_project(&cwd.to_string_lossy());
    }
    service.spawn_refresh_cli_health(ExecutionEnv::Local);

    let service_for_ui = Arc::clone(&service);
    let app: Application = gpui_platform::application().with_assets(gpui_kit_assets::AllAssets);
    app.run(move |cx| {
        gpui_component::init(cx);
        Theme::change(ThemeMode::Dark, None, cx);
        {
            let installed = cx.text_system().all_font_names();
            let preferred_ui_font = [
                "PingFang SC",
                "Noto Sans SC",
                "Microsoft YaHei UI",
                "Microsoft YaHei",
            ]
            .into_iter()
            .find(|name| installed.iter().any(|f| f == name));

            let theme = Theme::global_mut(cx);
            if let Some(font) = preferred_ui_font {
                theme.font_family = font.into();
            }
            theme.window_radius = px(10.0);
            theme.colors.window_border = c(BORDER_SUBTLE);
        }

        let bounds = Bounds::centered(None, size(px(1320.0), px(860.0)), cx);
        let opts = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            window_min_size: Some(size(px(900.0), px(600.0))),
            is_movable: true,
            is_resizable: true,
            is_minimizable: true,
            app_id: Some("all-in-one".to_string()),
            window_background: WindowBackgroundAppearance::Transparent,
            window_decorations: Some(WindowDecorations::Client),
            titlebar: Some(gpui::TitlebarOptions {
                title: Some("All-in-One".into()),
                appears_transparent: true,
                ..Default::default()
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
