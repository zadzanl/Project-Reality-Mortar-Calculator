//! Pure-state and GPU-texture Opening Flow reachability engine.
//!
//! Manages cached [`NavGrid`]s, progressive [`FieldSearch`] execution across
//! fixed per-frame pop budgets, cached forward/reverse [`CostField`]s,
//! heuristic [`LikelihoodField`]s, time-cursor wavefront rasterization,
//! unmerged route/ETA inspection, and explicit data-provenance notices.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;

use eframe::egui::{self, Color32, ColorImage, TextureHandle, TextureOptions};
use pr_core::{
    extract_shoreline_dismount_sources, flow_likelihood, point_in_polygon, route_boat_to_land,
    solve_air_field_per_source, AirField, AirSource, CostField, DodLayer, DodTeam, DomainMode,
    DsmGrid, FieldSearch, Heightmap, HeliCatalog, LikelihoodField, MergedField, MoverDomain,
    MoverKind, MoverProfile, MoversConfig, NavGrid, RoadGrid, Route, RouteFailure, SearchStatus,
    ShorelineSeeds, Source, Vec2, WinnerSlot, HELI_PILOT_ENTRY_S,
};

use crate::app::ActiveMap;
use crate::settings::FlowTeams;

/// Maximum bounded opening-flow simulation horizon in seconds (7.5 minutes).
pub const MAX_HORIZON_S: f64 = 450.0;

/// Maximum bounded opening-flow simulation horizon in minutes (`7.5`).
pub const MAX_HORIZON_MIN: f32 = (MAX_HORIZON_S / 60.0) as f32;

/// Maximum Dijkstra heap pops executed per frame on native targets.
pub const BUDGET_POPS_NATIVE: usize = 8_000;

/// Maximum Dijkstra heap pops executed per frame on `wasm32`.
pub const BUDGET_POPS_WASM: usize = 3_000;

/// Default heuristic flow-concentration exponent.
const DEFAULT_EXPONENT: f64 = 4.0;
const MIN_EXPONENT: f64 = 0.5;
const MAX_EXPONENT: f64 = 16.0;

/// Minimum playback cursor in seconds.
pub const MIN_CURSOR_S: f64 = 0.0;

/// Enabled transport domains for Opening Flow solving, rendering, and route inspection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FlowDomains {
    pub land: bool,
    pub sea: bool,
    pub air: bool,
}

impl Default for FlowDomains {
    fn default() -> Self {
        Self {
            land: true,
            sea: true,
            air: false,
        }
    }
}

impl FlowDomains {
    /// True when only the Air domain is enabled.
    pub const fn air_only(self) -> bool {
        self.air && !self.land && !self.sea
    }
}

/// Per-frame Dijkstra pop budget for the active build target.
pub fn frame_pop_budget() -> usize {
    #[cfg(target_arch = "wasm32")]
    {
        BUDGET_POPS_WASM
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        BUDGET_POPS_NATIVE
    }
}

/// Canonical array index (`0` = Team 1, `1` = Team 2) for a [`DodTeam`].
pub const fn team_index(team: DodTeam) -> usize {
    match team {
        DodTeam::Team1 => 0,
        DodTeam::Team2 => 1,
    }
}

/// Uppercased faction label for `team` (e.g. `"MEC"`, `"USA"`), falling back to
/// `"RED"` / `"BLUE"` when no faction code is present. Never returns `"T1"` / `"T2"`.
pub fn team_label(team: DodTeam, layer: Option<&DodLayer>) -> String {
    if let Some(code) = layer
        .and_then(|l| l.team_faction(team))
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return code.to_ascii_uppercase();
    }
    team.short_label().to_owned()
}

/// Whether `team` is enabled by the active [`FlowTeams`] selection.
pub const fn team_enabled(teams: FlowTeams, team: DodTeam) -> bool {
    matches!(
        (teams, team),
        (FlowTeams::Team1, DodTeam::Team1)
            | (FlowTeams::Team2, DodTeam::Team2)
            | (FlowTeams::Both, _)
    )
}

/// Explicit provenance, missing-data, or unsupported-asset notice for Opening Flow.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FlowNotice {
    NoRoads,
    NoDsm,
    NoSpawnData,
    OffshoreUnmodelled {
        team: DodTeam,
        helis: u8,
        boats: u8,
    },
    UnseededRoofedSpawns {
        count: usize,
    },
    NoCapturableObjectives,
    HelisBoatsUnmodelled {
        team: DodTeam,
        helis: u8,
        boats: u8,
    },
    HeliLzIgnoresTrees,
    AirAvailableOff,
}

impl FlowNotice {
    /// Human-readable notice text using faction codes or `RED`/`BLUE` (never `T1`/`T2`).
    pub fn message(&self, layer: Option<&DodLayer>) -> String {
        match self {
            Self::NoRoads => {
                "Road data unavailable for this map; using off-road estimates only.".to_owned()
            }
            Self::NoDsm => {
                "Building data (.prdsm) unavailable; building clearance checks skipped.".to_owned()
            }
            Self::NoSpawnData => {
                "No opening ground spawn or transport data found on this layer.".to_owned()
            }
            Self::OffshoreUnmodelled { team, helis, boats } => {
                let label = team_label(*team, layer);
                match (*helis, *boats) {
                    (0, 0) => format!(
                        "{label}: offshore/water start has no modelled ground transition."
                    ),
                    _ => format!(
                        "{label}: offshore start has no modelled ground landing ({} not modelled).",
                        format_air_naval(*helis, *boats)
                    ),
                }
            }
            Self::UnseededRoofedSpawns { count } => {
                let noun = if *count == 1 { "spawn" } else { "spawns" };
                format!(
                    "{count} roofed/obstructed {noun} could not be seeded onto passable ground."
                )
            }
            Self::NoCapturableObjectives => {
                "No capturable objectives on this layer (heuristic flow uses placed mission pins if present, else zero).".to_owned()
            }
            Self::HelisBoatsUnmodelled { team, helis, boats } => {
                let label = team_label(*team, layer);
                format!(
                    "{label}: {} not modelled.",
                    format_air_naval(*helis, *boats)
                )
            }
            Self::HeliLzIgnoresTrees => "Heli LZs ignore trees/overgrowth.".to_owned(),
            Self::AirAvailableOff => "Transport helis available (enable AIR).".to_owned(),
        }
    }
}

