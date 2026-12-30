//! Command-line options, mostly for shortcuts and scripted screenshots.

use std::path::PathBuf;

use pr_core::{parse_grid_ref, GridRef};

pub const USAGE: &str = "usage: pr-mortar [--maps DIR] [--map NAME] [--layer ID] \
    [--weapon ID] [--launcher GRID] [--target GRID]... [--size WIDTHxHEIGHT] [--compact] [--park-ring] [--buildings] [--flow-minutes MIN] [--flow-team 1|2|both] [--flow-seconds SEC] [--flow-air]";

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
    /// Opening Flow horizon in minutes (`1..=7.5`).
    pub flow_minutes: Option<f32>,
    /// Opening Flow horizon in seconds (`0..=450`).
    pub flow_seconds: Option<f32>,
    /// Resolved Opening Flow horizon in seconds (last of `--flow-minutes` or `--flow-seconds` wins).
    pub flow_horizon_s: Option<f32>,
    /// Opening Flow team selection (`1`, `2`, or `both`).
    pub flow_team: Option<crate::settings::FlowTeams>,
    /// Enable Opening Flow air helicopter domain on startup.
    pub flow_air: bool,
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

fn flow_minutes(text: &str) -> Result<f32, String> {
    let max_min = crate::flow::MAX_HORIZON_MIN;
    match text.parse::<f32>() {
        Ok(v) if v.is_finite() && (1.0..=max_min).contains(&v) => Ok(v),
        _ => Err(format!(
            "--flow-minutes wants a finite number in 1..={max_min}, got {text}"
        )),
    }
}

fn flow_seconds(text: &str) -> Result<f32, String> {
    let max_s = crate::flow::MAX_HORIZON_S as f32;
    match text.parse::<f32>() {
        Ok(v) if v.is_finite() && (0.0..=max_s).contains(&v) => Ok(v),
        _ => Err(format!(
            "--flow-seconds wants a finite number in 0..={}, got {text}",
            crate::flow::MAX_HORIZON_S as u32
        )),
    }
}

fn flow_team(text: &str) -> Result<crate::settings::FlowTeams, String> {
    use crate::settings::FlowTeams;
    match text.to_ascii_lowercase().as_str() {
        "1" => Ok(FlowTeams::Team1),
        "2" => Ok(FlowTeams::Team2),
        "both" => Ok(FlowTeams::Both),
        _ => Err(format!("--flow-team wants 1, 2, or both, got {text}")),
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
        if flag == "--flow-air" {
            args.flow_air = true;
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
            "--flow-minutes" => {
                let min = flow_minutes(&value)?;
                args.flow_minutes = Some(min);
                args.flow_horizon_s = Some(min * 60.0);
            }
            "--flow-seconds" => {
                let sec = flow_seconds(&value)?;
                args.flow_seconds = Some(sec);
                args.flow_horizon_s = Some(sec);
            }
            "--flow-team" => args.flow_team = Some(flow_team(&value)?),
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::FlowTeams;

    #[test]
    fn flow_cli_flags_parse_valid_and_reject_invalid() {
        let parsed = parse(
            ["--flow-minutes", "7.5", "--flow-team", "1"]
                .into_iter()
                .map(str::to_owned),
        )
        .expect("valid flow flags");
        assert_eq!(parsed.flow_minutes, Some(7.5));
        assert_eq!(parsed.flow_team, Some(FlowTeams::Team1));

        for (raw, expected) in [
            ("1", FlowTeams::Team1),
            ("2", FlowTeams::Team2),
            ("both", FlowTeams::Both),
            ("BOTH", FlowTeams::Both),
            ("Both", FlowTeams::Both),
        ] {
            let args = parse(["--flow-team", raw].into_iter().map(str::to_owned)).expect(raw);
            assert_eq!(args.flow_team, Some(expected));
        }

        for min in ["1", "1.0", "7.5", "7.50"] {
            let args = parse(["--flow-minutes", min].into_iter().map(str::to_owned)).expect(min);
            assert!(args.flow_minutes.is_some());
        }

        for bad_min in ["0", "0.99", "7.51", "15", "-5", "NaN", "inf", "-inf", "abc", ""] {
            assert!(
                parse(["--flow-minutes", bad_min].into_iter().map(str::to_owned)).is_err(),
                "expected error for --flow-minutes {bad_min:?}"
            );
        }

        for bad_team in ["0", "3", "all", "team1", ""] {
            assert!(
                parse(["--flow-team", bad_team].into_iter().map(str::to_owned)).is_err(),
                "expected error for --flow-team {bad_team:?}"
            );
        }

        assert!(USAGE.contains("[--flow-minutes MIN] [--flow-team 1|2|both]"));
        assert!(USAGE.contains("[--flow-seconds SEC]"));
        assert!(USAGE.contains("[--flow-air]"));
    }

    #[test]
    fn flow_seconds_and_air_flags_and_precedence() {
        for (raw, expected) in [("0", 0.0), ("45", 45.0), ("450", 450.0)] {
            let parsed = parse(["--flow-seconds", raw].into_iter().map(str::to_owned)).expect(raw);
            assert_eq!(parsed.flow_seconds, Some(expected));
            assert_eq!(parsed.flow_horizon_s, Some(expected));
        }

        for bad_sec in ["-1", "451", "900", "NaN", "inf", "-inf", "abc", ""] {
            assert!(
                parse(["--flow-seconds", bad_sec].into_iter().map(str::to_owned)).is_err(),
                "expected error for --flow-seconds {bad_sec:?}"
            );
        }

        let air = parse(["--flow-air"].into_iter().map(str::to_owned)).expect("--flow-air");
        assert!(air.flow_air);

        let default_args = parse(std::iter::empty::<String>()).expect("empty args");
        assert!(!default_args.flow_air);
        assert_eq!(default_args.flow_seconds, None);
        assert_eq!(default_args.flow_horizon_s, None);

        let sec_wins = parse(
            ["--flow-minutes", "2", "--flow-seconds", "45"]
                .into_iter()
                .map(str::to_owned),
        )
        .expect("min then sec");
        assert_eq!(sec_wins.flow_minutes, Some(2.0));
        assert_eq!(sec_wins.flow_seconds, Some(45.0));
        assert_eq!(sec_wins.flow_horizon_s, Some(45.0));

        let min_wins = parse(
            ["--flow-seconds", "45", "--flow-minutes", "2"]
                .into_iter()
                .map(str::to_owned),
        )
        .expect("sec then min");
        assert_eq!(min_wins.flow_seconds, Some(45.0));
        assert_eq!(min_wins.flow_minutes, Some(2.0));
        assert_eq!(min_wins.flow_horizon_s, Some(120.0));
    }
}
