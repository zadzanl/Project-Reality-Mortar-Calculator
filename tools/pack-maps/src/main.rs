//! Maintainer CLI: pack extracted map folders (`<input>/<map>/`) into
//! `packed_maps/<map>.prmap` + `packed_maps/manifest.json`.
//!
//! Only maps listed in `data/maps.toml` are packed. With `--game`, heightmaps
//! come from the installed game, so a patched map is never packed stale.
//!
//!     cargo run --release -p pack-maps -- --input <dir>
//!         [--game "C:/.../Project Reality BF2"] [--out packed_maps] [--quality 75] [map ...]
//!     cargo run --release -p pack-maps -- --manifest-only [--out packed_maps]
//!     cargo run --release -p pack-maps -- --extract-dsm --game "C:/.../Project Reality BF2" [--out packed_maps] [map ...]
//!     cargo run --release -p pack-maps -- --extract-roads --game "C:/.../Project Reality BF2" [--out packed_maps] [map ...]
//!
//! The WebP encoder is C (libwebp), so building this tool needs a C compiler.
//! The calculator itself does not.

use std::error::Error;
use std::fs::{self, File};
use std::io::{BufReader, Read};
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;

use flate2::read::GzDecoder;
use pr_assets::{pretty_map_name, MapManifest, MapManifestEntry, MapPack};
use pr_core::{pr_grid_offset, pr_grid_scale, MapCatalog, MapInfo};
use serde::Deserialize;

mod colmesh;
mod dod;
mod dsm;
mod roads;

type Result<T> = std::result::Result<T, Box<dyn Error>>;
/// A packed map's report line and size, or why it failed.
type Outcome = std::result::Result<(String, usize), String>;

/// Minimap pixels are compared with their neighbours this far to either side.
const LINE_NEIGHBOUR: usize = 4;

struct Args {
    input: Option<PathBuf>,
    out: PathBuf,
    game: Option<PathBuf>,
    quality: f32,
    manifest_only: bool,
    extract_dod: bool,
    extract_dsm: bool,
    extract_roads: bool,
    only: Vec<String>,
}

#[derive(Deserialize)]
struct HeightmapJson {
    resolution: usize,
    data: Vec<u16>,
}

struct Image {
    width: usize,
    height: usize,
    rgb: Vec<u8>,
}

fn parse_args() -> Result<Args> {
    let mut args = Args {
        input: None,
        out: PathBuf::from("packed_maps"),
        game: None,
        quality: 75.0,
        manifest_only: false,
        extract_dod: false,
        extract_dsm: false,
        extract_roads: false,
        only: Vec::new(),
    };
    let mut out_set = false;
    let mut input = std::env::args().skip(1);
    while let Some(arg) = input.next() {
        if arg == "--manifest-only" {
            args.manifest_only = true;
            continue;
        }
        if arg == "--extract-dod" {
            args.extract_dod = true;
            continue;
        }
        if arg == "--extract-dsm" {
            args.extract_dsm = true;
            continue;
        }
        if arg == "--extract-roads" {
            args.extract_roads = true;
            continue;
        }
        let mut value = || input.next().ok_or_else(|| format!("{arg} needs a value"));
        match arg.as_str() {
            "--input" | "--maps" => args.input = Some(value()?.into()),
            "--out" => {
                args.out = value()?.into();
                out_set = true;
            }
            "--game" => args.game = Some(value()?.into()),
            "--quality" => args.quality = value()?.parse()?,
            flag if flag.starts_with("--") => return Err(format!("unknown option {flag}").into()),
            map => args.only.push(map.to_owned()),
        }
    }
    let mode_count = usize::from(args.manifest_only)
        + usize::from(args.extract_dod)
        + usize::from(args.extract_dsm)
        + usize::from(args.extract_roads);
    if mode_count > 1 {
        return Err(
            "--manifest-only, --extract-dod, --extract-dsm, and --extract-roads are mutually exclusive"
                .into(),
        );
    }
    if args.extract_dod {
        if !out_set {
            args.out = PathBuf::from("data/dod_layers.bin");
        }
        if args.game.is_none() {
            return Err("--extract-dod requires --game <PR BF2 install dir>".into());
        }
        return Ok(args);
    }
    if args.extract_dsm {
        if args.input.is_some() {
            return Err("--extract-dsm cannot be combined with --input".into());
        }
        if args.game.is_none() {
            return Err("--extract-dsm requires --game <PR BF2 install dir>".into());
        }
        return Ok(args);
    }
    if args.extract_roads {
        if args.input.is_some() {
            return Err("--extract-roads cannot be combined with --input".into());
        }
        if args.game.is_none() {
            return Err("--extract-roads requires --game <PR BF2 install dir>".into());
        }
        return Ok(args);
    }
    if !args.manifest_only && args.input.is_none() {
        return Err(
            "missing --input <dir> (or pass --manifest-only / --extract-dod / --extract-dsm / --extract-roads)"
                .into(),
        );
    }
    Ok(args)
}

