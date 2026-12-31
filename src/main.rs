//! moment: cuts and joins game clips, and makes them light enough for Discord.
#![windows_subsystem = "windows"]

mod app;
mod export;
mod ffmpeg;
mod player;
mod project;
mod reader;
mod report;
#[cfg(debug_assertions)]
mod script;
mod settings;
mod setup;
mod update;

use slint::winit_030::{EventResult, WinitWindowAccessor, winit};

#[allow(clippy::all)]
mod window {
    slint::include_modules!();
}
use window::{ClipItem, ExportStep, MainWindow, PieceItem, SetupStep, Theme, UpdateStep};

fn main() -> Result<(), slint::PlatformError> {
    report::note_panics();
    slint::BackendSelector::new()
        .backend_name("winit".into())
        .select()?;
    let window = MainWindow::new()?;
    let weak = slint::ComponentHandle::as_weak(&window);
    slint::ComponentHandle::window(&window).on_winit_window_event(move |_, event| {
        use winit::event::WindowEvent::{DroppedFile, HoveredFile, HoveredFileCancelled};
        if let DroppedFile(path) = event {
            app::add(vec![path.clone()], false);
        }
        if let DroppedFile(_) | HoveredFile(_) | HoveredFileCancelled = event
            && let Some(window) = weak.upgrade()
        {
            window.set_hovering(matches!(event, HoveredFile(_)));
        }
        EventResult::Propagate
    });
    app::start(
        &window,
        std::env::args_os().skip(1).map(Into::into).collect(),
    );
    let weak = slint::ComponentHandle::as_weak(&window);
    let _ = slint::invoke_from_event_loop(move || {
        if let Some(window) = weak.upgrade() {
            slint::ComponentHandle::window(&window)
                .with_winit_window(|window| window.set_theme(Some(winit::window::Theme::Dark)));
            #[cfg(debug_assertions)]
            script::start(&window);
        }
    });
    let result = slint::ComponentHandle::run(&window);
    app::finish();
    result
}
