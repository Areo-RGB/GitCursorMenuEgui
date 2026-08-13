#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use eframe::egui;
use git_cursor_menu_egui::app::AppState;
use git_cursor_menu_egui::operations::spawn_worker;
use git_cursor_menu_egui::platform::{self, StartOutcome};
use std::error::Error;
use std::sync::mpsc;
use std::sync::Arc;

const WINDOW_WIDTH: f32 = 560.0;
const WINDOW_HEIGHT: f32 = 460.0;

fn main() -> Result<(), Box<dyn Error>> {
    let runtime = match platform::start()
        .map_err(|error| std::io::Error::other(format!("Platform startup failed: {error}")))?
    {
        StartOutcome::Started(runtime) => runtime,
        StartOutcome::AlreadyRunning => return Ok(()),
    };

    let repaint = runtime.repaint.clone();
    let (request_tx, request_rx) = mpsc::channel();
    let (operation_event_tx, operation_event_rx) = mpsc::channel();
    let worker = spawn_worker(request_rx, operation_event_tx, repaint);
    let app = AppState::new(runtime, request_tx, operation_event_rx, worker);

    let native_options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Git Cursor Menu")
            .with_inner_size([WINDOW_WIDTH, WINDOW_HEIGHT])
            .with_min_inner_size([440.0, 280.0])
            .with_resizable(false)
            .with_decorations(false)
            .with_taskbar(false)
            .with_visible(false)
            .with_active(false)
            .with_always_on_top()
            .with_app_id("GitCursorMenuEgui")
            .with_icon(application_icon()),
        persist_window: false,
        ..Default::default()
    };

    eframe::run_native(
        "Git Cursor Menu",
        native_options,
        Box::new(move |creation_context| {
            let mut app = app;
            app.register_context(&creation_context.egui_ctx);
            Ok(Box::new(app))
        }),
    )
    .map_err(|error| std::io::Error::other(format!("The egui event loop failed: {error}")))?;
    Ok(())
}

fn application_icon() -> Arc<egui::IconData> {
    let image = image::load_from_memory(include_bytes!("../assets/codex_cursor_menu.ico"))
        .expect("embedded icon must decode")
        .into_rgba8();
    let (width, height) = image.dimensions();
    Arc::new(egui::IconData {
        rgba: image.into_raw(),
        width,
        height,
    })
}
