//! Program entry (native desktop and `wasm32` browser PWA).

// No console window behind the app on Windows release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(not(target_arch = "wasm32"))]
fn load_window_icon() -> Option<eframe::egui::IconData> {
    let bytes = include_bytes!("../assets/icon.png");
    let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes.as_slice()));
    decoder.set_transformations(png::Transformations::ALPHA);
    let mut reader = decoder.read_info().ok()?;
    let mut rgba = vec![0; reader.output_buffer_size()];
    let info = reader.next_frame(&mut rgba).ok()?;
    rgba.truncate(info.buffer_size());
    Some(eframe::egui::IconData {
        rgba,
        width: info.width,
        height: info.height,
    })
}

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
    let mut viewport = ViewportBuilder::default()
        .with_title("PR Fire Support")
        .with_inner_size(args.window.unwrap_or([1280.0, 820.0]))
        .with_min_inner_size([360.0, 180.0]);
    if let Some(icon) = load_window_icon() {
        viewport = viewport.with_icon(icon);
    }
    let options = eframe::NativeOptions {
        viewport,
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

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::load_window_icon;

    #[test]
    fn bundled_window_icon_decodes_to_128px_rgba() {
        let icon = load_window_icon().expect("bundled icon.png decodes");
        assert_eq!((icon.width, icon.height), (128, 128));
        assert_eq!(icon.rgba.len(), 128 * 128 * 4);
    }
}

#[cfg(target_arch = "wasm32")]
fn main() {
    wasm_bindgen_futures::spawn_local(async {
        pr_app::web::start("pr_fire_support_canvas").await;
    });
}
