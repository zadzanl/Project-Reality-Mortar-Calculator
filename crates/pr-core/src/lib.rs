//! Ballistics, coordinate grid, heightmap sampling and terrain checks for
//! Project Reality: BF2 indirect-fire weapons.
//!
//! No UI or filesystem dependencies, so every front end can share it.

pub mod ballistics;
pub mod dod;
pub mod dsm;
pub mod grid;
pub mod heightmap;
pub mod movers;
pub mod roads;
pub mod routing;
pub mod trajectory;
pub mod weapons;

pub use ballistics::{
    calculate_azimuth, calculate_distance, check_direct_los, check_direct_los_with_dsm,
    check_near_obstacle, check_terrain_and_dsm_clearance, check_terrain_clearance, check_traverse,
    compute_dispersion, compute_fire_from_ring, default_locked_elev_deg, degrees_to_mils,
    is_within_traverse, mils_to_degrees, parking_delta_for_shooter, radians_to_degrees,
    radians_to_mils, range_envelope, shortest_angle_diff_deg, sight_setting, solve_firing_solution,
    solve_pod_timed, solve_with_terrain, solve_with_terrain_and_dsm, solve_zero_aim,
    terrain_range_envelope, zero_locked_elev_deg, ArcMode, CollisionKind, DirectLosCheck,
    DispersionEllipse, FireFromOptions, FireFromRing, FireFromSample, FiringSolution, NearObstacle,
    ObstacleCheck, ParkStatus, ParkingDelta, PodTimedCue, SightSetting, SolutionError,
    SolutionWarning, SolveOptions, TerrainCollision, TrajectoryPoint, TraverseCheck,
    ZeroAimSolution,
};
pub use dod::{
    bf2_to_map, clean_polygon, point_in_polygon, signed_area2, triangulate_polygon, DodCatalog,
    DodLayer, DodTeam, DodZone, LayerAssets, LayerControlPoint, LayerEmplacement,
    LayerSpawnCluster, LayerTransportSpawn, LayerVehicleSpawn, MortarStatus, OpeningSource,
    SpawnKind, WeaponAvailability, AIR_SEA_OOB_HALF_MAP_MULT,
};
pub use dsm::{
    DsmCellSpan, DsmError, DsmGrid, DsmTile, DSM_TILE_CELLS, DSM_TILE_DIM, MAX_DSM_GRID,
    MAX_DSM_TILES,
};
pub use grid::{
    grid_to_xy, parse_grid_ref, pr_grid_offset, pr_grid_scale, pr_keypad_scale, xy_to_grid,
    GridRef, GRID_COLUMNS,
};
pub use heightmap::Heightmap;
pub use movers::{
    AirFlightProfile, HeliArchitecture, HeliCatalog, HeliCatalogError, HeliProfile, HeliReference,
    MoverDomain, MoverKind, MoverProfile, MoversConfig, MoversError, HELI_CRUISE_EFFICIENCY,
    HELI_MANEUVER_EFFICIENCY, HELI_PILOT_ENTRY_S, HELI_WARMUP_MARGIN_S,
};
pub use roads::{
    RoadClass, RoadError, RoadGrid, RoadTile, MAX_ROAD_GRID, MAX_ROAD_TILES, ROAD_TILE_CELLS,
    ROAD_TILE_DIM,
};
pub use routing::{
    air_flight_time_s, extract_shoreline_dismount_sources, flight_time_1d, flow_likelihood,
    route_boat_to_land, solve_air_field, solve_air_field_per_source, AirField, AirSource,
    CostField, DomainMode, FieldSearch, LikelihoodField, MergedField, NavGrid, Route,
    RouteFailure, RouteLeg, RouteLegKind, RoutingError, SearchStatus, ShorelineSeeds, Source,
    WinnerSlot,
};
pub use trajectory::{PoweredMotor, Trajectory};
pub use weapons::{
    MapCatalog, MapInfo, SightMode, WeaponCategory, WeaponProfile, WeaponsConfig,
};

/// Gravity the game engine applies (m/s²), fitted to PR's own mortar table.
pub const PR_GAME_GRAVITY: f64 = 14.73;

/// Gravity the project's original web calculator uses (m/s²).
pub const PROJECT_GRAVITY: f64 = 14.86;

/// NATO mils per full circle.
pub const MILS_PER_CIRCLE: f64 = 6400.0;

/// Degrees per full circle.
pub const DEGREES_PER_CIRCLE: f64 = 360.0;

/// Horizontal map position in metres: origin top-left (north-west), +X east, +Y south.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Vec2 {
    pub x: f64,
    pub y: f64,
}

impl Vec2 {
    pub const fn new(x: f64, y: f64) -> Self {
        Self { x, y }
    }
}

/// [`Vec2`] plus elevation (+Z up).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Vec3 {
    pub x: f64,
    pub y: f64,
    pub z: f64,
}

impl Vec3 {
    pub const fn new(x: f64, y: f64, z: f64) -> Self {
        Self { x, y, z }
    }
}