fn repo_heights(folder: &Path) -> Result<HeightmapJson> {
    let file = File::open(folder.join("heightmap.json.gz"))?;
    let mut json = String::new();
    GzDecoder::new(file).read_to_string(&mut json)?;
    Ok(serde_json::from_str(&json)?)
}

/// `heightmapprimary.raw` from the installed level, if the map is installed.
pub(crate) fn game_heights(game: &Path, map: &str) -> Result<Option<Vec<u16>>> {
    let archive = game.join("mods/pr/levels").join(map).join("server.zip");
    if !archive.is_file() {
        return Ok(None);
    }
    let mut zip = zip::ZipArchive::new(BufReader::new(File::open(archive)?))?;
    let name = zip
        .file_names()
        .filter_map(std::result::Result::ok)
        .find(|name| name.eq_ignore_ascii_case("heightmapprimary.raw"))
        .map(std::borrow::Cow::into_owned)
        .ok_or("level has no heightmapprimary.raw")?;
    let raw = dod::read_zip_bytes_capped(&mut zip, &name, dod::MAX_ZIP_ENTRY_BYTES)?
        .ok_or("level has no heightmapprimary.raw")?;
    let (pairs, rem) = raw.as_chunks::<2>();
    if !rem.is_empty() {
        return Err("heightmapprimary.raw has odd byte length".into());
    }
    let heights = pairs.iter().map(|&pair| u16::from_le_bytes(pair)).collect();
    Ok(Some(heights))
}

fn read_png(path: &Path) -> Result<Image> {
    let mut decoder = png::Decoder::new(BufReader::new(File::open(path)?));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info()?;
    let mut pixels = vec![0; reader.output_buffer_size()];
    let info = reader.next_frame(&mut pixels)?;
    pixels.truncate(info.buffer_size());
    let rgb = match info.color_type {
        png::ColorType::Rgb => pixels,
        png::ColorType::Rgba => {
            let (texels, _) = pixels.as_chunks::<4>();
            texels.iter().flat_map(|&[r, g, b, _]| [r, g, b]).collect()
        }
        png::ColorType::Grayscale => pixels.iter().flat_map(|&g| [g, g, g]).collect(),
        png::ColorType::GrayscaleAlpha => {
            let (texels, _) = pixels.as_chunks::<2>();
            texels.iter().flat_map(|&[g, _]| [g, g, g]).collect()
        }
        png::ColorType::Indexed => return Err("palette did not expand".into()),
    };
    Ok(Image {
        width: info.width as usize,
        height: info.height as usize,
        rgb,
    })
}

