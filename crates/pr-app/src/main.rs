//! Program entry (native desktop and `wasm32` browser PWA).

// No console window behind the app on Windows release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(not(target_arch = "wasm32"))]
fn main() -> eframe::Result {
    use eframe::egui::ViewportBuilder;
    use pr_app::app::CalcApp;
    use pr_app::cli;

    let args = match cli::parse(std::env::args().skip(1)) {
        Ok(args) => args,
        Err(message) => {
            eprintln!("{message}\n{}", cli::USAGE);
            std::process::exit(2);
        }
    };
    let options = eframe::NativeOptions {
        viewport: ViewportBuilder::default()
            .with_title("PR Fire Support")
            .with_inner_size(args.window.unwrap_or([1280.0, 820.0]))
            .with_min_inner_size([360.0, 180.0]),
        // Scripted runs must not move the user's remembered window.
        persist_window: args.window.is_none() && args.screenshot.is_none(),
        ..Default::default()
    };
    eframe::run_native(
        "pr-fire-support",
        options,
        Box::new(move |creation| Ok(Box::new(CalcApp::new(creation, args)?))),
    )
}

#[cfg(target_arch = "wasm32")]
fn main() {
    wasm_bindgen_futures::spawn_local(async {
        pr_app::web::start("pr_fire_support_canvas").await;
    });
}
