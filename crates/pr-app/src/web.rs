//! Browser / Offline PWA startup (`wasm32-unknown-unknown`).
//!
//! Fetches `packed_maps/manifest.json`, bridges CSS `env(safe-area-inset-*)`
//! into [`SafeInsets`], and launches `eframe::WebRunner` on the full-viewport
//! `<canvas>`.

use std::sync::Arc;

use eframe::wasm_bindgen::JsCast;
use eframe::wasm_bindgen::closure::Closure;
use pr_assets::{FetchMapProvider, MapProvider};

use crate::app::{CalcApp, SafeInsets};
use crate::cli::Args;

const MAPS_BASE_URL: &str = "./packed_maps";

/// Keep the browser's normal context menu available on the full-screen canvas.
///
/// eframe 0.38 installs an unconditional bubbling `contextmenu` listener. Stop
/// that listener in the capture phase without preventing the browser default.
/// The PWA consequently uses Delete/Backspace and the visible remove button for
/// target removal; a target-aware browser menu would require a fragile DOM/Rust
/// coordinate bridge.
fn allow_browser_context_menu(canvas: &web_sys::HtmlCanvasElement) {
    let callback = Closure::wrap(Box::new(move |event: web_sys::MouseEvent| {
        event.stop_immediate_propagation();
    }) as Box<dyn FnMut(web_sys::MouseEvent)>);
    if canvas
        .add_event_listener_with_callback_and_bool(
        "contextmenu",
        callback.as_ref().unchecked_ref(),
        true,
    )
    .is_ok()
    {
        callback.forget();
    }
}

/// Read CSS `--sat`/`--sar`/`--sab`/`--sal` (mapped to `env(safe-area-inset-*)`)
/// from `:root` so the HUD and bottom sheet clear iOS notches and home bars.
pub fn read_safe_insets() -> SafeInsets {
    let Some(window) = web_sys::window() else {
        return SafeInsets::default();
    };
    let Some(document) = window.document() else {
        return SafeInsets::default();
    };
    let Some(root) = document.document_element() else {
        return SafeInsets::default();
    };
    let Ok(Some(style)) = window.get_computed_style(&root) else {
        return SafeInsets::default();
    };
    let px = |prop: &str| -> f32 {
        style
            .get_property_value(prop)
            .ok()
            .and_then(|val| val.trim().trim_end_matches("px").parse::<f32>().ok())
            .filter(|v| v.is_finite() && *v >= 0.0)
            .unwrap_or(0.0)
    };
    SafeInsets {
        top: px("--sat"),
        right: px("--sar"),
        bottom: px("--sab"),
        left: px("--sal"),
    }
}

fn hide_loading_banner(document: &web_sys::Document) {
    if let Some(element) = document.get_element_by_id("loading") {
        element.remove();
    }
}

fn show_boot_error(document: &web_sys::Document, text: &str) {
    if let Some(element) = document.get_element_by_id("loading") {
        element.set_text_content(Some(text));
    }
}

/// Entry point spawned from `main()` on `wasm32`.
pub async fn start(canvas_id: &str) {
    let Some(window) = web_sys::window() else {
        return;
    };
    let Some(document) = window.document() else {
        return;
    };
    let Some(canvas) = document
        .get_element_by_id(canvas_id)
        .and_then(|e| e.dyn_into::<web_sys::HtmlCanvasElement>().ok())
    else {
        show_boot_error(&document, "Failed to find canvas element.");
        return;
    };

    allow_browser_context_menu(&canvas);

    let (provider, boot_notice): (Option<Arc<dyn MapProvider>>, Option<String>) =
        match FetchMapProvider::from_manifest_url(MAPS_BASE_URL).await {
            Ok(web_provider) => (Some(Arc::new(web_provider) as Arc<dyn MapProvider>), None),
            Err(error) => (
                None,
                Some(format!("Map catalog unavailable ({error}).")),
            ),
        };

    let insets = read_safe_insets();
    let web_options = eframe::WebOptions::default();
    let runner = eframe::WebRunner::new();
    let started = runner
        .start(
            canvas,
            web_options,
            Box::new(move |creation| {
                let mut app = CalcApp::with_provider(creation, Args::default(), provider)?;
                app.set_safe_insets(insets);
                if let Some(notice) = boot_notice {
                    app.set_message(notice);
                }
                Ok(Box::new(app))
            }),
        )
        .await;

    match started {
        Ok(()) => hide_loading_banner(&document),
        Err(error) => show_boot_error(
            &document,
            &format!("Failed to start WebGL2 renderer: {error:?}"),
        ),
    }
}
