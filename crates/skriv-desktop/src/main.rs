#![cfg_attr(
    all(target_os = "windows", not(debug_assertions)),
    windows_subsystem = "windows"
)]

mod app;
mod i18n;
mod icons;
mod notifications;
mod theme;
mod updater;

use std::path::PathBuf;
use std::sync::Arc;

use gpui_kit::*;
use skriv_store::SkrivStore;
use skriv_sync::SkrivDesktopEngine;

fn data_dir() -> PathBuf {
    if let Ok(override_dir) = std::env::var("SKRIV_DATA_DIR") {
        return PathBuf::from(override_dir);
    }
    if let Ok(local_app) = std::env::var("LOCALAPPDATA") {
        return PathBuf::from(local_app).join("Skriv");
    }
    if let Ok(home) = std::env::var("HOME") {
        return PathBuf::from(home).join(".local/share/skriv");
    }
    PathBuf::from("./skriv-data")
}

fn main() {
    let rt = Arc::new(
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_stack_size(8 * 1024 * 1024)
            .enable_all()
            .build()
            .expect("tokio runtime"),
    );

    i18n::init();

    let data = data_dir();
    notifications::init(&data);

    let store = SkrivStore::open(data).expect("open skriv desktop store");
    let initial_pref = theme::ThemePreference::from_meta(
        store.get_meta("theme_mode").ok().flatten().as_deref(),
    );
    let initial_scale = store
        .get_meta("ui_scale")
        .ok()
        .flatten()
        .and_then(|v| v.parse::<f32>().ok())
        .map(theme::clamp_scale)
        .unwrap_or(1.0);

    let (tx, rx) = async_channel::unbounded();
    let engine = rt
        .block_on(SkrivDesktopEngine::start(store, tx, true))
        .expect("start SkrivDesktopEngine");

    let app_rt = rt.clone();
    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(move |cx| {
            gpui_kit::init(cx);
            theme::install(initial_pref != theme::ThemePreference::Light, cx);

            let bounds = Bounds::centered(None, size(px(1120.), px(760.)), cx);
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(740.), px(520.))),
                titlebar: Some(TitlebarOptions {
                    title: Some("Skriv".into()),
                    appears_transparent: true,
                    traffic_light_position: None,
                }),
                ..WindowOptions::default()
            };

            let engine_for_win = engine.clone();
            let rt_for_win = app_rt.clone();
            let rx_for_win = rx.clone();
            gpui_kit::open_window(options, cx, move |window, cx| {
                let resolved_dark = initial_pref.resolve_dark(window.appearance());
                theme::apply_mode(resolved_dark, Some(window), cx);
                theme::apply_scale(initial_scale, window, cx);
                cx.new(|cx| {
                    app::SkrivDesktopApp::new(
                        rt_for_win,
                        engine_for_win,
                        rx_for_win,
                        initial_pref,
                        initial_scale,
                        window,
                        cx,
                    )
                })
            })
            .detach_and_log_err(cx);
        });
}