/// How much more the minimap changes on the expected grid lines than halfway
/// between them. Near 1 means the lines are not where the app will draw them.
fn grid_line_contrast(image: &Image) -> f64 {
    let size = image.width.min(image.height);
    if size < 2 * LINE_NEIGHBOUR + 3 {
        return 0.0;
    }
    let luma = |x: usize, y: usize| {
        let at = (y * image.width + x) * 3;
        f64::from(image.rgb[at]) + f64::from(image.rgb[at + 1]) + f64::from(image.rgb[at + 2])
    };
    // Change across column (or row) `p`, sampled along the other axis.
    let edge = |p: usize, vertical: bool| {
        if p < LINE_NEIGHBOUR || p + LINE_NEIGHBOUR >= size {
            return 0.0;
        }
        let samples = (0..size).step_by(7);
        let count = samples.clone().count();
        if count == 0 {
            return 0.0;
        }
        let total: f64 = samples
            .map(|other| {
                let at = |q: usize| if vertical { luma(q, other) } else { luma(other, q) };
                (at(p) - 0.5 * (at(p - LINE_NEIGHBOUR) + at(p + LINE_NEIGHBOUR))).abs()
            })
            .sum();
        total / count as f64
    };
    let offset = pr_grid_offset(size as f64);
    let cell = pr_grid_scale(size as f64);
    let strength = |shift: f64| -> f64 {
        (1..13)
            .flat_map(|line| [true, false].map(|vertical| (line, vertical)))
            .map(|(line, vertical)| {
                let raw = (offset + (f64::from(line) + shift) * cell).round();
                if !raw.is_finite() || raw < 0.0 {
                    return 0.0;
                }
                let centre = (raw as usize).min(size - 1);
                let lo = centre.saturating_sub(1);
                let hi = (centre + 1).min(size - 1);
                (lo..=hi)
                    .map(|p| edge(p, vertical))
                    .fold(0.0, f64::max)
            })
            .sum()
    };
    strength(0.0) / strength(0.5).max(1e-9)
}

fn pack_map(args: &Args, name: &str, info: &MapInfo) -> Result<(MapPack, f64, bool)> {
    let input_dir = args
        .input
        .as_deref()
        .ok_or("missing --input <dir> for packing")?;
    let folder = input_dir.join(name);
    let repo = repo_heights(&folder)?;
    let mut heights = repo.data;
    let mut refreshed = false;
    if let Some(game) = &args.game {
        if let Some(installed) = game_heights(game, name)? {
            refreshed = installed != heights;
            heights = installed;
        }
    }
    if repo.resolution != info.resolution || heights.len() != info.resolution * info.resolution {
        return Err(format!(
            "heightmap is {0}x{0}, data/maps.toml says {1}",
            repo.resolution, info.resolution
        )
        .into());
    }

    let image = read_png(&folder.join("minimap.png"))?;
    let encoder = webp::Encoder::from_rgb(
        &image.rgb,
        u32::try_from(image.width)?,
        u32::try_from(image.height)?,
    );
    let pack = MapPack {
        resolution: info.resolution,
        heights,
        minimap: encoder.encode(args.quality).to_vec(),
    };
    Ok((pack, grid_line_contrast(&image), refreshed))
}

/// Pack and write one map; returns its report line and size in bytes.
fn pack_and_write(args: &Args, name: &str, info: &MapInfo) -> Result<(String, usize)> {
    let (pack, contrast, refreshed) = pack_map(args, name, info)?;
    let bytes = pack.encode()?;
    fs::write(args.out.join(format!("{name}.prmap")), &bytes)?;
    let note = if refreshed { "  heightmap refreshed from game" } else { "" };
    let line = format!("{name}: {} KB, grid {contrast:.1}{note}", bytes.len() / 1024);
    Ok((line, bytes.len()))
}

