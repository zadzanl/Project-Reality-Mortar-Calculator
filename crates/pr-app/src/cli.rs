//! Command-line options, mostly for shortcuts and scripted screenshots.

use std::path::PathBuf;

use pr_core::{parse_grid_ref, GridRef};

pub const USAGE: &str = "usage: pr-mortar [--maps DIR] [--map NAME] [--layer ID] \
    [--weapon ID] [--launcher GRID] [--target GRID]... [--size WIDTHxHEIGHT] [--compact] [--park-ring] [--buildings]";

#[derive(Debug, Default, Clone, PartialEq)]
pub struct Args {
    /// Folder holding `.prmap` files.
    pub maps_dir: Option<PathBuf>,
    pub map: Option<String>,
    pub layer: Option<String>,
    pub weapon: Option<String>,
    pub launcher: Option<GridRef>,
    pub targets: Vec<GridRef>,
    /// Initial window size in points.
    pub window: Option<[f32; 2]>,
    /// Start as the small always-on-top readout.
    pub compact: bool,
    /// Start with Fire-From Ring (`PARK RING`) enabled.
    pub park_ring: bool,
    /// Start with the building-height (`BLDG`) map overlay enabled.
    pub buildings: bool,
    /// Snap shooter onto the N-th static emplacement in the active layer.
    pub snap_emplacement: Option<usize>,
    /// Save the window here and quit (needs the `shots` feature).
    pub screenshot: Option<PathBuf>,
}

fn grid(text: &str) -> Result<GridRef, String> {
    parse_grid_ref(text).map_err(|error| error.to_string())
}

fn window_size(text: &str) -> Result<[f32; 2], String> {
    let bad = || format!("--size wants positive WIDTHxHEIGHT, got {text}");
    let (width, height) = text.split_once('x').ok_or_else(bad)?;
    match (width.parse::<f32>(), height.parse::<f32>()) {
        (Ok(width), Ok(height))
            if width.is_finite() && height.is_finite() && width > 0.0 && height > 0.0 =>
        {
            Ok([width, height])
        }
        _ => Err(bad()),
    }
}

pub fn parse(input: impl IntoIterator<Item = String>) -> Result<Args, String> {
    let mut args = Args::default();
    let mut input = input.into_iter();
    while let Some(flag) = input.next() {
        if flag == "--compact" {
            args.compact = true;
            continue;
        }
        if flag == "--park-ring" {
            args.park_ring = true;
            continue;
        }
        if flag == "--buildings" {
            args.buildings = true;
            continue;
        }
        let value = input.next().ok_or_else(|| format!("{flag} needs a value"))?;
        match flag.as_str() {
            "--maps" => args.maps_dir = Some(value.into()),
            "--map" => args.map = Some(value),
            "--layer" => args.layer = Some(value),
            "--weapon" => args.weapon = Some(value),
            "--launcher" => args.launcher = Some(grid(&value)?),
            "--target" => args.targets.push(grid(&value)?),
            "--size" => args.window = Some(window_size(&value)?),
            "--snap" => {
                args.snap_emplacement = Some(
                    value
                        .parse::<usize>()
                        .map_err(|_| format!("--snap wants an index, got {value}"))?,
                );
            }
            "--screenshot" if cfg!(feature = "shots") => args.screenshot = Some(value.into()),
            _ => return Err(format!("unknown option {flag}")),
        }
    }
    Ok(args)
}
