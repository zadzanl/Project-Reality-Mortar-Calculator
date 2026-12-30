//! Decoding `.prmap` archives and loading one asynchronously via [`MapProvider`].

use std::collections::HashSet;
use std::io::Cursor;
#[cfg(not(target_arch = "wasm32"))]
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender, TryRecvError};
use std::sync::{Arc, Mutex};

use eframe::egui::{ColorImage, Context};
#[cfg(not(target_arch = "wasm32"))]
use pr_assets::{discover_maps_dir, user_maps_dir, DirMapProvider};
use pr_assets::{decode_dsm, decode_roads, MapPack, MapProvider};
use pr_core::{DsmGrid, Heightmap, MapCatalog, MapInfo, RoadGrid};

use crate::buildings::buildings_image;
use crate::contours::contour_image;

/// Contour overlays are never larger than this on a side, so that their
/// one-pixel lines survive being shrunk to fit the window.
const MAX_CONTOUR_PIXELS: usize = 1024;

pub struct LoadedMap {
    pub name: String,
    pub info: MapInfo,
    pub ground: Heightmap,
    pub minimap: ColorImage,
    pub contours: ColorImage,
    pub dsm: Option<DsmGrid>,
    pub buildings: Option<ColorImage>,
    pub roads: Option<RoadGrid>,
    pub roads_note: Option<String>,
}

/// Auto-discover a desktop map directory (`--maps`, exe dir, macOS `.app`
/// `Contents/Resources`, CWD, or OS app-data directory).
#[cfg(not(target_arch = "wasm32"))]
pub fn find_maps_dir(explicit: Option<&Path>) -> Option<PathBuf> {
    discover_maps_dir(explicit)
}

/// Default per-user app-data folder for dropping `.prmap` packs.
#[cfg(not(target_arch = "wasm32"))]
pub fn default_user_maps_dir() -> Option<PathBuf> {
    user_maps_dir()
}

/// Maps the game catalog knows that are also provided by `provider`, in catalog order.
pub fn available_maps(provider: &dyn MapProvider, catalog: &MapCatalog) -> Vec<String> {
    let present: HashSet<String> = provider.list_maps().into_iter().collect();
    catalog
        .maps
        .keys()
        .filter(|name| present.contains(*name))
        .cloned()
        .collect()
}

/// Hard ceiling on decoded minimap dimensions (PR minimaps are <= 2048 px) so
/// `pixels` + `image-webp` internal RGBA buffer + `ColorImage` stay well bounded.
const MAX_MINIMAP_DIM: u32 = 4096;
/// Hard ceiling on WebP metadata/output bytes (64 MiB = 4096×4096 RGBA).
const MAX_WEBP_MEMORY_BYTES: usize = 64 * 1024 * 1024;

fn decode_webp(bytes: &[u8]) -> Result<ColorImage, String> {
    let fail = |error: image_webp::DecodingError| format!("map image: {error}");
    let mut decoder = image_webp::WebPDecoder::new(Cursor::new(bytes)).map_err(fail)?;
    decoder.set_memory_limit(MAX_WEBP_MEMORY_BYTES);
    let (width, height) = decoder.dimensions();
    if width == 0 || height == 0 || width > MAX_MINIMAP_DIM || height > MAX_MINIMAP_DIM {
        return Err(format!(
            "map image dimensions {width}x{height} exceed limit ({MAX_MINIMAP_DIM}x{MAX_MINIMAP_DIM})"
        ));
    }
    let size = [width as usize, height as usize];
    let length = decoder.output_buffer_size().ok_or("map image is too large")?;
    if length > MAX_WEBP_MEMORY_BYTES {
        return Err("map image exceeds memory limit".to_owned());
    }
    let mut pixels = vec![0; length];
    decoder.read_image(&mut pixels).map_err(fail)?;
    Ok(if decoder.has_alpha() {
        ColorImage::from_rgba_unmultiplied(size, &pixels)
    } else {
        ColorImage::from_rgb(size, &pixels)
    })
}

/// Whether the terrain picture is mostly dark, so overlays need light lines.
fn mostly_dark(image: &ColorImage) -> bool {
    // A prime step visits every column of the picture in turn.
    let sampled = image.pixels().iter().step_by(61);
    let (total, count) = sampled.fold((0_u64, 0_u64), |(total, count), p| {
        let tenths = 3 * u64::from(p.r()) + 6 * u64::from(p.g()) + u64::from(p.b());
        (total + tenths, count + 1)
    });
    total < count * 10 * 110
}

/// Pure, platform-agnostic decode of raw `.prmap` bytes into textures + terrain.
pub fn decode_loaded_map(name: &str, info: &MapInfo, bytes: &[u8]) -> Result<LoadedMap, String> {
    decode_loaded_map_with_dsm(name, info, bytes, None)
}