/// One map per thread at a time; results come back in catalog order.
fn pack_all(args: &Args, jobs: &[(&String, &MapInfo)]) -> Vec<Outcome> {
    let next = AtomicUsize::new(0);
    let threads = thread::available_parallelism().map_or(1, NonZeroUsize::get);
    let mut done: Vec<(usize, Outcome)> = thread::scope(|scope| {
        let workers: Vec<_> = (0..threads.min(jobs.len()))
            .map(|_| {
                scope.spawn(|| {
                    let mut finished = Vec::new();
                    loop {
                        let index = next.fetch_add(1, Ordering::Relaxed);
                        let Some(&(name, info)) = jobs.get(index) else {
                            break finished;
                        };
                        let outcome = pack_and_write(args, name, info)
                            .map_err(|error| format!("{name}: {error}"));
                        finished.push((index, outcome));
                    }
                })
            })
            .collect();
        workers
            .into_iter()
            .flat_map(|worker| worker.join().expect("packing thread panicked"))
            .collect()
    });
    done.sort_by_key(|(index, _)| *index);
    done.into_iter().map(|(_, outcome)| outcome).collect()
}

pub(crate) fn write_manifest(out: &Path, catalog: &MapCatalog) -> Result<usize> {
    let mut entries = Vec::new();
    for (id, info) in &catalog.maps {
        let path = out.join(format!("{id}.prmap"));
        if let Ok(meta) = fs::metadata(&path) {
            if meta.is_file() {
                let dsm_bytes = fs::metadata(out.join(format!("{id}.prdsm")))
                    .ok()
                    .filter(|m| m.is_file())
                    .map(|m| m.len());
                let roads_bytes = fs::metadata(out.join(format!("{id}.prroad")))
                    .ok()
                    .filter(|m| m.is_file())
                    .map(|m| m.len());
                entries.push(MapManifestEntry {
                    id: id.clone(),
                    name: pretty_map_name(id),
                    size: info.size.round() as u32,
                    bytes: meta.len(),
                    dsm_bytes,
                    roads_bytes,
                });
            }
        }
    }
    let count = entries.len();
    let manifest = MapManifest::new(entries);
    let json = manifest.to_json_pretty()?;
    fs::write(out.join("manifest.json"), format!("{json}\n"))?;
    Ok(count)
}

fn main() -> Result<()> {
    let args = parse_args()?;
    let catalog = MapCatalog::load_default()?;
    if let Some(unknown) = args.only.iter().find(|name| catalog.get(name).is_none()) {
        return Err(format!("{unknown} is not in data/maps.toml").into());
    }
    if args.extract_dod {
        let game = args.game.as_deref().ok_or("missing --game")?;
        return dod::extract_all(game, &args.out, &catalog);
    }
    if args.extract_dsm {
        let game = args.game.as_deref().ok_or("missing --game")?;
        return dsm::extract_dsm_all(game, &args.out, &catalog, &args.only);
    }
    if args.extract_roads {
        let game = args.game.as_deref().ok_or("missing --game")?;
        return roads::extract_roads_all(game, &args.out, &catalog, &args.only);
    }

    fs::create_dir_all(&args.out)?;

    if args.manifest_only {
        let count = write_manifest(&args.out, &catalog)?;
        println!(
            "wrote {}/manifest.json ({count} maps)",
            args.out.display()
        );
        return Ok(());
    }

    let jobs: Vec<(&String, &MapInfo)> = catalog
        .maps
        .iter()
        .filter(|(name, _)| args.only.is_empty() || args.only.contains(name))
        .collect();
    let (mut packed, mut total, mut failed) = (0usize, 0usize, Vec::new());
    for outcome in pack_all(&args, &jobs) {
        match outcome {
            Ok((line, size)) => {
                println!("{line}");
                packed += 1;
                total += size;
            }
            Err(error) => failed.push(error),
        }
    }
    if !failed.is_empty() {
        return Err(format!("failed (manifest not updated):\n  {}", failed.join("\n  ")).into());
    }
    let indexed = write_manifest(&args.out, &catalog)?;
    println!(
        "packed {packed} maps, {:.1} MB (manifest: {indexed} maps)",
        total as f64 / 1e6
    );
    Ok(())
}