fn format_air_naval(helis: u8, boats: u8) -> String {
    match (helis, boats) {
        (h, 0) if h > 0 => format!(
            "{h} {}",
            if h == 1 { "attack heli" } else { "attack helis" }
        ),
        (0, b) if b > 0 => format!("{b} {}", if b == 1 { "boat" } else { "boats" }),
        (h, b) if h > 0 && b > 0 => format!(
            "{h} {}, {b} {}",
            if h == 1 { "attack heli" } else { "attack helis" },
            if b == 1 { "boat" } else { "boats" }
        ),
        _ => "air/naval assets".to_owned(),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum JobKind {
    Forward,
    AmphibForward,
    BoatFoot,
    Reverse,
}

#[derive(Debug, Clone)]
struct FlowJob {
    generation: u64,
    kind_job: JobKind,
    team: DodTeam,
    mover: MoverKind,
    profile: MoverProfile,
}

struct ActiveJob {
    job: FlowJob,
    search: FieldSearch,
    pops_so_far: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ObjKey {
    selected_ids: Vec<i32>,
    fallback_target_bits: Vec<(u64, u64)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct TextureKey {
    generation: u64,
    result_rev: u64,
    teams: FlowTeams,
    domains: FlowDomains,
    mover: Option<MoverKind>,
    cursor_s_rounded: i32,
    show_likelihood: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct RouteCacheKey {
    generation: u64,
    result_rev: u64,
    team: u8,
    domains: FlowDomains,
    mover_filter: Option<MoverKind>,
    target_x_bits: u64,
    target_y_bits: u64,
    has_dsm: bool,
}

type RouteResult = Result<(MoverKind, Route), RouteFailure>;
type RouteCache = BTreeMap<RouteCacheKey, RouteResult>;

/// Stateful progressive solver, cache, and texture rasterizer for Opening Flow.
pub struct FlowState {
    generation: u64,
    result_rev: u64,
    nav: Option<Arc<NavGrid>>,
    map_name: Option<String>,
    layer_id: Option<String>,
    map_size: f64,
    nav_has_dsm: bool,
    nav_has_roads: bool,
    forbidden: [Option<Arc<Vec<bool>>>; 2],
    sources: [[Vec<Source>; MoverKind::COUNT]; 2],
    heli_catalog: HeliCatalog,
    heli_sources: [Vec<AirSource>; 2],
    amphib_sources: [[Vec<Source>; 7]; 2],
    spawn_counts: [[usize; MoverKind::COUNT]; 2],
    objective_sources: [Vec<Source>; 2],
    forward: [[Option<CostField>; MoverKind::COUNT]; 2],
    amphib_forward: [[Option<CostField>; 7]; 2],
    amphib_reached_land: [bool; 2],
    shoreline: [Option<ShorelineSeeds>; 2],
    boat_foot: [Option<CostField>; 2],
    air: [Option<AirField>; 2],
    lz_mask: Option<Vec<bool>>,
    merged: [Option<MergedField>; 2],
    reverse: [[Option<CostField>; 7]; 2],
    likelihood: [[Option<LikelihoodField>; 7]; 2],
    pub selected_objectives: BTreeMap<i32, bool>,
    last_obj_key: Option<ObjKey>,
    last_exponent_bits: u64,
    last_teams: Option<FlowTeams>,
    last_domains: FlowDomains,
    last_likelihood_enabled: bool,
    last_foot_profile: Option<MoverProfile>,
    last_heli_profile: Option<MoverProfile>,
    has_capturable_cps: bool,
    has_spawn_data: bool,
    total_team_spawns: [usize; 2],
    pub playing: bool,
    pub speed_x: f32,
    pub cursor_s: f64,
    queue: VecDeque<FlowJob>,
    active_job: Option<ActiveJob>,
    completed_jobs_in_batch: usize,
    total_jobs_in_batch: usize,
    total_pops_executed: u64,
    texture: Option<TextureHandle>,
    texture_key: Option<TextureKey>,
    route_cache: RefCell<RouteCache>,
    route_eval_count: Cell<u64>,
}

impl Default for FlowState {
    fn default() -> Self {
        Self {
            generation: 0,
            result_rev: 0,
            nav: None,
            map_name: None,
            layer_id: None,
            map_size: 0.0,
            nav_has_dsm: false,
            nav_has_roads: false,
            forbidden: [None, None],
            sources: Default::default(),
            heli_catalog: HeliCatalog::load_default()
                .expect("bundled data/helicopters.toml is valid"),
            heli_sources: Default::default(),
            amphib_sources: Default::default(),
            spawn_counts: [[0; MoverKind::COUNT]; 2],
            objective_sources: [Vec::new(), Vec::new()],
            forward: Default::default(),
            amphib_forward: Default::default(),
            amphib_reached_land: [false; 2],
            shoreline: [None, None],
            boat_foot: [None, None],
            air: [None, None],
            lz_mask: None,
            merged: [None, None],
            reverse: Default::default(),
            likelihood: Default::default(),
            selected_objectives: BTreeMap::new(),
            last_obj_key: None,
            last_exponent_bits: DEFAULT_EXPONENT.to_bits(),
            last_teams: None,
            last_domains: FlowDomains::default(),
            last_likelihood_enabled: false,
            last_foot_profile: None,
            last_heli_profile: None,
            has_capturable_cps: false,
            has_spawn_data: false,
            total_team_spawns: [0; 2],
            playing: false,
            speed_x: 1.0,
            cursor_s: 300.0,
            queue: VecDeque::new(),
            active_job: None,
            completed_jobs_in_batch: 0,
            total_jobs_in_batch: 0,
            total_pops_executed: 0,
            texture: None,
            texture_key: None,
            route_cache: RefCell::new(BTreeMap::new()),
            route_eval_count: Cell::new(0),
        }
    }
}

impl FlowState {
    /// Advance playback cursor by `dt_s` real seconds (`1x` ≈ 1 game minute per real second),
    /// wrapping back to `MIN_CURSOR_S` (`0.0`) after passing `max_horizon_s`.
    pub fn advance(&mut self, dt_s: f64, max_horizon_s: f64) {
        if !dt_s.is_finite() || dt_s <= 0.0 || !max_horizon_s.is_finite() || max_horizon_s <= 0.0 {
            return;
        }
        let speed = if self.speed_x.is_finite() {
            self.speed_x.clamp(0.25, 16.0)
        } else {
            1.0
        };
        let min_cursor = MIN_CURSOR_S.min(max_horizon_s);
        let cur = if self.cursor_s.is_finite() {
            self.cursor_s.clamp(min_cursor, max_horizon_s)
        } else {
            min_cursor
        };
        let next = cur + dt_s * 60.0 * f64::from(speed);
        self.cursor_s = if next > max_horizon_s {
            let span = max_horizon_s - min_cursor;
            if span > 0.0 {
                min_cursor + (next - max_horizon_s).rem_euclid(span)
            } else {
                max_horizon_s
            }
        } else {
            next
        };
    }

    /// Active transport domains for Opening Flow.
    pub const fn domains(&self) -> FlowDomains {
        self.last_domains
    }

    /// Replace the active per-airframe helicopter catalog and invalidate cached fields.
    pub fn set_heli_catalog(&mut self, catalog: HeliCatalog) {
        self.heli_catalog = catalog;
        self.invalidate();
    }

    /// Update active transport domains (`LAND` / `SEA` / `AIR`), cancelling newly disabled
    /// jobs, computing missing `AirField`s synchronously if `AIR` turned on, rebuilding
    /// merged fields, and invalidating cached textures and routes.
    pub fn set_domains(&mut self, domains: FlowDomains) {
        if domains == self.last_domains {
            return;
        }
        self.last_domains = domains;
        self.cancel_disabled_jobs_for_current_filters();
        if domains.air {
            if let (Some(heli_profile), Some(teams)) =
                (self.last_heli_profile.clone(), self.last_teams)
            {
                let _ = self.ensure_air_fields(&heli_profile, teams);
            }
        }
        self.rebuild_merged(0);
        self.rebuild_merged(1);
        self.result_rev = self.result_rev.wrapping_add(1);
        self.route_cache.borrow_mut().clear();
    }

    /// Execute at most `budget_pops` Dijkstra heap pops across active/queued searches.
    /// Returns the exact number of pops executed.
    pub fn pump(&mut self, budget_pops: usize) -> usize {
        if budget_pops == 0 {
            return 0;
        }
        let mut remaining = budget_pops;
        let mut total_pops = 0usize;

        while remaining > 0 {
            if self.active_job.is_none() && !self.start_next_job() {
                break;
            }

            let Some(mut active) = self.active_job.take() else {
                continue;
            };
            if active.job.generation != self.generation {
                self.reconcile_batch_after_cancel();
                continue;
            }

            match active.search.step(remaining) {
                SearchStatus::InProgress { pops } => {
                    active.pops_so_far = active.pops_so_far.saturating_add(pops);
                    total_pops = total_pops.saturating_add(pops);
                    remaining = remaining.saturating_sub(pops);
                    self.active_job = Some(active);
                    if pops == 0 {
                        break;
                    }
                }
                SearchStatus::Done => {
                    let field = active.search.finish();
                    // Every cell with finite arrival time was settled/popped once with positive dt > 0.
                    let settled = field.time_s.iter().filter(|t| t.is_finite()).count();
                    let final_pops = settled.saturating_sub(active.pops_so_far).min(remaining);
                    total_pops = total_pops.saturating_add(final_pops);
                    remaining = remaining.saturating_sub(final_pops);
                    self.finish_job(active.job, field);
                }
            }
        }

        self.total_pops_executed = self.total_pops_executed.saturating_add(total_pops as u64);
        total_pops
    }

    fn start_next_job(&mut self) -> bool {
        while let Some(job) = self.queue.pop_front() {
            if job.generation != self.generation {
                continue;
            }
            let ti = team_index(job.team);
            let ci = job.mover.index();
            let (Some(nav), Some(forb)) = (self.nav.clone(), self.forbidden[ti].clone()) else {
                continue;
            };
            let search_res = match job.kind_job {
                JobKind::Forward => {
                    let mode = match job.mover.domain() {
                        MoverDomain::Land => DomainMode::Ground,
                        MoverDomain::Sea => DomainMode::Sea,
                        MoverDomain::Air => continue,
                    };
                    FieldSearch::new_with_mode(
                        nav,
                        job.profile.clone(),
                        forb,
                        &self.sources[ti][ci],
                        MAX_HORIZON_S,
                        false,
                        mode,
                    )
                }
                JobKind::AmphibForward => {
                    if ci >= self.amphib_sources[ti].len() {
                        continue;
                    }
                    FieldSearch::new_with_mode(
                        nav,
                        job.profile.clone(),
                        forb,
                        &self.amphib_sources[ti][ci],
                        MAX_HORIZON_S,
                        false,
                        DomainMode::Amphibious,
                    )
                }
                JobKind::BoatFoot => {
                    let Some(shoreline) = &self.shoreline[ti] else {
                        continue;
                    };
                    if shoreline.sources.is_empty() {
                        continue;
                    }
                    FieldSearch::new_with_mode(
                        nav,
                        job.profile.clone(),
                        forb,
                        &shoreline.sources,
                        MAX_HORIZON_S,
                        false,
                        DomainMode::Ground,
                    )
                }
                JobKind::Reverse => {
                    if job.mover.domain() != MoverDomain::Land {
                        continue;
                    }
                    FieldSearch::new_with_mode(
                        nav,
                        job.profile.clone(),
                        forb,
                        &self.objective_sources[ti],
                        f64::INFINITY,
                        true,
                        DomainMode::Ground,
                    )
                }
            };
            if let Ok(search) = search_res {
                self.active_job = Some(ActiveJob {
                    job,
                    search,
                    pops_so_far: 0,
                });
                return true;
            }
        }
        false
    }

    fn finish_job(&mut self, job: FlowJob, field: CostField) {
        if job.generation == self.generation {
            let ti = team_index(job.team);
            let ci = job.mover.index();
            match job.kind_job {
                JobKind::Forward => {
                    let is_boat = job.mover == MoverKind::Boat;
                    self.forward[ti][ci] = Some(field);
                    if is_boat {
                        if let (Some(nav), Some(forb), Some(foot_profile), Some(boat_field)) = (
                            &self.nav,
                            &self.forbidden[ti],
                            &self.last_foot_profile,
                            &self.forward[ti][ci],
                        ) {
                            let shoreline = extract_shoreline_dismount_sources(
                                nav,
                                boat_field,
                                foot_profile,
                                &job.profile,
                                forb,
                            );
                            let has_beaches = !shoreline.sources.is_empty();
                            self.shoreline[ti] = Some(shoreline);
                            if has_beaches
                                && self.last_domains.sea
                                && self.boat_foot[ti].is_none()
                                && !self.has_job(JobKind::BoatFoot, job.team, MoverKind::Foot)
                            {
                                self.push_forward_jobs(vec![FlowJob {
                                    generation: self.generation,
                                    kind_job: JobKind::BoatFoot,
                                    team: job.team,
                                    mover: MoverKind::Foot,
                                    profile: foot_profile.clone(),
                                }]);
                                self.total_jobs_in_batch = self.total_jobs_in_batch.saturating_add(1);
                            }
                        }
                    }
                    self.rebuild_merged(ti);
                    self.result_rev = self.result_rev.wrapping_add(1);
                    self.route_cache.borrow_mut().clear();
                }
                JobKind::AmphibForward => {
                    if let Some(nav) = &self.nav {
                        if (0..field.time_s.len())
                            .any(|idx| !nav.is_water_cell(idx) && field.time_s[idx].is_finite())
                        {
                            self.amphib_reached_land[ti] = true;
                        }
                    }
                    if ci < self.amphib_forward[ti].len() {
                        self.amphib_forward[ti][ci] = Some(field);
                    }
                    self.rebuild_merged(ti);
                    self.result_rev = self.result_rev.wrapping_add(1);
                    self.route_cache.borrow_mut().clear();
                }
                JobKind::BoatFoot => {
                    self.boat_foot[ti] = Some(field);
                    self.rebuild_merged(ti);
                    self.result_rev = self.result_rev.wrapping_add(1);
                    self.route_cache.borrow_mut().clear();
                }
                JobKind::Reverse => {
                    if ci < self.reverse[ti].len() {
                        if let (Some(nav), Some(forb)) = (&self.nav, &self.forbidden[ti]) {
                            let exp = sanitize_exponent(f64::from_bits(self.last_exponent_bits));
                            self.likelihood[ti][ci] = flow_likelihood(
                                &field,
                                nav,
                                &job.profile,
                                forb,
                                &self.sources[ti][ci],
                                exp,
                            )
                            .ok();
                        }
                        self.reverse[ti][ci] = Some(field);
                        self.result_rev = self.result_rev.wrapping_add(1);
                        self.route_cache.borrow_mut().clear();
                    }
                }
            }
            self.completed_jobs_in_batch = self.completed_jobs_in_batch.saturating_add(1);
        }
        if self.active_job.is_none() && self.queue.is_empty() {
            self.completed_jobs_in_batch = 0;
            self.total_jobs_in_batch = 0;
        }
    }

    fn rebuild_merged(&mut self, ti: usize) {
        let Some(nav) = &self.nav else {
            self.merged[ti] = None;
            return;
        };
        let mut merged = MergedField::empty(nav.dim(), nav.cell_m());
        let mut any = false;

        if self.last_domains.land {
            for kind in MoverKind::GROUND {
                let ci = kind.index();
                if let Some(field) = &self.forward[ti][ci] {
                    merged.merge_slot(field, WinnerSlot::Ground(kind));
                    any = true;
                }
                if let Some(field) = &self.amphib_forward[ti][ci] {
                    merged.merge_slot(field, WinnerSlot::Amphib(kind));
                    any = true;
                }
            }
        }

        if self.last_domains.sea {
            if let Some(field) = &self.forward[ti][MoverKind::Boat.index()] {
                merged.merge_slot(field, WinnerSlot::Sea);
                any = true;
            }
            if let Some(field) = &self.boat_foot[ti] {
                merged.merge_slot(field, WinnerSlot::BoatFoot);
                any = true;
            }
        }

        if self.last_domains.air {
            if let Some(air) = &self.air[ti] {
                merged.merge_air(air);
                any = true;
            }
        }

        self.merged[ti] = any.then_some(merged);
    }

    /// Whether any search is currently running or queued.
    pub fn is_busy(&self) -> bool {
        self.active_job.is_some() || !self.queue.is_empty()
    }

    /// `(completed, total)` job counts while busy, or `None` when idle.
    pub fn progress(&self) -> Option<(usize, usize)> {
        if !self.is_busy() {
            return None;
        }
        let pending = self.queue.len() + usize::from(self.active_job.is_some());
        let total = self
            .total_jobs_in_batch
            .max(self.completed_jobs_in_batch.saturating_add(pending));
        Some((self.completed_jobs_in_batch.min(total), total))
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Number of unfinished jobs (queued plus any active in-flight search).
    pub fn queued_jobs(&self) -> usize {
        self.queue.len() + usize::from(self.active_job.is_some())
    }

    pub fn total_pops_executed(&self) -> u64 {
        self.total_pops_executed
    }

    pub fn spawn_counts(&self, team: DodTeam) -> [usize; MoverKind::COUNT] {
        self.spawn_counts[team_index(team)]
    }

    pub fn class_has_spawns(&self, teams: FlowTeams, kind: MoverKind) -> bool {
        let ci = kind.index();
        [DodTeam::Team1, DodTeam::Team2]
            .into_iter()
            .filter(|&team| team_enabled(teams, team))
            .any(|team| self.spawn_counts[team_index(team)][ci] > 0)
    }

    pub fn has_results(&self) -> bool {
        self.forward.iter().flatten().any(Option::is_some)
            || self.amphib_forward.iter().flatten().any(Option::is_some)
            || self.boat_foot.iter().any(Option::is_some)
            || self.air.iter().any(Option::is_some)
    }

    pub fn has_capturable_cps(&self) -> bool {
        self.has_capturable_cps
    }

    pub fn has_spawn_data(&self) -> bool {
        self.has_spawn_data
    }

    /// Synchronize flow solver state with the currently active map, layer, objectives, and UI filters.
    #[allow(clippy::too_many_arguments, dead_code)]
    pub(crate) fn sync_context(
        &mut self,
        map: &ActiveMap,
        layer: Option<&DodLayer>,
        movers: &MoversConfig,
        mission_targets: &[Vec2],
        teams: FlowTeams,
        likelihood_enabled: bool,
        exponent: f64,
    ) {
        self.sync_inputs(
            &map.name,
            map.info.size,
            &map.ground,
            map.dsm.as_ref(),
            map.roads.as_ref(),
            layer,
            movers,
            mission_targets,
            teams,
            likelihood_enabled,
            exponent,
        );
    }

    /// Public field-level counterpart to [`Self::sync_context`] for callers outside `pr-app`.
    #[allow(clippy::too_many_arguments)]
    pub fn sync_inputs(
        &mut self,
        map_name: &str,
        map_size: f64,
        ground: &Heightmap,
        dsm: Option<&DsmGrid>,
        roads: Option<&RoadGrid>,
        layer: Option<&DodLayer>,
        movers: &MoversConfig,
        mission_targets: &[Vec2],
        teams: FlowTeams,
        likelihood_enabled: bool,
        exponent: f64,
    ) {
        let clean_exp = sanitize_exponent(exponent);
        let exp_bits = clean_exp.to_bits();
        let new_layer_id = layer.map(|l| l.id.as_str());
        let has_dsm = dsm.is_some();
        let has_roads = roads.is_some_and(|r| r.tile_count() > 0);

        let context_changed = self.nav.is_none()
            || self.map_name.as_deref() != Some(map_name)
            || self.layer_id.as_deref() != new_layer_id
            || (self.map_size - map_size).abs() > 1e-6
            || self.nav_has_dsm != has_dsm
            || self.nav_has_roads != has_roads;

        if context_changed {
            self.rebuild_context(map_name, map_size, ground, dsm, roads, layer, movers);
        }

        self.last_foot_profile = movers.by_kind(MoverKind::Foot).cloned();
        self.last_heli_profile = movers.by_kind(MoverKind::Heli).cloned();

        if self.nav.is_none() {
            return;
        }

        let (obj_key, obj_sources) = self.build_objectives(map_size, layer, mission_targets);
        if self.last_obj_key.as_ref() != Some(&obj_key) {
            self.last_obj_key = Some(obj_key);
            self.objective_sources = obj_sources;
            self.drop_reverse_and_likelihood();
        }

        if self.last_exponent_bits != exp_bits {
            self.last_exponent_bits = exp_bits;
            self.recompute_cached_likelihoods(movers, clean_exp);
        }

        if self.last_teams != Some(teams) || self.last_likelihood_enabled != likelihood_enabled {
            self.last_teams = Some(teams);
            self.last_likelihood_enabled = likelihood_enabled;
            self.cancel_disabled_jobs_for_current_filters();
        }

        if self.last_domains.air {
            if let Some(heli_profile) = movers.by_kind(MoverKind::Heli) {
                let _ = self.ensure_air_fields(heli_profile, teams);
            }
        }

        self.enqueue_missing_jobs(movers, teams, likelihood_enabled);
    }

    #[allow(clippy::too_many_arguments)]
    fn rebuild_context(
        &mut self,
        map_name: &str,
        map_size: f64,
        ground: &Heightmap,
        dsm: Option<&DsmGrid>,
        roads: Option<&RoadGrid>,
        layer: Option<&DodLayer>,
        movers: &MoversConfig,
    ) {
        self.invalidate();
        self.map_name = Some(map_name.to_owned());
        self.layer_id = layer.map(|l| l.id.clone());
        self.map_size = map_size;
        self.nav_has_dsm = dsm.is_some();
        self.nav_has_roads = roads.is_some_and(|r| r.tile_count() > 0);

        if !map_size.is_finite() || map_size <= 0.0 {
            return;
        }
        let cell_m = NavGrid::default_cell_m(map_size);
        let Ok(grid) = NavGrid::build(ground, dsm, roads, cell_m) else {
            return;
        };
        let grid = Arc::new(grid);
        let n = grid.dim() * grid.dim();

        for (ti, team) in [DodTeam::Team1, DodTeam::Team2].into_iter().enumerate() {
            let enemy = match team {
                DodTeam::Team1 => DodTeam::Team2,
                DodTeam::Team2 => DodTeam::Team1,
            };
            let mask = build_enemy_dod_mask(&grid, layer, enemy, map_size, n);
            self.forbidden[ti] = Some(Arc::new(mask));
        }

        if let Some(layer) = layer {
            for (ti, team) in [DodTeam::Team1, DodTeam::Team2].into_iter().enumerate() {
                let opening = layer.opening_sources(team, map_size, movers, MAX_HORIZON_S);
                for src in opening {
                    if src.kind == MoverKind::Heli {
                        continue;
                    }
                    let ci = src.kind.index();
                    // Record pre-split counts so the asset picker sees every available class.
                    self.spawn_counts[ti][ci] += 1;
                    self.total_team_spawns[ti] += 1;
                    match src.kind.domain() {
                        MoverDomain::Land => {
                            let is_amphib = src.amphibious
                                && movers
                                    .by_kind(src.kind)
                                    .is_some_and(|p| p.water_mps > 0.0 && p.water_mps.is_finite());
                            if is_amphib && ci < self.amphib_sources[ti].len() {
                                self.amphib_sources[ti][ci].push(src.source);
                            } else {
                                self.sources[ti][ci].push(src.source);
                            }
                        }
                        MoverDomain::Sea => {
                            self.sources[ti][ci].push(src.source);
                        }
                        MoverDomain::Air => {}
                    }
                }

                if let Some(fallback_heli) = movers.by_kind(MoverKind::Heli) {
                    let heli_opening = layer.opening_heli_sources(team, map_size, MAX_HORIZON_S);
                    for src in heli_opening {
                        let template = src.template.as_deref().unwrap_or("");
                        let profile = self
                            .heli_catalog
                            .resolve_or_fallback(template, fallback_heli);
                        let departure_s =
                            f64::from(src.raw_delay_s) + HELI_PILOT_ENTRY_S + profile.spool_s;
                        if !departure_s.is_finite()
                            || departure_s < 0.0
                            || departure_s + profile.disembark_s > MAX_HORIZON_S
                        {
                            continue;
                        }
                        self.spawn_counts[ti][MoverKind::Heli.index()] += 1;
                        self.total_team_spawns[ti] += 1;
                        self.heli_sources[ti].push(AirSource {
                            source: Source {
                                start_s: departure_s,
                                ..src.source
                            },
                            profile,
                        });
                    }
                }
            }
            for cp in &layer.control_points {
                if !cp.fixed {
                    self.selected_objectives.insert(cp.id, true);
                }
            }
        }
        self.has_capturable_cps = !self.selected_objectives.is_empty();
        self.has_spawn_data = self.total_team_spawns[0] > 0 || self.total_team_spawns[1] > 0;
        self.nav = Some(grid);
    }

    fn build_objectives(
        &self,
        map_size: f64,
        layer: Option<&DodLayer>,
        mission_targets: &[Vec2],
    ) -> (ObjKey, [Vec<Source>; 2]) {
        let mut selected_ids = Vec::new();
        let mut fallback_target_bits = Vec::new();
        let mut candidate_positions = Vec::new();

        if self.has_capturable_cps {
            for (&id, &enabled) in &self.selected_objectives {
                if enabled {
                    selected_ids.push(id);
                }
            }
            if let Some(layer) = layer {
                for cp in &layer.control_points {
                    if cp.fixed || !self.selected_objectives.get(&cp.id).copied().unwrap_or(false) {
                        continue;
                    }
                    if !cp.bf2_x.is_finite() || !cp.bf2_z.is_finite() {
                        continue;
                    }
                    let pos = cp.map_xy(map_size);
                    if (0.0..=map_size).contains(&pos.x) && (0.0..=map_size).contains(&pos.y) {
                        candidate_positions.push(pos);
                    }
                }
            }
        } else {
            for &pt in mission_targets {
                if pt.x.is_finite()
                    && pt.y.is_finite()
                    && (0.0..=map_size).contains(&pt.x)
                    && (0.0..=map_size).contains(&pt.y)
                {
                    fallback_target_bits.push((pt.x.to_bits(), pt.y.to_bits()));
                    candidate_positions.push(pt);
                }
            }
        }

        let mut per_team = [Vec::new(), Vec::new()];
        if let Some(nav) = &self.nav {
            let dim = nav.dim();
            for (ti, team_sources) in per_team.iter_mut().enumerate() {
                let Some(forb) = &self.forbidden[ti] else {
                    continue;
                };
                for &pos in &candidate_positions {
                    if let Some((cx, cy)) = nav.world_to_cell(pos) {
                        if !forb[cy * dim + cx] {
                            team_sources.push(Source {
                                at: pos,
                                radius_m: 0.0,
                                start_s: 0.0,
                                weight: 1.0,
                            });
                        }
                    }
                }
            }
        }

        (
            ObjKey {
                selected_ids,
                fallback_target_bits,
            },
            per_team,
        )
    }

    fn drop_reverse_and_likelihood(&mut self) {
        let had_any = self.reverse.iter().flatten().any(Option::is_some)
            || self.likelihood.iter().flatten().any(Option::is_some);
        self.reverse = Default::default();
        self.likelihood = Default::default();
        if self
            .active_job
            .as_ref()
            .is_some_and(|a| a.job.kind_job == JobKind::Reverse)
        {
            self.active_job = None;
        }
        self.queue.retain(|j| j.kind_job != JobKind::Reverse);
        self.reconcile_batch_after_cancel();
        if had_any {
            self.result_rev = self.result_rev.wrapping_add(1);
            self.route_cache.borrow_mut().clear();
        }
    }

    fn recompute_cached_likelihoods(&mut self, movers: &MoversConfig, exponent: f64) {
        let (Some(nav), [Some(forb0), Some(forb1)]) = (&self.nav, &self.forbidden) else {
            return;
        };
        let forbs = [forb0, forb1];
        let mut changed = false;
        for ti in 0..2 {
            for kind in MoverKind::GROUND {
                let ci = kind.index();
                if let (Some(rev), Some(profile)) = (&self.reverse[ti][ci], movers.by_kind(kind)) {
                    self.likelihood[ti][ci] = flow_likelihood(
                        rev,
                        nav,
                        profile,
                        forbs[ti],
                        &self.sources[ti][ci],
                        exponent,
                    )
                    .ok();
                    changed = true;
                }
            }
        }
        if changed {
            self.result_rev = self.result_rev.wrapping_add(1);
            self.route_cache.borrow_mut().clear();
        }
    }

    fn cancel_disabled_jobs_for_current_filters(&mut self) {
        let teams = self.last_teams.unwrap_or(FlowTeams::Both);
        let domains = self.last_domains;
        let likelihood_enabled = self.last_likelihood_enabled;
        let keep = |job: &FlowJob| -> bool {
            let team_ok = team_enabled(teams, job.team);
            let domain_ok = match job.kind_job {
                JobKind::Forward => match job.mover.domain() {
                    MoverDomain::Land => domains.land,
                    MoverDomain::Sea => domains.sea,
                    MoverDomain::Air => domains.air,
                },
                JobKind::AmphibForward | JobKind::Reverse => domains.land,
                JobKind::BoatFoot => domains.sea,
            };
            let kind_ok = likelihood_enabled || job.kind_job != JobKind::Reverse;
            team_ok && domain_ok && kind_ok
        };
        if self.active_job.as_ref().is_some_and(|a| !keep(&a.job)) {
            self.active_job = None;
        }
        self.queue.retain(keep);
        self.reconcile_batch_after_cancel();
    }

    fn reconcile_batch_after_cancel(&mut self) {
        let pending = self.queue.len() + usize::from(self.active_job.is_some());
        if pending == 0 {
            self.completed_jobs_in_batch = 0;
            self.total_jobs_in_batch = 0;
        } else {
            self.total_jobs_in_batch = self.completed_jobs_in_batch.saturating_add(pending);
        }
    }

    fn ensure_air_fields(&mut self, heli_profile: &MoverProfile, teams: FlowTeams) -> bool {
        if !self.last_domains.air {
            return false;
        }
        let Some(nav) = self.nav.clone() else {
            return false;
        };
        let mut any_changed = false;
        for team in [DodTeam::Team1, DodTeam::Team2] {
            if !team_enabled(teams, team) {
                continue;
            }
            let ti = team_index(team);
            if self.air[ti].is_some() || self.heli_sources[ti].is_empty() {
                continue;
            }
            let Some(forb) = self.forbidden[ti].clone() else {
                continue;
            };
            let lz_mask = self.lz_mask.get_or_insert_with(|| {
                nav.compute_lz_mask(
                    None,
                    heli_profile.lz_radius_m,
                    heli_profile.lz_max_grade_deg,
                )
            });
            let air = solve_air_field_per_source(
                &nav,
                &self.heli_sources[ti],
                &forb,
                lz_mask,
                MAX_HORIZON_S,
            );
            self.air[ti] = Some(air);
            self.rebuild_merged(ti);
            any_changed = true;
        }
        if any_changed {
            self.result_rev = self.result_rev.wrapping_add(1);
            self.route_cache.borrow_mut().clear();
        }
        any_changed
    }

    fn enqueue_missing_jobs(
        &mut self,
        movers: &MoversConfig,
        teams: FlowTeams,
        likelihood_enabled: bool,
    ) {
        let mut new_forward = Vec::new();
        let mut new_reverse = Vec::new();

        for team in [DodTeam::Team1, DodTeam::Team2] {
            if !team_enabled(teams, team) {
                continue;
            }
            let ti = team_index(team);

            if self.last_domains.land {
                for kind in MoverKind::GROUND {
                    let ci = kind.index();
                    let Some(profile) = movers.by_kind(kind) else {
                        continue;
                    };

                    if !self.sources[ti][ci].is_empty()
                        && self.forward[ti][ci].is_none()
                        && !self.has_job(JobKind::Forward, team, kind)
                    {
                        new_forward.push(FlowJob {
                            generation: self.generation,
                            kind_job: JobKind::Forward,
                            team,
                            mover: kind,
                            profile: profile.clone(),
                        });
                    }

                    if !self.amphib_sources[ti][ci].is_empty()
                        && self.amphib_forward[ti][ci].is_none()
                        && !self.has_job(JobKind::AmphibForward, team, kind)
                    {
                        new_forward.push(FlowJob {
                            generation: self.generation,
                            kind_job: JobKind::AmphibForward,
                            team,
                            mover: kind,
                            profile: profile.clone(),
                        });
                    }

                    if likelihood_enabled
                        && !self.objective_sources[ti].is_empty()
                        && !self.sources[ti][ci].is_empty()
                        && self.reverse[ti][ci].is_none()
                        && !self.has_job(JobKind::Reverse, team, kind)
                    {
                        new_reverse.push(FlowJob {
                            generation: self.generation,
                            kind_job: JobKind::Reverse,
                            team,
                            mover: kind,
                            profile: profile.clone(),
                        });
                    }
                }
            }

            if self.last_domains.sea {
                let boat_ci = MoverKind::Boat.index();
                if !self.sources[ti][boat_ci].is_empty() {
                    if let Some(boat_profile) = movers.by_kind(MoverKind::Boat) {
                        if self.forward[ti][boat_ci].is_none()
                            && !self.has_job(JobKind::Forward, team, MoverKind::Boat)
                        {
                            new_forward.push(FlowJob {
                                generation: self.generation,
                                kind_job: JobKind::Forward,
                                team,
                                mover: MoverKind::Boat,
                                profile: boat_profile.clone(),
                            });
                        } else if let (Some(nav), Some(forb), Some(foot_profile), Some(boat_field)) = (
                            &self.nav,
                            &self.forbidden[ti],
                            movers.by_kind(MoverKind::Foot),
                            &self.forward[ti][boat_ci],
                        ) {
                            if self.shoreline[ti].is_none() {
                                self.shoreline[ti] = Some(extract_shoreline_dismount_sources(
                                    nav,
                                    boat_field,
                                    foot_profile,
                                    boat_profile,
                                    forb,
                                ));
                            }
                            if self.boat_foot[ti].is_none()
                                && self.shoreline[ti]
                                    .as_ref()
                                    .is_some_and(|s| !s.sources.is_empty())
                                && !self.has_job(JobKind::BoatFoot, team, MoverKind::Foot)
                            {
                                new_forward.push(FlowJob {
                                    generation: self.generation,
                                    kind_job: JobKind::BoatFoot,
                                    team,
                                    mover: MoverKind::Foot,
                                    profile: foot_profile.clone(),
                                });
                            }
                        }
                    }
                }
            }
        }

        let added = new_forward.len() + new_reverse.len();
        if added == 0 {
            return;
        }
        let was_idle = !self.is_busy();

        // Prioritize forward wavefronts ahead of any queued reverse jobs.
        if !new_forward.is_empty() {
            self.push_forward_jobs(new_forward);
        }
        self.queue.extend(new_reverse);

        if was_idle {
            self.completed_jobs_in_batch = 0;
            self.total_jobs_in_batch = added;
        } else {
            self.total_jobs_in_batch = self.total_jobs_in_batch.saturating_add(added);
        }
    }

    fn push_forward_jobs(&mut self, jobs: Vec<FlowJob>) {
        let mut existing_rev = VecDeque::new();
        let mut reordered = VecDeque::with_capacity(self.queue.len() + jobs.len());
        while let Some(job) = self.queue.pop_front() {
            if Self::is_forward_job(job.kind_job) {
                reordered.push_back(job);
            } else {
                existing_rev.push_back(job);
            }
        }
        reordered.extend(jobs);
        reordered.extend(existing_rev);
        self.queue = reordered;
    }

    const fn is_forward_job(kind_job: JobKind) -> bool {
        matches!(
            kind_job,
            JobKind::Forward | JobKind::AmphibForward | JobKind::BoatFoot
        )
    }

    fn has_job(&self, kind_job: JobKind, team: DodTeam, mover: MoverKind) -> bool {
        let matches = |j: &FlowJob| {
            j.generation == self.generation
                && j.kind_job == kind_job
                && j.team == team
                && j.mover == mover
        };
        self.active_job.as_ref().is_some_and(|a| matches(&a.job))
            || self.queue.iter().any(matches)
    }

    fn has_pending_forward_for(&self, team: DodTeam) -> bool {
        let matches = |j: &FlowJob| {
            j.generation == self.generation && Self::is_forward_job(j.kind_job) && j.team == team
        };
        self.active_job.as_ref().is_some_and(|a| matches(&a.job))
            || self.queue.iter().any(matches)
    }

    /// Increment generation and drop all cached fields, layer metadata, queues, and GPU texture.
    pub fn invalidate(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.nav = None;
        self.map_name = None;
        self.layer_id = None;
        self.map_size = 0.0;
        self.nav_has_dsm = false;
        self.nav_has_roads = false;
        self.forbidden = [None, None];
        self.sources = Default::default();
        self.heli_sources = Default::default();
        self.amphib_sources = Default::default();
        self.spawn_counts = [[0; MoverKind::COUNT]; 2];
        self.total_team_spawns = [0; 2];
        self.selected_objectives.clear();
        self.has_capturable_cps = false;
        self.has_spawn_data = false;
        self.queue.clear();
        self.active_job = None;
        self.completed_jobs_in_batch = 0;
        self.total_jobs_in_batch = 0;
        self.forward = Default::default();
        self.amphib_forward = Default::default();
        self.amphib_reached_land = [false; 2];
        self.shoreline = [None, None];
        self.boat_foot = [None, None];
        self.air = [None, None];
        self.lz_mask = None;
        self.merged = [None, None];
        self.reverse = Default::default();
        self.likelihood = Default::default();
        self.objective_sources = [Vec::new(), Vec::new()];
        self.last_obj_key = None;
        self.texture = None;
        self.texture_key = None;
        self.result_rev = 0;
        self.route_cache.borrow_mut().clear();
    }

    /// Force the next [`Self::sync_context`] / [`Self::sync_inputs`] call to re-evaluate objective state.
    pub fn mark_objectives_dirty(&mut self) {
        self.last_obj_key = None;
    }

    /// Toggle a capturable objective selection cleanly and mark objectives dirty.
    pub fn set_objective_selected(&mut self, cp_id: i32, enabled: bool) {
        self.selected_objectives.insert(cp_id, enabled);
        self.last_obj_key = None;
    }

    pub fn texture(&self) -> Option<&TextureHandle> {
        self.texture.as_ref()
    }

    /// Rasterize and upload the cached wavefront / contour / likelihood overlay when dirty.
    pub fn update_texture(
        &mut self,
        ctx: &egui::Context,
        teams: FlowTeams,
        mover: Option<MoverKind>,
        cursor_s: f64,
        show_likelihood: bool,
    ) {
        let clean_cursor_s = if cursor_s.is_finite() {
            cursor_s.clamp(0.0, MAX_HORIZON_S)
        } else {
            0.0
        };
        let key = TextureKey {
            generation: self.generation,
            result_rev: self.result_rev,
            teams,
            domains: self.last_domains,
            mover,
            cursor_s_rounded: clean_cursor_s.round() as i32,
            show_likelihood,
        };

        let any_team_displayable = [DodTeam::Team1, DodTeam::Team2].into_iter().any(|team| {
            if !team_enabled(teams, team) {
                return false;
            }
            let ti = team_index(team);
            match mover {
                None => {
                    if self.last_domains.air_only() {
                        self.air[ti].is_some()
                    } else {
                        self.merged[ti].is_some()
                    }
                }
                Some(MoverKind::Heli) => self.last_domains.air && self.air[ti].is_some(),
                Some(MoverKind::Boat) => {
                    self.last_domains.sea
                        && (self.forward[ti][MoverKind::Boat.index()].is_some()
                            || self.boat_foot[ti].is_some())
                }
                Some(k) => {
                    self.last_domains.land
                        && (self.forward[ti][k.index()].is_some()
                            || self.amphib_forward[ti]
                                .get(k.index())
                                .is_some_and(Option::is_some))
                }
            }
        });

        let Some(nav) = &self.nav else {
            self.texture = None;
            self.texture_key = Some(key);
            return;
        };
        if !any_team_displayable {
            self.texture = None;
            self.texture_key = Some(key);
            return;
        }
        if self.texture_key == Some(key) && self.texture.is_some() {
            return;
        }

        let dim = nav.dim();
        if dim == 0 {
            self.texture = None;
            self.texture_key = Some(key);
            return;
        }

        let cursor_f32 = clean_cursor_s as f32;
        let show_t1 = team_enabled(teams, DodTeam::Team1);
        let show_t2 = team_enabled(teams, DodTeam::Team2);
        let mut pixels = vec![Color32::TRANSPARENT; dim * dim];

        for y in 0..dim {
            let row_base = y * dim;
            for x in 0..dim {
                let c = row_base + x;
                let px_t1 = if show_t1 {
                    self.cell_team_rgba(0, x, y, dim, mover, cursor_f32, show_likelihood)
                } else {
                    None
                };
                let px_t2 = if show_t2 {
                    self.cell_team_rgba(1, x, y, dim, mover, cursor_f32, show_likelihood)
                } else {
                    None
                };

                pixels[c] = match (px_t1, px_t2) {
                    (None, None) => Color32::TRANSPARENT,
                    (Some([r, g, b, a]), None) | (None, Some([r, g, b, a])) => {
                        Color32::from_rgba_unmultiplied(r, g, b, a)
                    }
                    (Some(c1), Some(c2)) => blend_contested(c1, c2),
                };
            }
        }

        let image = ColorImage::new([dim, dim], pixels);
        let options = TextureOptions {
            mipmap_mode: None,
            ..TextureOptions::LINEAR
        };
        if let Some(tex) = &mut self.texture {
            tex.set(image, options);
        } else {
            self.texture = Some(ctx.load_texture("opening_flow", image, options));
        }
        self.texture_key = Some(key);
    }

    #[allow(clippy::too_many_arguments)]
    fn cell_team_rgba(
        &self,
        ti: usize,
        x: usize,
        y: usize,
        dim: usize,
        mover: Option<MoverKind>,
        cursor_f32: f32,
        show_likelihood: bool,
    ) -> Option<[u8; 4]> {
        let c = y * dim + x;
        match mover {
            Some(MoverKind::Heli) => {
                if !self.last_domains.air {
                    return None;
                }
                let air = self.air[ti].as_ref()?;
                air_cell_rgba(ti, air, x, y, dim, cursor_f32)
            }
            Some(MoverKind::Boat) => {
                if !self.last_domains.sea {
                    return None;
                }
                let boat = self.forward[ti][MoverKind::Boat.index()].as_ref();
                let foot = self.boat_foot[ti].as_ref();
                if boat.is_none() && foot.is_none() {
                    return None;
                }
                let t = min_cell_time(boat, foot, c);
                if !t.is_finite() || t > cursor_f32 {
                    return None;
                }
                render_cost_cell(ti, x, y, dim, t, cursor_f32, false, 0.0, |nc| {
                    min_cell_time(boat, foot, nc)
                })
            }
            Some(kind) => {
                if !self.last_domains.land {
                    return None;
                }
                let ci = kind.index();
                let ground = self.forward[ti][ci].as_ref();
                let amphib = self.amphib_forward[ti].get(ci).and_then(Option::as_ref);
                if ground.is_none() && amphib.is_none() {
                    return None;
                }
                let t = min_cell_time(ground, amphib, c);
                if !t.is_finite() || t > cursor_f32 {
                    return None;
                }
                let l_val = if show_likelihood {
                    self.cell_likelihood(ti, c, mover, cursor_f32)
                } else {
                    0.0
                };
                render_cost_cell(ti, x, y, dim, t, cursor_f32, show_likelihood, l_val, |nc| {
                    min_cell_time(ground, amphib, nc)
                })
            }
            None => {
                if self.last_domains.air_only() {
                    let air = self.air[ti].as_ref()?;
                    return air_cell_rgba(ti, air, x, y, dim, cursor_f32);
                }
                if let Some(merged) = &self.merged[ti] {
                    let t = merged.time_s[c];
                    if t.is_finite() && t <= cursor_f32 {
                        let slot = merged.winner_slot_cell(c);
                        if slot == WinnerSlot::Air {
                            if self.last_domains.air {
                                if let Some(air) = &self.air[ti] {
                                    return air_cell_rgba(ti, air, x, y, dim, cursor_f32);
                                }
                            }
                            return None;
                        }
                        let show_l = show_likelihood && matches!(slot, WinnerSlot::Ground(_));
                        let l_val = if show_l {
                            self.cell_likelihood(ti, c, None, cursor_f32)
                        } else {
                            0.0
                        };
                        return render_cost_cell(
                            ti,
                            x,
                            y,
                            dim,
                            t,
                            cursor_f32,
                            show_l,
                            l_val,
                            |nc| merged.time_s[nc],
                        );
                    }
                }
                // Show overflight air contours + dimmed non-LZ fill where Ground/Sea has not arrived.
                if self.last_domains.air {
                    if let Some(air) = &self.air[ti] {
                        return air_cell_rgba(ti, air, x, y, dim, cursor_f32);
                    }
                }
                None
            }
        }
    }

    fn cell_likelihood(
        &self,
        ti: usize,
        cell: usize,
        mover: Option<MoverKind>,
        cursor_f32: f32,
    ) -> f32 {
        if !self.last_domains.land {
            return 0.0;
        }
        match mover {
            Some(m) => {
                if m.domain() != MoverDomain::Land {
                    return 0.0;
                }
                class_likelihood_at(
                    self.likelihood[ti][m.index()].as_ref(),
                    self.forward[ti][m.index()].as_ref(),
                    cell,
                    cursor_f32,
                )
            }
            None => {
                let mut best = 0.0_f32;
                for kind in MoverKind::GROUND {
                    let ci = kind.index();
                    let val = class_likelihood_at(
                        self.likelihood[ti][ci].as_ref(),
                        self.forward[ti][ci].as_ref(),
                        cell,
                        cursor_f32,
                    );
                    if val > best {
                        best = val;
                    }
                }
                best
            }
        }
    }

    /// Total number of cache-miss route evaluations performed by [`Self::route_eta`].
    pub fn route_eval_count(&self) -> u64 {
        self.route_eval_count.get()
    }

    /// Trace a validated route and ETA for `team` to `target`.
    ///
    /// When `mover_filter` is `None`, reads the winning [`WinnerSlot`] from the merged
    /// field (or [`AirField`] in air-only / fallback mode) and routes strictly on the
    /// winning unmerged field.
    pub fn route_eta(
        &self,
        team: DodTeam,
        mover_filter: Option<MoverKind>,
        target: Vec2,
        movers: &MoversConfig,
        dsm: Option<&DsmGrid>,
    ) -> Result<(MoverKind, Route), RouteFailure> {
        if !target.x.is_finite() || !target.y.is_finite() {
            return self.compute_route_eta(team, mover_filter, target, movers, dsm);
        }

        let key = RouteCacheKey {
            generation: self.generation,
            result_rev: self.result_rev,
            team: team_index(team) as u8,
            domains: self.last_domains,
            mover_filter,
            target_x_bits: target.x.to_bits(),
            target_y_bits: target.y.to_bits(),
            has_dsm: dsm.is_some(),
        };
        let cached = self.route_cache.borrow().get(&key).cloned();
        if let Some(hit) = cached {
            return hit;
        }

        self.route_eval_count
            .set(self.route_eval_count.get().saturating_add(1));
        let res = self.compute_route_eta(team, mover_filter, target, movers, dsm);
        let mut cache = self.route_cache.borrow_mut();
        if cache.len() >= 64 {
            cache.clear();
        }
        cache.insert(key, res.clone());
        res
    }

    fn compute_route_eta(
        &self,
        team: DodTeam,
        mover_filter: Option<MoverKind>,
        target: Vec2,
        movers: &MoversConfig,
        dsm: Option<&DsmGrid>,
    ) -> Result<(MoverKind, Route), RouteFailure> {
        let ti = team_index(team);
        let nav = self.nav.as_deref().ok_or(RouteFailure::NoPath)?;
        let forb = self.forbidden[ti].as_deref().ok_or(RouteFailure::NoPath)?;

        match mover_filter {
            Some(MoverKind::Heli) => {
                if !self.last_domains.air {
                    return Err(RouteFailure::NoPath);
                }
                let air = self.air[ti].as_ref().ok_or(RouteFailure::NoPath)?;
                return air.route_to(target).map(|route| (MoverKind::Heli, route));
            }
            Some(MoverKind::Boat) => {
                if !self.last_domains.sea {
                    return Err(RouteFailure::NoPath);
                }
                let Some((gx, gy)) = nav.world_to_cell(target) else {
                    return Err(RouteFailure::OutOfBounds);
                };
                let goal_idx = gy * nav.dim() + gx;
                let boat_field = self.forward[ti][MoverKind::Boat.index()]
                    .as_ref()
                    .ok_or(RouteFailure::NoPath)?;
                let boat_profile = movers.by_kind(MoverKind::Boat).ok_or(RouteFailure::NoPath)?;
                if nav.water_depth_m[goal_idx] <= 0.0 {
                    if forb[goal_idx] {
                        return Err(RouteFailure::GoalBlocked);
                    }
                    if boat_field.seeded_sources == 0 {
                        return Err(RouteFailure::StartBlocked);
                    }
                    let foot_field = self.boat_foot[ti].as_ref().ok_or(RouteFailure::NoPath)?;
                    let shoreline = self.shoreline[ti].as_ref().ok_or(RouteFailure::NoPath)?;
                    let foot_profile = movers.by_kind(MoverKind::Foot).ok_or(RouteFailure::NoPath)?;
                    return route_boat_to_land(
                        nav,
                        boat_field,
                        foot_field,
                        shoreline,
                        boat_profile,
                        foot_profile,
                        dsm,
                        forb,
                        target,
                    )
                    .map(|route| (MoverKind::Boat, route));
                }
                return boat_field
                    .route_to_with_mode(target, nav, boat_profile, forb, dsm, DomainMode::Sea)
                    .map(|route| (MoverKind::Boat, route));
            }
            Some(kind) => {
                if !self.last_domains.land {
                    return Err(RouteFailure::NoPath);
                }
                let profile = movers.by_kind(kind).ok_or(RouteFailure::NoPath)?;
                let ci = kind.index();
                let ground_res = self.forward[ti][ci].as_ref().map(|f| {
                    f.route_to_with_mode(target, nav, profile, forb, dsm, DomainMode::Ground)
                });
                let amphib_res = self.amphib_forward[ti]
                    .get(ci)
                    .and_then(Option::as_ref)
                    .map(|f| {
                        f.route_to_with_mode(
                            target,
                            nav,
                            profile,
                            forb,
                            dsm,
                            DomainMode::Amphibious,
                        )
                    });
                return match (ground_res, amphib_res) {
                    (Some(Ok(rg)), Some(Ok(ra))) => {
                        if ra.eta_s < rg.eta_s {
                            Ok((kind, ra))
                        } else {
                            Ok((kind, rg))
                        }
                    }
                    (Some(Ok(r)), _) | (_, Some(Ok(r))) => Ok((kind, r)),
                    (Some(Err(e)), None) | (None, Some(Err(e))) => Err(e),
                    (Some(Err(eg)), Some(Err(ea))) => Err(pick_better_route_error(eg, ea)),
                    (None, None) => Err(RouteFailure::NoPath),
                };
            }
            None => {}
        }

        if self.last_domains.air_only() {
            let air = self.air[ti].as_ref().ok_or(RouteFailure::NoPath)?;
            return air.route_to(target).map(|route| (MoverKind::Heli, route));
        }

        if let Some(merged) = self.merged[ti].as_ref() {
            match merged.winner_slot_at(target) {
                WinnerSlot::Ground(kind) => {
                    let field = self.forward[ti][kind.index()]
                        .as_ref()
                        .ok_or(RouteFailure::NoPath)?;
                    let profile = movers.by_kind(kind).ok_or(RouteFailure::NoPath)?;
                    return field
                        .route_to_with_mode(target, nav, profile, forb, dsm, DomainMode::Ground)
                        .map(|route| (kind, route));
                }
                WinnerSlot::Amphib(kind) => {
                    let field = self.amphib_forward[ti]
                        .get(kind.index())
                        .and_then(Option::as_ref)
                        .ok_or(RouteFailure::NoPath)?;
                    let profile = movers.by_kind(kind).ok_or(RouteFailure::NoPath)?;
                    return field
                        .route_to_with_mode(
                            target,
                            nav,
                            profile,
                            forb,
                            dsm,
                            DomainMode::Amphibious,
                        )
                        .map(|route| (kind, route));
                }
                WinnerSlot::Sea => {
                    let boat_field = self.forward[ti][MoverKind::Boat.index()]
                        .as_ref()
                        .ok_or(RouteFailure::NoPath)?;
                    let boat_profile = movers.by_kind(MoverKind::Boat).ok_or(RouteFailure::NoPath)?;
                    return boat_field
                        .route_to_with_mode(target, nav, boat_profile, forb, dsm, DomainMode::Sea)
                        .map(|route| (MoverKind::Boat, route));
                }
                WinnerSlot::BoatFoot => {
                    let boat_field = self.forward[ti][MoverKind::Boat.index()]
                        .as_ref()
                        .ok_or(RouteFailure::NoPath)?;
                    let foot_field = self.boat_foot[ti].as_ref().ok_or(RouteFailure::NoPath)?;
                    let shoreline = self.shoreline[ti].as_ref().ok_or(RouteFailure::NoPath)?;
                    let boat_profile = movers.by_kind(MoverKind::Boat).ok_or(RouteFailure::NoPath)?;
                    let foot_profile = movers.by_kind(MoverKind::Foot).ok_or(RouteFailure::NoPath)?;
                    return route_boat_to_land(
                        nav,
                        boat_field,
                        foot_field,
                        shoreline,
                        boat_profile,
                        foot_profile,
                        dsm,
                        forb,
                        target,
                    )
                    .map(|route| (MoverKind::Boat, route));
                }
                WinnerSlot::Air => {
                    let air = self.air[ti].as_ref().ok_or(RouteFailure::NoPath)?;
                    return air.route_to(target).map(|route| (MoverKind::Heli, route));
                }
                WinnerSlot::None => {}
            }
        }

        // Preserve specific failure distinctions when no active slot reached `target`.
        let Some((gx, gy)) = nav.world_to_cell(target) else {
            return Err(RouteFailure::OutOfBounds);
        };
        let mut air_start_blocked = false;
        if self.last_domains.air {
            if let Some(air) = &self.air[ti] {
                match air.route_to(target) {
                    Ok(route) => return Ok((MoverKind::Heli, route)),
                    Err(RouteFailure::GoalBlocked) => return Err(RouteFailure::GoalBlocked),
                    Err(RouteFailure::OutOfBounds) => return Err(RouteFailure::OutOfBounds),
                    Err(RouteFailure::StartBlocked) => {
                        air_start_blocked = true;
                    }
                    Err(RouteFailure::BeyondHorizon) => return Err(RouteFailure::BeyondHorizon),
                    Err(RouteFailure::NoPath) => {}
                }
            }
        }

        let goal_idx = gy * nav.dim() + gx;
        if forb[goal_idx] || (nav.is_water_cell(goal_idx) && !self.last_domains.sea) {
            return Err(RouteFailure::GoalBlocked);
        }

        let mut any_field = false;
        let mut any_seeded = false;
        if self.last_domains.land {
            for kind in MoverKind::GROUND {
                let ci = kind.index();
                if let Some(profile) = movers.by_kind(kind) {
                    if let Some(field) = &self.forward[ti][ci] {
                        any_field = true;
                        if field.seeded_sources > 0 {
                            any_seeded = true;
                        }
                        if let Err(RouteFailure::BeyondHorizon) = field.route_to_with_mode(
                            target,
                            nav,
                            profile,
                            forb,
                            dsm,
                            DomainMode::Ground,
                        ) {
                            return Err(RouteFailure::BeyondHorizon);
                        }
                    }
                    if let Some(field) = &self.amphib_forward[ti][ci] {
                        any_field = true;
                        if field.seeded_sources > 0 {
                            any_seeded = true;
                        }
                        if let Err(RouteFailure::BeyondHorizon) = field.route_to_with_mode(
                            target,
                            nav,
                            profile,
                            forb,
                            dsm,
                            DomainMode::Amphibious,
                        ) {
                            return Err(RouteFailure::BeyondHorizon);
                        }
                    }
                }
            }
        }
        if self.last_domains.sea {
            if let (Some(field), Some(profile)) = (
                &self.forward[ti][MoverKind::Boat.index()],
                movers.by_kind(MoverKind::Boat),
            ) {
                any_field = true;
                if field.seeded_sources > 0 {
                    any_seeded = true;
                }
                if let Err(RouteFailure::BeyondHorizon) =
                    field.route_to_with_mode(target, nav, profile, forb, dsm, DomainMode::Sea)
                {
                    return Err(RouteFailure::BeyondHorizon);
                }
            }
            if let (Some(field), Some(profile)) =
                (&self.boat_foot[ti], movers.by_kind(MoverKind::Foot))
            {
                any_field = true;
                if field.seeded_sources > 0 {
                    any_seeded = true;
                }
                if let Err(RouteFailure::BeyondHorizon) =
                    field.route_to_with_mode(target, nav, profile, forb, dsm, DomainMode::Ground)
                {
                    return Err(RouteFailure::BeyondHorizon);
                }
            }
        }
        if (any_field && !any_seeded) || (air_start_blocked && !any_field) {
            Err(RouteFailure::StartBlocked)
        } else {
            Err(RouteFailure::NoPath)
        }
    }

    /// Collect explicit provenance and missing-data notices for the active map, layer, and teams.
    #[allow(dead_code)]
    pub(crate) fn notices(
        &self,
        map: &ActiveMap,
        layer: Option<&DodLayer>,
        teams: FlowTeams,
    ) -> Vec<FlowNotice> {
        self.notices_for(
            map.roads.as_ref().is_some_and(|r| r.tile_count() > 0),
            map.dsm.is_some(),
            layer,
            teams,
        )
    }

    /// Public counterpart to [`Self::notices`] for callers outside `pr-app`.
    pub fn notices_for(
        &self,
        has_roads: bool,
        has_dsm: bool,
        layer: Option<&DodLayer>,
        teams: FlowTeams,
    ) -> Vec<FlowNotice> {
        let mut out = Vec::new();
        if !has_roads {
            out.push(FlowNotice::NoRoads);
        }
        if !has_dsm {
            out.push(FlowNotice::NoDsm);
        }
        if !self.has_spawn_data {
            out.push(FlowNotice::NoSpawnData);
        }

        let mut unseeded_count = 0usize;
        let mut any_enabled_helis = false;
        for team in [DodTeam::Team1, DodTeam::Team2] {
            if !team_enabled(teams, team) {
                continue;
            }
            let ti = team_index(team);
            if self.spawn_counts[ti][MoverKind::Heli.index()] > 0 {
                any_enabled_helis = true;
            }

            let mut completed_non_air: Vec<&CostField> = Vec::new();
            let mut land_seeded = 0usize;
            for f in self.forward[ti][..7].iter().flatten() {
                completed_non_air.push(f);
                land_seeded += f.seeded_sources;
            }
            for f in self.amphib_forward[ti].iter().flatten() {
                completed_non_air.push(f);
                if self.amphib_reached_land[ti] {
                    land_seeded += f.seeded_sources;
                }
            }
            if let Some(f) = &self.forward[ti][MoverKind::Boat.index()] {
                completed_non_air.push(f);
            }
            if let Some(f) = &self.boat_foot[ti] {
                completed_non_air.push(f);
                land_seeded += f.seeded_sources;
            }
            unseeded_count += completed_non_air
                .iter()
                .map(|f| f.unseeded_sources)
                .sum::<usize>();

            let (helis, boats) = layer.map_or((0, 0), |l| l.unmodelled_counts(team));
            let offshore = if self.total_team_spawns[ti] > 0 {
                !self.has_pending_forward_for(team)
                    && !completed_non_air.is_empty()
                    && land_seeded == 0
            } else {
                helis > 0 || boats > 0
            };

            if offshore {
                out.push(FlowNotice::OffshoreUnmodelled { team, helis, boats });
            } else if helis > 0 || boats > 0 {
                out.push(FlowNotice::HelisBoatsUnmodelled { team, helis, boats });
            }
        }

        if any_enabled_helis {
            if self.last_domains.air {
                out.push(FlowNotice::HeliLzIgnoresTrees);
            } else {
                out.push(FlowNotice::AirAvailableOff);
            }
        }

        if unseeded_count > 0 {
            out.push(FlowNotice::UnseededRoofedSpawns {
                count: unseeded_count,
            });
        }
        if self.has_spawn_data && !self.has_capturable_cps {
            out.push(FlowNotice::NoCapturableObjectives);
        }

        out
    }
}

fn min_cell_time(a: Option<&CostField>, b: Option<&CostField>, cell: usize) -> f32 {
    let ta = a.map_or(f32::INFINITY, |f| f.time_s[cell]);
    let tb = b.map_or(f32::INFINITY, |f| f.time_s[cell]);
    ta.min(tb)
}

fn pick_better_route_error(a: RouteFailure, b: RouteFailure) -> RouteFailure {
    fn rank(e: RouteFailure) -> u8 {
        match e {
            RouteFailure::OutOfBounds => 5,
            RouteFailure::GoalBlocked => 4,
            RouteFailure::BeyondHorizon => 3,
            RouteFailure::StartBlocked => 2,
            RouteFailure::NoPath => 1,
        }
    }
    if rank(a) >= rank(b) {
        a
    } else {
        b
    }
}

#[allow(clippy::too_many_arguments)]
fn render_cost_cell(
    ti: usize,
    x: usize,
    y: usize,
    dim: usize,
    t: f32,
    cursor_f32: f32,
    show_likelihood: bool,
    l_val: f32,
    neighbor_time: impl Fn(usize) -> f32,
) -> Option<[u8; 4]> {
    let band = (t / 60.0).floor().max(0.0) as u32;
    let mut is_frontier = false;
    let mut is_band_tick = false;

    for (nx, ny) in neighbor_4(x, y, dim) {
        let nt = neighbor_time(ny * dim + nx);
        if !nt.is_finite() || nt > cursor_f32 {
            is_frontier = true;
        } else {
            let n_band = (nt / 60.0).floor().max(0.0) as u32;
            if band > n_band {
                is_band_tick = true;
            }
        }
    }

    Some(style_team_pixel(
        ti,
        band,
        is_band_tick,
        is_frontier,
        show_likelihood,
        l_val,
    ))
}

fn air_cell_rgba(
    ti: usize,
    air: &AirField,
    x: usize,
    y: usize,
    dim: usize,
    cursor_f32: f32,
) -> Option<[u8; 4]> {
    let c = y * dim + x;
    let t = air.time_s[c];
    if !t.is_finite() || t > cursor_f32 {
        return None;
    }

    let band = (t / 60.0).floor().max(0.0) as u32;
    let mut is_frontier = false;
    let mut is_band_tick = false;
    for (nx, ny) in neighbor_4(x, y, dim) {
        let nt = air.time_s[ny * dim + nx];
        if !nt.is_finite() || nt > cursor_f32 {
            is_frontier = true;
        } else {
            let n_band = (nt / 60.0).floor().max(0.0) as u32;
            if band > n_band {
                is_band_tick = true;
            }
        }
    }

    let mut rgba = style_team_pixel(ti, band, is_band_tick, is_frontier, false, 0.0);
    if !air.lz_clear[c] && !is_band_tick && !is_frontier {
        rgba[3] /= 4;
    }
    Some(rgba)
}

fn sanitize_exponent(exponent: f64) -> f64 {
    if exponent.is_finite() {
        exponent.clamp(MIN_EXPONENT, MAX_EXPONENT)
    } else {
        DEFAULT_EXPONENT
    }
}

fn class_likelihood_at(
    lf: Option<&LikelihoodField>,
    fwd: Option<&CostField>,
    cell: usize,
    cursor_f32: f32,
) -> f32 {
    let (Some(lf), Some(fwd)) = (lf, fwd) else {
        return 0.0;
    };
    let norm_m = lf.max_mass;
    if !(norm_m > 0.0 && norm_m.is_finite()) {
        return 0.0;
    }
    if fwd.time_s[cell] <= cursor_f32 {
        (lf.mass[cell] / norm_m).clamp(0.0, 1.0)
    } else {
        0.0
    }
}

fn neighbor_4(x: usize, y: usize, dim: usize) -> impl Iterator<Item = (usize, usize)> {
    let left = x.checked_sub(1).map(|nx| (nx, y));
    let right = (x + 1 < dim).then_some((x + 1, y));
    let up = y.checked_sub(1).map(|ny| (x, ny));
    let down = (y + 1 < dim).then_some((x, y + 1));
    [left, right, up, down].into_iter().flatten()
}

fn style_team_pixel(
    ti: usize,
    band: u32,
    is_band_tick: bool,
    is_frontier: bool,
    show_likelihood: bool,
    l_val: f32,
) -> [u8; 4] {
    let (base_even, base_odd, hot_rgb) = if ti == 0 {
        // Team 1: crimson -> amber corridor glow
        ([228_u8, 66, 66], [202, 54, 54], [255, 198, 72])
    } else {
        // Team 2: tactical blue -> cyan corridor glow
        ([54_u8, 148, 242], [42, 124, 212], [110, 236, 255])
    };

    let mut rgb = if band.is_multiple_of(2) {
        base_even
    } else {
        base_odd
    };
    let mut alpha = if show_likelihood {
        let glow = l_val.powf(0.45);
        for (c, &hot) in rgb.iter_mut().zip(&hot_rgb) {
            let mixed = f32::from(*c) + (f32::from(hot) - f32::from(*c)) * (0.75 * glow);
            *c = mixed.round().clamp(0.0, 255.0) as u8;
        }
        (52.0 + 150.0 * glow).round().clamp(0.0, 230.0) as u8
    } else if band.is_multiple_of(2) {
        86
    } else {
        66
    };

    if is_band_tick {
        rgb = rgb.map(|c| c.saturating_add(34));
        alpha = alpha.max(145);
    }
    if is_frontier {
        rgb = hot_rgb;
        alpha = alpha.max(198);
    }

    [rgb[0], rgb[1], rgb[2], alpha]
}

fn blend_contested(c1: [u8; 4], c2: [u8; 4]) -> Color32 {
    let a1 = f32::from(c1[3]);
    let a2 = f32::from(c2[3]);
    let sum = a1 + a2;
    if sum <= 0.0 {
        return Color32::TRANSPARENT;
    }
    let balance = (a1.min(a2) / a1.max(a2)).clamp(0.0, 1.0);
    let mix_violet = 0.35 * balance;
    let violet = [188.0_f32, 104.0, 236.0];
    let r = (f32::from(c1[0]) * a1 + f32::from(c2[0]) * a2) / sum;
    let g = (f32::from(c1[1]) * a1 + f32::from(c2[1]) * a2) / sum;
    let b = (f32::from(c1[2]) * a1 + f32::from(c2[2]) * a2) / sum;
    let out_r = (r * (1.0 - mix_violet) + violet[0] * mix_violet)
        .round()
        .clamp(0.0, 255.0) as u8;
    let out_g = (g * (1.0 - mix_violet) + violet[1] * mix_violet)
        .round()
        .clamp(0.0, 255.0) as u8;
    let out_b = (b * (1.0 - mix_violet) + violet[2] * mix_violet)
        .round()
        .clamp(0.0, 255.0) as u8;
    let out_a = c1[3].max(c2[3]).min(230);
    Color32::from_rgba_unmultiplied(out_r, out_g, out_b, out_a)
}

fn build_enemy_dod_mask(
    grid: &NavGrid,
    layer: Option<&DodLayer>,
    enemy: DodTeam,
    map_size: f64,
    cell_count: usize,
) -> Vec<bool> {
    let Some(layer) = layer else {
        return vec![false; cell_count];
    };
    let polys: Vec<([f64; 4], Vec<Vec2>)> = layer
        .zones
        .iter()
        .filter(|z| z.team == enemy)
        .filter_map(|z| {
            let pts = z.map_points(map_size);
            if pts.len() < 3 {
                return None;
            }
            let mut min_x = f64::INFINITY;
            let mut max_x = f64::NEG_INFINITY;
            let mut min_y = f64::INFINITY;
            let mut max_y = f64::NEG_INFINITY;
            for p in &pts {
                min_x = min_x.min(p.x);
                max_x = max_x.max(p.x);
                min_y = min_y.min(p.y);
                max_y = max_y.max(p.y);
            }
            Some(([min_x, max_x, min_y, max_y], pts))
        })
        .collect();

    if polys.is_empty() {
        return vec![false; cell_count];
    }

    grid.forbid_from(|pt| {
        polys.iter().any(|([min_x, max_x, min_y, max_y], pts)| {
            pt.x >= *min_x
                && pt.x <= *max_x
                && pt.y >= *min_y
                && pt.y <= *max_y
                && point_in_polygon(pt, pts)
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use pr_core::{
        DsmTile, LayerAssets, LayerControlPoint, LayerSpawnCluster, SpawnKind, DSM_TILE_CELLS,
        DSM_TILE_DIM,
    };

    fn flat_ground(map_size: f64, water_level: Option<f64>) -> Heightmap {
        Heightmap::new(3, map_size, 100.0, vec![32_768; 9])
            .expect("flat ground")
            .with_water_level(water_level)
    }

    fn test_layer() -> DodLayer {
        DodLayer {
            id: "gpm_cq/64".to_owned(),
            label: "AAS 64".to_owned(),
            team1: Some("mec".to_owned()),
            team2: Some("usa".to_owned()),
            zones: Vec::new(),
            emplacements: Vec::new(),
            assets: LayerAssets::default(),
            spawns: vec![
                LayerSpawnCluster {
                    team: DodTeam::Team1,
                    cp: 1,
                    group: 1,
                    n: 12,
                    bf2_x: -400.0,
                    bf2_z: 0.0,
                    radius_m: 10.0,
                    kind: SpawnKind::MainBase,
                },
                LayerSpawnCluster {
                    team: DodTeam::Team2,
                    cp: 2,
                    group: 1,
                    n: 12,
                    bf2_x: 400.0,
                    bf2_z: 0.0,
                    radius_m: 10.0,
                    kind: SpawnKind::MainBase,
                },
            ],
            control_points: vec![
                LayerControlPoint {
                    id: 1,
                    name: "MEC Main".to_owned(),
                    team: Some(DodTeam::Team1),
                    bf2_x: -400.0,
                    bf2_z: 0.0,
                    sgid: 1,
                    fixed: true,
                },
                LayerControlPoint {
                    id: 2,
                    name: "US Main".to_owned(),
                    team: Some(DodTeam::Team2),
                    bf2_x: 400.0,
                    bf2_z: 0.0,
                    sgid: 2,
                    fixed: true,
                },
                LayerControlPoint {
                    id: 10,
                    name: "Center Flag".to_owned(),
                    team: None,
                    bf2_x: 0.0,
                    bf2_z: 0.0,
                    sgid: 10,
                    fixed: false,
                },
            ],
            transports: Vec::new(),
            unmodelled_helis: [0, 2],
            unmodelled_boats: [0, 1],
        }
    }

    #[test]
    fn team_label_uses_uppercased_faction_or_color_fallback() {
        let mut layer = test_layer();
        assert_eq!(team_label(DodTeam::Team1, Some(&layer)), "MEC");
        assert_eq!(team_label(DodTeam::Team2, Some(&layer)), "USA");

        layer.team1 = Some("   ".to_owned());
        layer.team2 = None;
        assert_eq!(team_label(DodTeam::Team1, Some(&layer)), "RED");
        assert_eq!(team_label(DodTeam::Team2, Some(&layer)), "BLUE");
        assert_eq!(team_label(DodTeam::Team1, None), "RED");
        assert_eq!(team_label(DodTeam::Team2, None), "BLUE");
    }

    #[test]
    fn advance_ignores_invalid_inputs_and_wraps_cleanly() {
        let mut flow = FlowState {
            cursor_s: 250.0,
            ..Default::default()
        };
        flow.advance(f64::NAN, 300.0);
        flow.advance(-1.0, 300.0);
        flow.advance(0.0, 300.0);
        flow.advance(1.0, f64::INFINITY);
        flow.advance(1.0, 0.0);
        assert_eq!(flow.cursor_s, 250.0);

        flow.speed_x = 1.0;
        flow.advance(1.0, 300.0); // 250 + 60 = 310 -> wraps 10 s past MIN_CURSOR_S (0) -> 10
        assert!((flow.cursor_s - 10.0).abs() < 1e-9);
    }

    #[test]
    fn pump_respects_budget_and_cursor_playback_incurs_zero_pops() {
        let movers = MoversConfig::load_default().expect("movers");
        let ground = flat_ground(1024.0, None);
        let layer = test_layer();
        let mut flow = FlowState::default();

        flow.sync_inputs(
            "test_map",
            1024.0,
            &ground,
            None,
            None,
            Some(&layer),
            &movers,
            &[],
            FlowTeams::Both,
            true,
            4.0,
        );
        assert!(flow.is_busy());
        assert_eq!(flow.queued_jobs(), 4); // T1/T2 Forward + Reverse Foot

        let first = flow.pump(120);
        assert!(first <= 120);
        assert!(flow.is_busy());

        while flow.is_busy() {
            let p = flow.pump(500);
            assert!(p <= 500);
        }
        assert!(flow.has_results());

        let pops_after_solve = flow.total_pops_executed();
        let ctx = egui::Context::default();
        flow.update_texture(&ctx, FlowTeams::Both, None, 180.0, true);
        flow.advance(0.5, 300.0);
        flow.update_texture(&ctx, FlowTeams::Both, None, flow.cursor_s, true);
        assert_eq!(flow.total_pops_executed(), pops_after_solve);
    }

    #[test]
    fn objective_and_exponent_changes_preserve_forward_fields() {
        let movers = MoversConfig::load_default().expect("movers");
        let ground = flat_ground(1024.0, None);
        let layer = test_layer();
        let mut flow = FlowState::default();

        flow.sync_inputs(
            "test_map",
            1024.0,
            &ground,
            None,
            None,
            Some(&layer),
            &movers,
            &[],
            FlowTeams::Team1,
            true,
            4.0,
        );
        while flow.is_busy() {
            flow.pump(BUDGET_POPS_NATIVE);
        }
        let pops_initial = flow.total_pops_executed();

        // Changing exponent must recompute likelihood in 0 Dijkstra pops.
        flow.sync_inputs(
            "test_map",
            1024.0,
            &ground,
            None,
            None,
            Some(&layer),
            &movers,
            &[],
            FlowTeams::Team1,
            true,
            8.0,
        );
        assert!(!flow.is_busy());
        assert_eq!(flow.total_pops_executed(), pops_initial);

        // Changing selected objectives keeps Forward intact and re-queues only Reverse.
        flow.selected_objectives.insert(10, false);
        flow.mark_objectives_dirty();
        flow.sync_inputs(
            "test_map",
            1024.0,
            &ground,
            None,
            None,
            Some(&layer),
            &movers,
            &[],
            FlowTeams::Team1,
            true,
            8.0,
        );
        assert!(flow.has_results());
        assert_eq!(flow.queued_jobs(), 0); // 0 selected objectives -> no Reverse queued
        assert_eq!(flow.total_pops_executed(), pops_initial);

        let gen_before = flow.generation();
        flow.invalidate();
        assert_eq!(flow.generation(), gen_before + 1);
        assert!(!flow.has_results());
        assert!(flow.texture().is_none());
    }

    #[test]
    fn notices_report_missing_data_offshore_and_roofed_spawns() {
        let movers = MoversConfig::load_default().expect("movers");
        let mut layer = test_layer();
        layer.spawns.truncate(1); // Only Team 1 has ground spawns; Team 2 has helis/boats only.
        layer.spawns[0].bf2_x = -400.0;
        layer.spawns[0].bf2_z = -16.0; // Map (112, 528): center of 32x32 m tile (3, 16)
        layer.spawns[0].radius_m = 0.0; // Snap radius = 2 * 4 m = 8 m < 16 m to tile edge
        layer.control_points.retain(|cp| cp.fixed); // No capturable CPs.

        // Cover all of 32x32 m tile (3, 16) (x=96..128, y=512..544) with a 10 m AGL roof.
        let ground = flat_ground(1024.0, None);
        let mut heights = Box::new([0u8; DSM_TILE_CELLS]);
        for ly in 0..DSM_TILE_DIM {
            for lx in 0..DSM_TILE_DIM {
                heights[ly * DSM_TILE_DIM + lx] = 20;
            }
        }
        let dsm = DsmGrid::new(
            1024,
            1.0,
            0.5,
            vec![DsmTile {
                tx: 3,
                ty: 16,
                heights,
            }],
        )
        .expect("dsm");

        let mut flow = FlowState::default();
        flow.sync_inputs(
            "roofed",
            1024.0,
            &ground,
            Some(&dsm),
            None,
            Some(&layer),
            &movers,
            &[],
            FlowTeams::Both,
            false,
            4.0,
        );
        while flow.is_busy() {
            flow.pump(BUDGET_POPS_NATIVE);
        }

        let notices = flow.notices_for(false, true, Some(&layer), FlowTeams::Both);
        assert!(notices.contains(&FlowNotice::NoRoads));
        assert!(!notices.contains(&FlowNotice::NoDsm));
        assert!(notices.contains(&FlowNotice::NoCapturableObjectives));
        assert!(notices.contains(&FlowNotice::OffshoreUnmodelled {
            team: DodTeam::Team2,
            helis: 2,
            boats: 1,
        }));
        assert!(notices
            .iter()
            .any(|n| matches!(n, FlowNotice::UnseededRoofedSpawns { count } if *count > 0)));
    }

    #[test]
    fn route_eta_resolves_merged_winner_and_preserves_failure_reasons() {
        let movers = MoversConfig::load_default().expect("movers");
        let ground = flat_ground(1024.0, None);
        let layer = test_layer();
        let mut flow = FlowState::default();

        flow.sync_inputs(
            "route_test",
            1024.0,
            &ground,
            None,
            None,
            Some(&layer),
            &movers,
            &[],
            FlowTeams::Team1,
            false,
            4.0,
        );
        while flow.is_busy() {
            flow.pump(BUDGET_POPS_NATIVE);
        }

        let (winner, route) = flow
            .route_eta(DodTeam::Team1, None, Vec2::new(512.0, 512.0), &movers, None)
            .expect("reachable center");
        assert_eq!(winner, MoverKind::Foot);
        assert!(route.eta_s > 0.0 && route.eta_s < MAX_HORIZON_S);
        assert!(route.polyline.len() >= 2);

        assert_eq!(
            flow.route_eta(DodTeam::Team1, None, Vec2::new(-5.0, 512.0), &movers, None),
            Err(RouteFailure::OutOfBounds)
        );
        // Team 1 cannot enter Team 2's main-base DOD if present; test OOB and unreached.
        assert_eq!(
            flow.route_eta(
                DodTeam::Team1,
                Some(MoverKind::Tank),
                Vec2::new(512.0, 512.0),
                &movers,
                None
            ),
            Err(RouteFailure::NoPath)
        );
    }

    #[test]
    fn route_eta_caches_repeated_calls_for_same_key() {
        let movers = MoversConfig::load_default().expect("movers");
        let ground = flat_ground(8192.0, None);
        let mut layer = test_layer();
        // Place Team 1 spawn near the West edge so East-edge targets are BeyondHorizon for Foot.
        layer.spawns[0].bf2_x = -3900.0;
        let mut flow = FlowState::default();

        flow.sync_inputs(
            "route_cache_test",
            8192.0,
            &ground,
            None,
            None,
            Some(&layer),
            &movers,
            &[],
            FlowTeams::Team1,
            false,
            4.0,
        );
        while flow.is_busy() {
            flow.pump(BUDGET_POPS_NATIVE);
        }
        assert_eq!(flow.route_eval_count(), 0);

        // 1. Ok(...) result caches across repeated calls.
        let near_target = Vec2::new(600.0, 4096.0);
        let first_ok = flow.route_eta(DodTeam::Team1, None, near_target, &movers, None);
        assert!(first_ok.is_ok());
        assert_eq!(flow.route_eval_count(), 1);
        for _ in 0..4 {
            assert_eq!(
                flow.route_eta(DodTeam::Team1, None, near_target, &movers, None),
                first_ok
            );
        }
        assert_eq!(flow.route_eval_count(), 1);

        // 2. Err(BeyondHorizon) caches across repeated calls.
        let far_target = Vec2::new(8000.0, 4096.0);
        let far_res = flow.route_eta(DodTeam::Team1, None, far_target, &movers, None);
        assert_eq!(far_res, Err(RouteFailure::BeyondHorizon));
        assert_eq!(flow.route_eval_count(), 2);
        for _ in 0..4 {
            assert_eq!(
                flow.route_eta(DodTeam::Team1, None, far_target, &movers, None),
                Err(RouteFailure::BeyondHorizon)
            );
        }
        assert_eq!(flow.route_eval_count(), 2);

        // 3. Err(NoPath) caches across repeated calls.
        let no_path_res =
            flow.route_eta(DodTeam::Team1, Some(MoverKind::Tank), near_target, &movers, None);
        assert_eq!(no_path_res, Err(RouteFailure::NoPath));
        assert_eq!(flow.route_eval_count(), 3);
        for _ in 0..4 {
            assert_eq!(
                flow.route_eta(DodTeam::Team1, Some(MoverKind::Tank), near_target, &movers, None),
                Err(RouteFailure::NoPath)
            );
        }
        assert_eq!(flow.route_eval_count(), 3);

        // 4. Changing target triggers a fresh cache miss.
        let other_target = Vec2::new(650.0, 4096.0);
        assert!(flow
            .route_eta(DodTeam::Team1, None, other_target, &movers, None)
            .is_ok());
        assert_eq!(flow.route_eval_count(), 4);

        // 5. invalidate() clears the cache and bumps generation, causing a fresh miss on re-sync.
        flow.invalidate();
        assert_eq!(
            flow.route_eta(DodTeam::Team1, None, near_target, &movers, None),
            Err(RouteFailure::NoPath)
        );
        assert_eq!(flow.route_eval_count(), 5);
    }

    #[test]
    fn flow_domains_toggling_updates_merged_texture_and_route_cache() {
        use pr_core::LayerTransportSpawn;

        let movers = MoversConfig::load_default().expect("movers");
        let ground = flat_ground(1024.0, None);
        let mut layer = test_layer();
        layer.transports.push(LayerTransportSpawn {
            template: "us_the_uh60".to_owned(),
            kind: MoverKind::Heli,
            team: DodTeam::Team1,
            bf2_x: -400.0,
            bf2_z: 0.0,
            yaw_deg: 0.0,
            seats: 8,
            cp: 1,
            delay_s: 0,
            once: false,
            amphibious: false,
        });

        let mut flow = FlowState::default();
        assert_eq!(
            flow.domains(),
            FlowDomains {
                land: true,
                sea: true,
                air: false,
            }
        );

        flow.sync_inputs(
            "domains_test",
            1024.0,
            &ground,
            None,
            None,
            Some(&layer),
            &movers,
            &[],
            FlowTeams::Team1,
            false,
            4.0,
        );
        while flow.is_busy() {
            flow.pump(BUDGET_POPS_NATIVE);
        }
        assert!(flow.air[0].is_none());
        let pops_land = flow.total_pops_executed();

        let target = Vec2::new(512.0, 512.0);
        let (winner_land, _) = flow
            .route_eta(DodTeam::Team1, None, target, &movers, None)
            .expect("land route");
        assert_eq!(winner_land, MoverKind::Foot);
        let evals_before_air = flow.route_eval_count();

        // Enabling AIR computes air[0] synchronously (0 Dijkstra pops) and invalidates caches.
        let rev_before = flow.result_rev;
        flow.set_domains(FlowDomains {
            land: true,
            sea: true,
            air: true,
        });
        assert_eq!(flow.total_pops_executed(), pops_land);
        assert!(flow.air[0].is_some());
        assert!(flow.result_rev > rev_before);
        assert!(flow.route_cache.borrow().is_empty());

        let (winner_air, route_air) = flow
            .route_eta(DodTeam::Team1, None, target, &movers, None)
            .expect("heli beats foot across map");
        assert_eq!(winner_air, MoverKind::Heli);
        assert_eq!(flow.route_eval_count(), evals_before_air + 1);
        assert!(route_air.eta_s > 0.0);

        // Switching to land-only drops Air from merged and restores Foot without extra pops.
        flow.set_domains(FlowDomains {
            land: true,
            sea: false,
            air: false,
        });
        assert_eq!(flow.total_pops_executed(), pops_land);
        let (winner_back, _) = flow
            .route_eta(DodTeam::Team1, None, target, &movers, None)
            .expect("foot route restored");
        assert_eq!(winner_back, MoverKind::Foot);

        // Disabling all domains makes texture clear cleanly and returns NoPath.
        flow.set_domains(FlowDomains {
            land: false,
            sea: false,
            air: false,
        });
        let ctx = egui::Context::default();
        flow.update_texture(&ctx, FlowTeams::Team1, None, 300.0, false);
        assert!(flow.texture().is_none());
        assert_eq!(
            flow.route_eta(DodTeam::Team1, None, target, &movers, None),
            Err(RouteFailure::NoPath)
        );
    }

    #[test]
    fn zero_beach_water_map_does_not_requeue_boat_foot() {
        use pr_core::LayerTransportSpawn;

        let movers = MoversConfig::load_default().expect("movers");
        let all_water = Heightmap::new(3, 1024.0, 100.0, vec![0; 9])
            .expect("water heightmap")
            .with_water_level(Some(20.0));
        let mut layer = test_layer();
        layer.spawns.clear();
        layer.transports.push(LayerTransportSpawn {
            template: "boat_rib_gpmg".to_owned(),
            kind: MoverKind::Boat,
            team: DodTeam::Team1,
            bf2_x: -400.0,
            bf2_z: 0.0,
            yaw_deg: 0.0,
            seats: 8,
            cp: 1,
            delay_s: 0,
            once: false,
            amphibious: false,
        });

        let mut flow = FlowState::default();
        flow.sync_inputs(
            "water_only",
            1024.0,
            &all_water,
            None,
            None,
            Some(&layer),
            &movers,
            &[],
            FlowTeams::Team1,
            false,
            4.0,
        );
        while flow.is_busy() {
            flow.pump(BUDGET_POPS_NATIVE);
        }

        assert!(flow.forward[0][MoverKind::Boat.index()].is_some());
        assert!(flow.shoreline[0]
            .as_ref()
            .is_some_and(|s| s.sources.is_empty()));
        assert!(flow.boat_foot[0].is_none());

        let pops_after = flow.total_pops_executed();
        for _ in 0..5 {
            flow.sync_inputs(
                "water_only",
                1024.0,
                &all_water,
                None,
                None,
                Some(&layer),
                &movers,
                &[],
                FlowTeams::Team1,
                false,
                4.0,
            );
            assert!(!flow.is_busy());
            assert_eq!(flow.queued_jobs(), 0);
            assert!(!flow.has_pending_forward_for(DodTeam::Team1));
        }
        assert_eq!(flow.total_pops_executed(), pops_after);

        let notices = flow.notices_for(false, false, Some(&layer), FlowTeams::Team1);
        assert!(notices.contains(&FlowNotice::OffshoreUnmodelled {
            team: DodTeam::Team1,
            helis: 0,
            boats: 0,
        }));
    }

    #[test]
    fn reverse_jobs_only_queued_for_non_amphibious_ground_movers() {
        use pr_core::LayerTransportSpawn;

        let movers = MoversConfig::load_default().expect("movers");
        let ground = flat_ground(1024.0, None);
        let mut layer = test_layer();
        layer.spawns.truncate(1); // Foot for Team 1
        layer.transports = vec![
            LayerTransportSpawn {
                template: "us_apc_aavp7a1".to_owned(),
                kind: MoverKind::ApcTracked,
                team: DodTeam::Team1,
                bf2_x: -380.0,
                bf2_z: 0.0,
                yaw_deg: 0.0,
                seats: 14,
                cp: 1,
                delay_s: 0,
                once: false,
                amphibious: true,
            },
            LayerTransportSpawn {
                template: "boat_rib_gpmg".to_owned(),
                kind: MoverKind::Boat,
                team: DodTeam::Team1,
                bf2_x: -360.0,
                bf2_z: 0.0,
                yaw_deg: 0.0,
                seats: 8,
                cp: 1,
                delay_s: 0,
                once: false,
                amphibious: false,
            },
            LayerTransportSpawn {
                template: "us_the_uh60".to_owned(),
                kind: MoverKind::Heli,
                team: DodTeam::Team1,
                bf2_x: -350.0,
                bf2_z: 0.0,
                yaw_deg: 0.0,
                seats: 8,
                cp: 1,
                delay_s: 0,
                once: false,
                amphibious: false,
            },
        ];

        let mut flow = FlowState::default();
        flow.set_domains(FlowDomains {
            land: true,
            sea: true,
            air: true,
        });
        flow.sync_inputs(
            "reverse_scope",
            1024.0,
            &ground,
            None,
            None,
            Some(&layer),
            &movers,
            &[],
            FlowTeams::Team1,
            true,
            4.0,
        );

        let rev_movers: Vec<MoverKind> = flow
            .queue
            .iter()
            .filter(|j| j.kind_job == JobKind::Reverse)
            .map(|j| j.mover)
            .collect();
        assert_eq!(rev_movers, vec![MoverKind::Foot]);
        assert!(flow.has_pending_forward_for(DodTeam::Team1));

        while flow.is_busy() {
            flow.pump(BUDGET_POPS_NATIVE);
        }
        assert!(flow.reverse[0][MoverKind::Foot.index()].is_some());
        assert!(flow.reverse[0][MoverKind::ApcTracked.index()].is_none());
        assert!(flow.likelihood[0][MoverKind::ApcTracked.index()].is_none());
    }

    #[test]
    fn air_only_goal_blocked_on_unclear_lz_and_air_notices() {
        use pr_core::LayerTransportSpawn;

        let movers = MoversConfig::load_default().expect("movers");
        let ground = flat_ground(1024.0, None);
        let mut layer = test_layer();
        layer.spawns.clear();
        layer.transports.push(LayerTransportSpawn {
            template: "us_the_uh60".to_owned(),
            kind: MoverKind::Heli,
            team: DodTeam::Team1,
            bf2_x: -400.0,
            bf2_z: 0.0,
            yaw_deg: 0.0,
            seats: 8,
            cp: 1,
            delay_s: 0,
            once: false,
            amphibious: false,
        });

        // Cover tile (16, 16) around (528, 528) with a 10 m AGL roof so LZ is blocked there.
        let mut heights = Box::new([0u8; DSM_TILE_CELLS]);
        for v in heights.iter_mut() {
            *v = 20;
        }
        let dsm = DsmGrid::new(
            1024,
            1.0,
            0.5,
            vec![DsmTile {
                tx: 16,
                ty: 16,
                heights,
            }],
        )
        .expect("dsm");

        let mut flow = FlowState::default();
        flow.sync_inputs(
            "air_lz_test",
            1024.0,
            &ground,
            Some(&dsm),
            None,
            Some(&layer),
            &movers,
            &[],
            FlowTeams::Team1,
            false,
            4.0,
        );
        let notices_off = flow.notices_for(false, true, Some(&layer), FlowTeams::Team1);
        assert!(notices_off.contains(&FlowNotice::AirAvailableOff));
        assert!(!notices_off.contains(&FlowNotice::HeliLzIgnoresTrees));

        flow.set_domains(FlowDomains {
            land: false,
            sea: false,
            air: true,
        });
        assert!(flow.has_results());

        let notices_on = flow.notices_for(false, true, Some(&layer), FlowTeams::Team1);
        assert!(notices_on.contains(&FlowNotice::HeliLzIgnoresTrees));
        assert!(!notices_on.contains(&FlowNotice::AirAvailableOff));

        // Roofed center (528, 528) is !lz_clear -> GoalBlocked in both Heli and air_only Any asset.
        let blocked_pt = Vec2::new(528.0, 528.0);
        assert_eq!(
            flow.route_eta(DodTeam::Team1, None, blocked_pt, &movers, Some(&dsm)),
            Err(RouteFailure::GoalBlocked)
        );
        assert_eq!(
            flow.route_eta(
                DodTeam::Team1,
                Some(MoverKind::Heli),
                blocked_pt,
                &movers,
                Some(&dsm)
            ),
            Err(RouteFailure::GoalBlocked)
        );

        // Open ground (300, 512) is lz_clear -> Ok(Heli).
        let (winner, route) = flow
            .route_eta(
                DodTeam::Team1,
                None,
                Vec2::new(300.0, 512.0),
                &movers,
                Some(&dsm),
            )
            .expect("clear LZ");
        assert_eq!(winner, MoverKind::Heli);
        assert!(route.eta_s > 0.0);

        // Air texture rasterizes dimmed non-LZ fill + continuous contours without panic.
        let ctx = egui::Context::default();
        flow.update_texture(&ctx, FlowTeams::Team1, None, 300.0, false);
        assert!(flow.texture().is_some());
    }

    #[test]
    fn mixed_amphibious_and_ground_same_class_splits_cleanly() {
        use pr_core::LayerTransportSpawn;

        let movers = MoversConfig::load_default().expect("movers");
        let ground = flat_ground(1024.0, None);
        let mut layer = test_layer();
        layer.spawns.clear();
        layer.transports = vec![
            LayerTransportSpawn {
                template: "us_ifv_m2a2".to_owned(),
                kind: MoverKind::ApcTracked,
                team: DodTeam::Team1,
                bf2_x: -400.0,
                bf2_z: 0.0,
                yaw_deg: 0.0,
                seats: 6,
                cp: 1,
                delay_s: 0,
                once: false,
                amphibious: false,
            },
            LayerTransportSpawn {
                template: "us_apc_aavp7a1".to_owned(),
                kind: MoverKind::ApcTracked,
                team: DodTeam::Team1,
                bf2_x: -200.0,
                bf2_z: 0.0,
                yaw_deg: 0.0,
                seats: 14,
                cp: 1,
                delay_s: 0,
                once: false,
                amphibious: true,
            },
        ];

        let mut flow = FlowState::default();
        flow.sync_inputs(
            "mixed_apc",
            1024.0,
            &ground,
            None,
            None,
            Some(&layer),
            &movers,
            &[],
            FlowTeams::Team1,
            false,
            4.0,
        );
        while flow.is_busy() {
            flow.pump(BUDGET_POPS_NATIVE);
        }

        assert_eq!(flow.spawn_counts(DodTeam::Team1)[MoverKind::ApcTracked.index()], 2);
        assert!(flow.class_has_spawns(FlowTeams::Team1, MoverKind::ApcTracked));
        assert_eq!(flow.sources[0][MoverKind::ApcTracked.index()].len(), 1);
        assert_eq!(flow.amphib_sources[0][MoverKind::ApcTracked.index()].len(), 1);

        // Target closer to the amphibious spawn wins via AmphibForward (amphibious == true).
        let (winner, route) = flow
            .route_eta(
                DodTeam::Team1,
                Some(MoverKind::ApcTracked),
                Vec2::new(600.0, 512.0),
                &movers,
                None,
            )
            .expect("reachable");
        assert_eq!(winner, MoverKind::ApcTracked);
        assert!(route.amphibious);
    }

    #[test]
    fn mark_objectives_dirty_bumps_rev_and_invalidate_clears_metadata() {
        let movers = MoversConfig::load_default().expect("movers");
        let ground = flat_ground(1024.0, None);
        let layer = test_layer();
        let mut flow = FlowState::default();

        flow.sync_inputs(
            "obj_rev",
            1024.0,
            &ground,
            None,
            None,
            Some(&layer),
            &movers,
            &[],
            FlowTeams::Team1,
            true,
            4.0,
        );
        while flow.is_busy() {
            flow.pump(BUDGET_POPS_NATIVE);
        }
        assert!(flow.likelihood[0][MoverKind::Foot.index()].is_some());
        let rev_before = flow.result_rev;

        // Unchecking all objectives and calling mark_objectives_dirty() must still bump result_rev.
        flow.set_objective_selected(10, false);
        flow.sync_inputs(
            "obj_rev",
            1024.0,
            &ground,
            None,
            None,
            Some(&layer),
            &movers,
            &[],
            FlowTeams::Team1,
            true,
            4.0,
        );
        assert!(flow.likelihood[0][MoverKind::Foot.index()].is_none());
        assert!(flow.result_rev > rev_before);

        flow.invalidate();
        assert_eq!(flow.spawn_counts(DodTeam::Team1), [0; MoverKind::COUNT]);
        assert!(flow.selected_objectives.is_empty());
        assert!(!flow.has_capturable_cps());
        assert!(!flow.has_spawn_data());
        assert!(!flow.has_results());
    }
}