/// Pure, platform-agnostic decode of raw `.prmap` bytes plus an optional `.prdsm` sidecar.
///
/// Corrupt or mismatched-extent `.prdsm` sidecars degrade cleanly to `dsm: None`
/// without blocking loading the `.prmap`.
pub fn decode_loaded_map_with_dsm(
    name: &str,
    info: &MapInfo,
    bytes: &[u8],
    dsm_bytes: Option<&[u8]>,
) -> Result<LoadedMap, String> {
    decode_loaded_map_with_roads(name, info, bytes, dsm_bytes, None)
}

/// Pure, platform-agnostic decode of raw `.prmap` bytes plus optional `.prdsm` and `.prroad` sidecars.
///
/// Corrupt or mismatched-extent `.prdsm` and `.prroad` sidecars degrade cleanly to
/// `None` without blocking loading the `.prmap`; `.prroad` failures also populate
/// `roads_note` so the caller can surface why road routing is unavailable.
pub fn decode_loaded_map_with_roads(
    name: &str,
    info: &MapInfo,
    bytes: &[u8],
    dsm_bytes: Option<&[u8]>,
    roads_bytes: Option<&[u8]>,
) -> Result<LoadedMap, String> {
    let label = |error: &dyn std::fmt::Display| format!("{name}.prmap: {error}");
    let pack = MapPack::decode(bytes).map_err(|e| label(&e))?;
    let minimap = decode_webp(&pack.minimap).map_err(|e| label(&e))?;
    let ground = Heightmap::new(pack.resolution, info.size, info.height_scale, pack.heights)
        .map_err(|e| label(&e))?
        .with_water_level(info.water_level);
    let pixels = minimap.width().min(MAX_CONTOUR_PIXELS);
    let contours = contour_image(&ground, pixels, mostly_dark(&minimap));

    let (dsm, buildings) = match dsm_bytes {
        Some(raw) => match decode_dsm(raw) {
            Ok(grid) => {
                let extent = f64::from(grid.grid_size()) * grid.cell_size_m();
                if (extent - info.size).abs() <= 1e-3 {
                    let img = buildings_image(&grid);
                    (Some(grid), Some(img))
                } else {
                    eprintln!(
                        "warning: ignoring {name}.prdsm (extent {extent:.1} m != map size {:.1} m)",
                        info.size
                    );
                    (None, None)
                }
            }
            Err(err) => {
                eprintln!("warning: ignoring corrupt {name}.prdsm: {err}");
                (None, None)
            }
        },
        None => (None, None),
    };

    let (roads, roads_note) = match roads_bytes {
        Some(raw) => match decode_roads(raw) {
            Ok(grid) => {
                let extent = grid.map_extent_m();
                if (extent - info.size).abs() <= 1e-3 {
                    (Some(grid), None)
                } else {
                    let note = format!(
                        "ignoring {name}.prroad (extent {extent:.1} m != map size {:.1} m)",
                        info.size
                    );
                    eprintln!("warning: {note}");
                    (None, Some(note))
                }
            }
            Err(err) => {
                let note = format!("ignoring corrupt {name}.prroad: {err}");
                eprintln!("warning: {note}");
                (None, Some(note))
            }
        },
        None => (None, None),
    };

    Ok(LoadedMap {
        name: name.to_owned(),
        info: info.clone(),
        ground,
        minimap,
        contours,
        dsm,
        buildings,
        roads,
        roads_note,
    })
}

/// Synchronous desktop helper for tests and scripts.
#[cfg(not(target_arch = "wasm32"))]
pub fn load_map(folder: &Path, name: &str, info: &MapInfo) -> Result<LoadedMap, String> {
    let provider = DirMapProvider::new(folder.to_path_buf());
    let bytes = provider.read_pack_sync(name)?;
    let dsm = match provider.read_dsm_sync(name) {
        Ok(opt) => opt,
        Err(err) => {
            eprintln!("warning: skipping {name}.prdsm: {err}");
            None
        }
    };
    let (roads, roads_err) = match provider.read_roads_sync(name) {
        Ok(opt) => (opt, None),
        Err(err) => {
            let note = format!("skipping {name}.prroad: {err}");
            eprintln!("warning: {note}");
            (None, Some(note))
        }
    };
    let mut loaded = decode_loaded_map_with_roads(
        name,
        info,
        &bytes,
        dsm.as_deref(),
        roads.as_deref(),
    )?;
    if loaded.roads_note.is_none() {
        loaded.roads_note = roads_err;
    }
    Ok(loaded)
}

struct PendingLoad {
    pack: Option<Result<Vec<u8>, String>>,
    /// `None` = still loading; `Some(opt)` = finished (`None` when absent/failed).
    dsm: Option<Option<Vec<u8>>>,
    /// `None` = still loading; `Some(res)` = finished (`Ok(None)` when absent).
    roads: Option<Result<Option<Vec<u8>>, String>>,
    sent: bool,
    sender: Option<Sender<Result<LoadedMap, String>>>,
}

enum ReadyWork {
    Error(String, Sender<Result<LoadedMap, String>>),
    Decode(
        Vec<u8>,
        Option<Vec<u8>>,
        Result<Option<Vec<u8>>, String>,
        Sender<Result<LoadedMap, String>>,
    ),
}

fn try_finish_load(
    state: &Arc<Mutex<PendingLoad>>,
    context: &Context,
    map_name: &str,
    info: &MapInfo,
) {
    // Take payloads while holding the lock, then drop the guard before decoding/sending
    // so synchronous providers (e.g. MemoryMapProvider) can never deadlock.
    let work = {
        let Ok(mut pending) = state.lock() else {
            return;
        };
        if pending.sent {
            return;
        }
        if matches!(&pending.pack, Some(Err(_))) {
            pending.sent = true;
            let err = match pending.pack.take() {
                Some(Err(err)) => err,
                _ => return,
            };
            let Some(sender) = pending.sender.take() else {
                return;
            };
            Some(ReadyWork::Error(err, sender))
        } else if pending.pack.is_some() && pending.dsm.is_some() && pending.roads.is_some() {
            pending.sent = true;
            let Some(Ok(pack)) = pending.pack.take() else {
                return;
            };
            let Some(dsm) = pending.dsm.take() else {
                return;
            };
            let Some(roads) = pending.roads.take() else {
                return;
            };
            let Some(sender) = pending.sender.take() else {
                return;
            };
            Some(ReadyWork::Decode(pack, dsm, roads, sender))
        } else {
            None
        }
    };

    if let Some(work) = work {
        let (sender, outcome) = match work {
            ReadyWork::Error(err, sender) => (sender, Err(err)),
            ReadyWork::Decode(pack, dsm, roads, sender) => {
                let (roads_bytes, roads_err) = match roads {
                    Ok(opt) => (opt, None),
                    Err(err) => {
                        let note = format!("skipping {map_name}.prroad: {err}");
                        eprintln!("warning: {note}");
                        (None, Some(note))
                    }
                };
                let mut decoded = decode_loaded_map_with_roads(
                    map_name,
                    info,
                    &pack,
                    dsm.as_deref(),
                    roads_bytes.as_deref(),
                );
                if let Ok(loaded) = &mut decoded {
                    if loaded.roads_note.is_none() {
                        loaded.roads_note = roads_err;
                    }
                }
                (sender, decoded)
            }
        };
        // Nobody is listening if another map was picked meanwhile.
        let _ = sender.send(outcome);
        context.request_repaint();
    }
}

/// Loads one map at a time through a [`MapProvider`]; a newer request wins.
#[derive(Default)]
pub struct Loader {
    pending: Option<Receiver<Result<LoadedMap, String>>>,
}

impl Loader {
    pub fn start(
        &mut self,
        context: &Context,
        provider: &Arc<dyn MapProvider>,
        name: String,
        info: MapInfo,
    ) {
        let (sender, receiver) = channel();
        let state = Arc::new(Mutex::new(PendingLoad {
            pack: None,
            dsm: None,
            roads: None,
            sent: false,
            sender: Some(sender),
        }));

        let pack_state = Arc::clone(&state);
        let pack_ctx = context.clone();
        let pack_name = name.clone();
        let pack_info = info.clone();
        provider.load_pack(
            &name,
            Box::new(move |raw| {
                {
                    if let Ok(mut pending) = pack_state.lock() {
                        pending.pack = Some(raw);
                    }
                }
                try_finish_load(&pack_state, &pack_ctx, &pack_name, &pack_info);
            }),
        );

        let dsm_state = Arc::clone(&state);
        let dsm_ctx = context.clone();
        let dsm_name = name.clone();
        let dsm_info = info.clone();
        provider.load_dsm(
            &name,
            Box::new(move |raw| {
                let opt = match raw {
                    Ok(opt) => opt,
                    Err(err) => {
                        eprintln!("warning: skipping {dsm_name}.prdsm: {err}");
                        None
                    }
                };
                {
                    if let Ok(mut pending) = dsm_state.lock() {
                        pending.dsm = Some(opt);
                    }
                }
                try_finish_load(&dsm_state, &dsm_ctx, &dsm_name, &dsm_info);
            }),
        );

        let roads_state = Arc::clone(&state);
        let roads_ctx = context.clone();
        let roads_name = name.clone();
        let roads_info = info;
        provider.load_roads(
            &name,
            Box::new(move |raw| {
                {
                    if let Ok(mut pending) = roads_state.lock() {
                        pending.roads = Some(raw);
                    }
                }
                try_finish_load(&roads_state, &roads_ctx, &roads_name, &roads_info);
            }),
        );

        self.pending = Some(receiver);
    }

    pub fn is_loading(&self) -> bool {
        self.pending.is_some()
    }

    pub fn poll(&mut self) -> Option<Result<LoadedMap, String>> {
        let outcome = match self.pending.as_ref()?.try_recv() {
            Ok(outcome) => outcome,
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => Err("the map loader stopped".to_owned()),
        };
        self.pending = None;
        Some(outcome)
    }
}
