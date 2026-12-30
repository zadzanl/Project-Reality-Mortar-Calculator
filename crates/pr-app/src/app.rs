//! Application state and window layout (desktop wide + mobile `< 720 pt`).

use std::error::Error;
use std::sync::Arc;
use std::time::Duration;

use eframe::egui::{
    self, vec2, Context, Event, Frame, Key, Margin, Stroke,
    TextureFilter, TextureHandle, TextureOptions, ThemePreference, Ui, Vec2, ViewportCommand,
};
#[cfg(not(target_arch = "wasm32"))]
use eframe::egui::WindowLevel;
#[cfg(not(target_arch = "wasm32"))]
use pr_assets::DirMapProvider;
use pr_assets::{load_default_dod_catalog, MapProvider};
use pr_core::{
    calculate_azimuth, check_traverse, compute_fire_from_ring, default_locked_elev_deg,
    grid_to_xy, parking_delta_for_shooter, range_envelope, terrain_range_envelope,
    zero_locked_elev_deg, triangulate_polygon, DodCatalog, DodLayer, DodTeam, FireFromOptions,
    FireFromRing, GridRef, Heightmap, LayerEmplacement, MapCatalog, MapInfo, NearObstacle,
    ParkingDelta, TraverseCheck, WeaponAvailability, WeaponCategory, WeaponProfile, WeaponsConfig,
};

use crate::arsenal::{offered_for_layer, on_map};

use crate::canvas::{CanvasState, ClickMode};
use crate::cli::Args;
use crate::fire::{arc_for, muzzle_height_m, Setup, Shot};
use crate::keypad::{GridPicker, PickerTarget};
use crate::library::{available_maps, LoadedMap, Loader};
use crate::mission::{Mission, SalvoTracker};
use crate::panel::Inputs;
use crate::prspy::{match_map_and_layer, select_top_english_server, LiveServer, PrspyClient};
use crate::settings::{Settings, STORAGE_KEY};
use crate::theme;
use crate::view::MapView;

pub type StartError = Box<dyn Error + Send + Sync>;

/// Below this width (points) the app switches to the mobile bottom-sheet layout.
pub const MOBILE_WIDTH: f32 = 720.0;
const PROFILE_HEIGHT: f32 = 140.0;
const EMPTY_PROFILE_HEIGHT: f32 = 36.0;
const FULL_SIZE: Vec2 = Vec2::new(1280.0, 820.0);
const COMPACT_SIZE: Vec2 = Vec2::new(400.0, 210.0);

/// Display safe-area insets (points) for notches, Dynamic Island, and home bars.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct SafeInsets {
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
    pub left: f32,
}

fn clamp_margin(value: f32) -> i8 {
    value.round().clamp(0.0, 127.0) as i8
}

fn ammo_tags(primary_id: &str, alt_id: &str) -> (&'static str, &'static str) {
    if primary_id == "static_seasparrow" || alt_id == "static_phalanx_ciws" {
        ("SAM", "CIWS")
    } else if primary_id.ends_with("_frag") || alt_id.ends_with("_heat") {
        ("FRAG", "HEAT")
    } else {
        ("HE", "AP")
    }
}

const ENVELOPE_RAYS: usize = 144;

#[derive(Clone, PartialEq, Eq)]
struct EnvelopeKey {
    map_name: String,
    weapon_id: String,
    launcher_bits: (u64, u64),
    launcher_offset_bits: u64,
    gravity_bits: u64,
    pitch_offset_bits: u64,
}

pub(crate) struct CachedEnvelope {
    key: EnvelopeKey,
    pub near_flat: f64,
    pub far_flat: f64,
    pub terrain_ring: Vec<pr_core::Vec2>,
    /// True when hills/valleys shift reach noticeably vs. the flat circle (> 25 m spread).
    pub terrain_varies: bool,
}

#[derive(Clone, PartialEq, Eq)]
struct ParkRingKey {
    map_name: String,
    layer_id: Option<String>,
    weapon_id: String,
    target_bits: (u64, u64, u64),
    launcher_offset_bits: u64,
    locked_elev_bits: u64,
    include_terrain_slope: bool,
    gravity_bits: u64,
}

pub(crate) struct CachedParkRing {
    key: ParkRingKey,
    pub ring: FireFromRing,
    pub locked_label: String,
}

pub(crate) struct CachedDodZone {
    pub team: DodTeam,
    pub map_pts: Vec<pr_core::Vec2>,
    pub triangles: Vec<[usize; 3]>,
}

pub(crate) struct CachedDodLayer {
    map_name: String,
    layer_id: String,
    pub zones: Vec<CachedDodZone>,
}

pub(crate) struct ActiveMap {
    pub name: String,
    pub info: MapInfo,
    pub ground: Heightmap,
    pub elev_bounds: (f64, f64),
    pub minimap: TextureHandle,
    pub contours: TextureHandle,
    pub dsm: Option<pr_core::DsmGrid>,
    pub buildings: Option<TextureHandle>,
    pub roads: Option<pr_core::RoadGrid>,
    pub roads_note: Option<String>,
}

/// Active tab of the mobile (`< 720 pt`) bottom sheet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MobileTab {
    Controls,
    Keypad,
    Offset,
    Display,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct SnappedEmplacement {
    pub layer_id: String,
    pub index: usize,
    pub emplacement: LayerEmplacement,
}

pub struct CalcApp {
    pub mission: Mission,
    pub salvos: SalvoTracker,
    pub keypad: GridPicker,
    pub(crate) weapons: WeaponsConfig,
    pub(crate) movers: pr_core::MoversConfig,
    pub(crate) catalog: MapCatalog,
    pub(crate) dod: DodCatalog,
    pub(crate) settings: Settings,
    pub(crate) flow: crate::flow::FlowState,
    pub(crate) provider: Option<Arc<dyn MapProvider>>,
    pub(crate) maps: Vec<String>,
    pub(crate) loader: Loader,
    pub(crate) map: Option<ActiveMap>,
    pub(crate) envelope_cache: Option<CachedEnvelope>,
    pub(crate) park_ring_cache: Option<CachedParkRing>,
    pub(crate) dod_cache: Option<CachedDodLayer>,
    pub(crate) snapped: Option<SnappedEmplacement>,
    pub(crate) prspy: PrspyClient,
    pending_layer: Option<String>,
    auto_sync_triggered: bool,
    user_selected_map: bool,
    had_cli_map: bool,
    had_cli_weapon: bool,
    pub(crate) canvas: CanvasState,
    pub(crate) dial_anim: crate::dial::DialAnim,
    pub(crate) inputs: Inputs,
    pub(crate) message: Option<String>,
    /// Command-line positions, waiting for their map's size.
    scripted: Option<Args>,
    /// Window size to go back to when leaving the compact view.
    full_size: Vec2,
    /// Display safe-area insets (notches / home indicator).
    safe_insets: SafeInsets,
    /// Active tab of the mobile (`< 720 pt`) bottom sheet (`None` when collapsed).
    pub(crate) mobile_tab: Option<MobileTab>,
    /// Ensures mobile layout starts in safe `Pan` mode once without overriding user picks.
    mobile_mode_initialized: bool,
    /// Ensures bundled BF5 fonts & visuals are installed (including headless tests).
    theme_installed: bool,
    /// True if any popup (e.g. dropdown menu) was open at the start of the current frame,
    /// so tapping outside on the map closes the popup without placing a pin underneath.
    pub(crate) popup_was_open: bool,
    /// Screen rect of the currently rendered dropdown popup (if any), for verification tests.
    pub(crate) open_popup_rect: Option<egui::Rect>,
    /// Last viewport size observed, to refresh web safe-area insets on rotation.
    #[cfg(target_arch = "wasm32")]
    last_viewport_size: Option<Vec2>,
    #[cfg(all(feature = "shots", not(target_arch = "wasm32")))]
    screenshot: Option<crate::screenshot::Screenshot>,
}

impl CalcApp {
    /// Desktop start: remembered settings and auto-discovered `.prmap` folder.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn new(cc: &eframe::CreationContext<'_>, args: Args) -> Result<Self, StartError> {
        let provider: Option<Arc<dyn MapProvider>> =
            DirMapProvider::discover(args.maps_dir.as_deref())
                .map(|dir| Arc::new(dir) as Arc<dyn MapProvider>);
        Self::with_provider(cc, args, provider)
    }

    /// Platform-agnostic start accepting any [`MapProvider`] (Desktop, Android, WASM).
    pub fn with_provider(
        cc: &eframe::CreationContext<'_>,
        args: Args,
        provider: Option<Arc<dyn MapProvider>>,
    ) -> Result<Self, StartError> {
        let settings = cc
            .storage
            .and_then(|storage| eframe::get_value(storage, STORAGE_KEY))
            .unwrap_or_default();
        let start_small = args.compact;
        let mut app = Self::with_settings(args, settings)?;
        theme::install(&cc.egui_ctx);
        app.theme_installed = true;
        #[cfg(not(target_arch = "wasm32"))]
        if start_small || app.settings.compact {
            // Avoid capturing the initial persisted tiny size as `full_size`.
            app.settings.compact = false;
            app.set_compact(&cc.egui_ctx, true);
        } else {
            app.send_window_level(&cc.egui_ctx);
        }
        #[cfg(target_arch = "wasm32")]
        {
            let _ = start_small;
            app.settings.compact = false;
        }
        app.open_library(&cc.egui_ctx, provider);
        Ok(app)
    }

    /// Default settings and no map library, for tests.
    pub fn headless(args: Args) -> Result<Self, StartError> {
        Self::with_settings(args, Settings::default())
    }

    fn with_settings(args: Args, mut settings: Settings) -> Result<Self, StartError> {
        let weapons = WeaponsConfig::load_default()?;
        let movers = pr_core::MoversConfig::load_default().map_err(|e| e.to_string())?;
        let catalog = MapCatalog::load_default()?;
        let dod = load_default_dod_catalog()?;
        let had_cli_weapon = args.weapon.is_some();
        if let Some(id) = &args.weapon {
            weapons
                .by_id(id)
                .ok_or_else(|| format!("unknown weapon {id}"))?;
            settings.weapon.clone_from(id);
        }
        let had_cli_map = args.map.is_some();
        if let Some(name) = &args.map {
            catalog
                .get(name)
                .ok_or_else(|| format!("unknown map {name}"))?;
            settings.map = Some(name.clone());
        }
        if let Some(layer) = &args.layer {
            settings.layer = Some(layer.clone());
        }
        if weapons.by_id(&settings.weapon).is_none() {
            settings.weapon = Settings::default().weapon;
        }
        if !settings.contour_opacity.is_finite() {
            settings.contour_opacity = Settings::default().contour_opacity;
        } else {
            settings.contour_opacity = settings.contour_opacity.clamp(0.15, 1.0);
        }
        if !settings.flow_horizon_min.is_finite() {
            settings.flow_horizon_min = 5.0;
        } else {
            settings.flow_horizon_min = settings
                .flow_horizon_min
                .clamp(0.0, crate::flow::MAX_HORIZON_MIN);
        }
        if !settings.flow_exponent.is_finite() {
            settings.flow_exponent = 4.0;
        } else {
            settings.flow_exponent = settings.flow_exponent.clamp(0.5, 16.0);
        }
        settings.compact |= args.compact;
        settings.park_ring |= args.park_ring;
        settings.buildings |= args.buildings;
        if args.flow_horizon_s.is_some()
            || args.flow_seconds.is_some()
            || args.flow_minutes.is_some()
            || args.flow_team.is_some()
            || args.flow_air
        {
            settings.flow_enabled = true;
        }
        settings.flow_air |= args.flow_air;
        if let Some(horizon_s) = args
            .flow_horizon_s
            .or(args.flow_seconds)
            .or_else(|| args.flow_minutes.map(|m| m * 60.0))
            .filter(|v| v.is_finite())
        {
            settings.flow_horizon_min =
                (horizon_s / 60.0).clamp(0.0, crate::flow::MAX_HORIZON_MIN);
        }
        if let Some(team) = args.flow_team {
            settings.flow_teams = team;
        }
        let mut flow = crate::flow::FlowState::default();
        flow.cursor_s = f64::from(settings.flow_horizon_min) * 60.0;
        flow.set_domains(crate::flow::FlowDomains {
            land: settings.flow_land,
            sea: settings.flow_sea,
            air: settings.flow_air,
        });
        Ok(Self {
            mission: Mission::default(),
            salvos: SalvoTracker::default(),
            keypad: GridPicker::default(),
            weapons,
            movers,
            catalog,
            dod,
            settings,
            flow,
            provider: None,
            maps: Vec::new(),
            loader: Loader::default(),
            map: None,
            envelope_cache: None,
            park_ring_cache: None,
            dod_cache: None,
            snapped: None,
            prspy: PrspyClient::default(),
            pending_layer: None,
            auto_sync_triggered: false,
            user_selected_map: false,
            had_cli_map,
            had_cli_weapon,
            canvas: CanvasState::default(),
            dial_anim: crate::dial::DialAnim::default(),
            inputs: Inputs::default(),
            message: None,
            #[cfg(all(feature = "shots", not(target_arch = "wasm32")))]
            screenshot: args.screenshot.clone().map(crate::screenshot::Screenshot::new),
            scripted: Some(args),
            full_size: FULL_SIZE,
            safe_insets: SafeInsets::default(),
            mobile_tab: None,
            mobile_mode_initialized: false,
            theme_installed: false,
            popup_was_open: false,
            open_popup_rect: None,
            #[cfg(target_arch = "wasm32")]
            last_viewport_size: None,
        })
    }

    pub fn set_safe_insets(&mut self, insets: SafeInsets) {
        self.safe_insets = insets;
    }

    pub fn safe_insets(&self) -> SafeInsets {
        self.safe_insets
    }

    /// Screen rect of the currently open dropdown popup, if any.
    pub fn open_popup_rect(&self) -> Option<egui::Rect> {
        self.open_popup_rect
    }

    pub fn set_message(&mut self, message: String) {
        self.message = Some(message);
    }

    /// Replace the map provider and refresh the list of available maps.
    pub fn set_provider(&mut self, provider: Arc<dyn MapProvider>) {
        self.maps = available_maps(provider.as_ref(), &self.catalog);
        self.provider = Some(provider);
    }

    pub fn click_mode(&self) -> ClickMode {
        self.canvas.mode
    }

    pub fn set_click_mode(&mut self, mode: ClickMode) {
        self.canvas.mode = mode;
        self.mobile_mode_initialized = true;
    }

    /// Active mobile bottom-sheet tab, honoring direct `self.keypad.open_for(...)` calls.
    pub(crate) fn active_mobile_tab(&self) -> Option<MobileTab> {
        if self.keypad.open {
            Some(MobileTab::Keypad)
        } else {
            self.mobile_tab
        }
    }

    /// Single state transition contract for mobile bottom-sheet tabs and keypad.
    pub(crate) fn set_mobile_tab(&mut self, tab: Option<MobileTab>) {
        if tab == Some(MobileTab::Keypad) {
            if !self.keypad.open {
                let target = if self.mission.launcher.is_none() {
                    PickerTarget::Launcher
                } else {
                    PickerTarget::Target
                };
                self.open_grid_picker(target);
            } else {
                self.mobile_tab = Some(MobileTab::Keypad);
            }
        } else {
            self.keypad.close();
            self.mobile_tab = tab;
        }
    }

    /// Close the grid picker without collapsing unrelated tabs (e.g. `CONTROLS` on map switch).
    pub(crate) fn close_grid_picker(&mut self) {
        self.keypad.close();
        if self.mobile_tab == Some(MobileTab::Keypad) {
            self.mobile_tab = None;
        }
    }

    pub fn sheet_open(&self) -> bool {
        matches!(
            self.mobile_tab,
            Some(MobileTab::Controls | MobileTab::Offset | MobileTab::Display)
        )
    }

    pub fn set_sheet_open(&mut self, open: bool) {
        self.set_mobile_tab(if open {
            Some(MobileTab::Controls)
        } else {
            None
        });
    }

    pub fn crosshair(&self) -> bool {
        self.canvas.crosshair
    }

    pub fn set_crosshair(&mut self, enabled: bool) {
        self.canvas.crosshair = enabled;
    }

    /// Place the launcher at the exact world coordinate under the center crosshair.
    pub fn drop_launcher_at_center(&mut self) -> bool {
        let (Some(map), Some(view)) = (&self.map, self.canvas.view) else {
            return false;
        };
        let size = map.info.size;
        self.mission.launcher = Some(pr_core::Vec2::new(
            view.centre.x.clamp(0.0, size),
            view.centre.y.clamp(0.0, size),
        ));
        self.snapped = None;
        true
    }

    /// Place the active target at the exact world coordinate under the center crosshair.
    pub fn drop_target_at_center(&mut self) -> bool {
        let (Some(map), Some(view)) = (&self.map, self.canvas.view) else {
            return false;
        };
        let size = map.info.size;
        self.mission.aim_at(pr_core::Vec2::new(
            view.centre.x.clamp(0.0, size),
            view.centre.y.clamp(0.0, size),
        ));
        true
    }

    /// Log a fired round/salvo for the active target using its Time of Flight.
    pub fn fire_active_salvo(&mut self, now_s: f64, shots: &[Shot]) -> bool {
        let Some(target) = self.mission.active_target() else {
            return false;
        };
        let Some(Ok(solution)) = shots.get(self.mission.active).map(|s| &s.solution) else {
            return false;
        };
        let label = target.code(self.mission.active + 1);
        self.salvos.fire(now_s, solution.time_of_flight, label);
        true
    }

    fn open_library(&mut self, context: &Context, provider: Option<Arc<dyn MapProvider>>) {
        self.maps = provider
            .as_deref()
            .map(|source| available_maps(source, &self.catalog))
            .unwrap_or_default();
        self.provider = provider;
        let wanted = self.settings.map.clone();
        let first = wanted
            .clone()
            .filter(|name| self.maps.contains(name))
            .or_else(|| self.maps.first().cloned());
        if let (Some(wanted), Some(first)) = (&wanted, &first) {
            if wanted != first {
                self.message = Some(format!("No map pack for {wanted}; showing {first}."));
            }
        }
        if let Some(name) = first {
            self.pick_map_inner(context, &name, false);
        }
    }

    pub(crate) fn pick_map(&mut self, context: &Context, name: &str) {
        self.user_selected_map = true;
        self.prspy.apply_top_on_finish = false;
        self.pick_map_inner(context, name, false);
    }

    fn pick_map_inner(&mut self, context: &Context, name: &str, keep_pending_layer: bool) {
        let (Some(provider), Some(info)) = (&self.provider, self.catalog.get(name)) else {
            return;
        };
        if !keep_pending_layer {
            self.pending_layer = None;
        }
        self.loader
            .start(context, provider, name.to_owned(), info.clone());
    }

    /// Re-query the active [`MapProvider`] for available maps (e.g. after a
    /// Lite Android user copies `.prmap` files into app storage).
    pub fn refresh_maps(&mut self, context: &Context) {
        let Some(provider) = self.provider.as_deref() else {
            return;
        };
        self.maps = available_maps(provider, &self.catalog);
        if self.map.is_none() && !self.loader.is_loading() {
            let wanted = self.settings.map.clone();
            let first = wanted
                .filter(|name| self.maps.contains(name))
                .or_else(|| self.maps.first().cloned());
            if let Some(name) = first {
                self.pick_map_inner(context, &name, false);
            }
        }
    }

    /// Whether an asynchronous map load is currently in flight.
    pub fn is_loading_map(&self) -> bool {
        self.loader.is_loading()
    }

    /// Re-decode and re-upload textures for the current map without clearing
    /// pins or pan/zoom state (guards against Android GL texture loss on resume).
    pub fn reload_active_map(&mut self, context: &Context) {
        if self.loader.is_loading() {
            return;
        }
        self.envelope_cache = None;
        self.park_ring_cache = None;
        if let Some(name) = self.map.as_ref().map(|m| m.name.clone()) {
            self.pick_map_inner(context, &name, true);
        }
    }

    /// Active Dome of Death layer for the loaded map, defaulting to the
    /// largest AAS (`gpm_cq`) layer when available.
    pub fn active_dod_layer(&self) -> Option<&DodLayer> {
        let map = self.map.as_ref()?;
        self.dod.layer(&map.name, self.settings.layer.as_deref())
    }

    pub fn select_layer(&mut self, layer_id: &str) {
        self.user_selected_map = true;
        self.prspy.apply_top_on_finish = false;
        self.select_layer_inner(layer_id);
    }

    fn select_layer_inner(&mut self, layer_id: &str) {
        self.settings.layer = Some(layer_id.to_owned());
        self.snapped = None;
        self.flow.invalidate();
        self.sync_weapon_to_layer();
    }

    /// When layer-filtered mode is active (`!all_factions`) and the current weapon
    /// is not available on the active layer, switch to the first available weapon
    /// in the same category (if any exist on that layer).
    pub(crate) fn sync_weapon_to_layer(&mut self) {
        if self.settings.all_factions || self.active_weapon_availability().is_available() {
            return;
        }
        let category = self.weapon().category;
        let info = self.map.as_ref().map(|m| &m.info);
        let layer = self
            .map
            .as_ref()
            .and_then(|m| self.dod.layer(&m.name, self.settings.layer.as_deref()));
        let first = offered_for_layer(&self.weapons.weapons, info, layer, category, false)
            .first()
            .map(|w| w.id.clone());
        if let Some(id) = first {
            self.select_weapon(&id);
        }
    }

    pub fn dod_enabled(&self) -> bool {
        self.settings.dod
    }

    pub fn set_dod_enabled(&mut self, enabled: bool) {
        self.settings.dod = enabled;
    }

    pub fn emplacements_enabled(&self) -> bool {
        self.settings.emplacements
    }

    pub fn set_emplacements_enabled(&mut self, enabled: bool) {
        self.settings.emplacements = enabled;
    }

    pub fn buildings_enabled(&self) -> bool {
        self.settings.buildings
    }

    pub fn set_buildings_enabled(&mut self, enabled: bool) {
        self.settings.buildings = enabled;
    }

    pub fn building_occlusion_enabled(&self) -> bool {
        self.settings.building_occlusion
    }

    pub fn set_building_occlusion_enabled(&mut self, enabled: bool) {
        self.settings.building_occlusion = enabled;
    }

    pub fn has_dsm(&self) -> bool {
        self.map.as_ref().is_some_and(|m| m.dsm.is_some())
    }

    pub fn has_roads(&self) -> bool {
        self.map.as_ref().is_some_and(|m| m.roads.is_some())
    }

    pub fn roads_note(&self) -> Option<&str> {
        self.map.as_ref().and_then(|m| m.roads_note.as_deref())
    }

    /// Snap `YOU` onto the `index`-th static emplacement in the active layer,
    /// adopting its exact `(x, z)`, altitude offset above bare heightmap, and weapon.
    pub fn snap_to_emplacement(&mut self, index: usize) -> bool {
        let Some(map) = &self.map else {
            return false;
        };
        let Some(layer) = self.dod.layer(&map.name, self.settings.layer.as_deref()) else {
            return false;
        };
        let Some(emp) = layer.emplacements.get(index).cloned() else {
            return false;
        };
        let layer_id = layer.id.clone();
        let pos = emp.map_xy(map.info.size);
        let ground_z = map.ground.elevation_at(pos.x, pos.y);
        let diff = f64::from(emp.bf2_y) - ground_z;
        let offset = if diff.abs() < 0.35 {
            0.0
        } else {
            (diff.clamp(-5.0, 60.0) * 10.0).round() / 10.0
        };
        self.mission.launcher = Some(pos);
        self.mission.launcher_offset_m = offset;
        let keep_alt = emp
            .alt_weapon_id
            .as_deref()
            .is_some_and(|alt| self.settings.weapon == alt);
        if !keep_alt {
            self.select_weapon(&emp.weapon_id);
        }
        self.snapped = Some(SnappedEmplacement {
            layer_id,
            index,
            emplacement: emp,
        });
        true
    }

    pub fn unsnap_emplacement(&mut self) {
        self.snapped = None;
    }

    /// Currently snapped emplacement if `YOU` is still sitting on that pin, layer, and weapon pair.
    pub fn snapped_emplacement(&self) -> Option<&LayerEmplacement> {
        let snapped = self.snapped.as_ref()?;
        let map = self.map.as_ref()?;
        let layer = self.active_dod_layer()?;
        if layer.id != snapped.layer_id {
            return None;
        }
        let matches_weapon = self.settings.weapon == snapped.emplacement.weapon_id
            || snapped
                .emplacement
                .alt_weapon_id
                .as_deref()
                .is_some_and(|alt| self.settings.weapon == alt);
        if !matches_weapon {
            return None;
        }
        let launcher = self.mission.launcher?;
        let pin = snapped.emplacement.map_xy(map.info.size);
        if (launcher.x - pin.x).hypot(launcher.y - pin.y) > 1.5 {
            return None;
        }
        Some(&snapped.emplacement)
    }

    pub(crate) fn snapped_index(&self) -> Option<usize> {
        self.snapped_emplacement()
            .and_then(|_| self.snapped.as_ref().map(|s| s.index))
    }

    /// Return the sibling ammo pair `(primary_id, alt_id, primary_tag, alt_tag)`
    /// for dual-ammo static guns (`HE`/`AP`, `FRAG`/`HEAT`).
    pub(crate) fn ammo_pair(&self) -> Option<(String, String, &'static str, &'static str)> {
        if let Some(emp) = self.snapped_emplacement() {
            if let Some(alt) = &emp.alt_weapon_id {
                let (p_tag, a_tag) = ammo_tags(&emp.weapon_id, alt);
                return Some((emp.weapon_id.clone(), alt.clone(), p_tag, a_tag));
            }
        }
        let cur = &self.settings.weapon;
        if matches!(cur.as_str(), "static_seasparrow" | "static_phalanx_ciws")
            && self.weapons.by_id("static_seasparrow").is_some()
            && self.weapons.by_id("static_phalanx_ciws").is_some()
        {
            return Some((
                "static_seasparrow".to_owned(),
                "static_phalanx_ciws".to_owned(),
                "SAM",
                "CIWS",
            ));
        }
        for (a_suf, b_suf, a_tag, b_tag) in
            [("_he", "_ap", "HE", "AP"), ("_frag", "_heat", "FRAG", "HEAT")]
        {
            if let Some(stem) = cur.strip_suffix(a_suf) {
                let sibling = format!("{stem}{b_suf}");
                if self.weapons.by_id(&sibling).is_some() {
                    return Some((cur.clone(), sibling, a_tag, b_tag));
                }
            } else if let Some(stem) = cur.strip_suffix(b_suf) {
                let sibling = format!("{stem}{a_suf}");
                if self.weapons.by_id(&sibling).is_some() {
                    return Some((sibling, cur.clone(), a_tag, b_tag));
                }
            }
        }
        None
    }

    /// Toggle between primary and secondary ammo (e.g. `HE` <-> `AP`, `FRAG` <-> `HEAT`).
    pub fn toggle_emplacement_ammo(&mut self) -> bool {
        let Some((primary, alt, _, _)) = self.ammo_pair() else {
            return false;
        };
        let next = if self.settings.weapon == primary {
            alt
        } else {
            primary
        };
        self.select_weapon(&next);
        true
    }

    /// Horizontal traverse check against the snapped emplacement's facing & swivel arc.
    pub fn active_traverse(&self) -> Option<TraverseCheck> {
        let emp = self.snapped_emplacement()?;
        let weapon = self.weapon();
        if !weapon.has_limited_traverse() {
            return None;
        }
        let launcher = self.mission.launcher?;
        let target = self.mission.active_target()?;
        let az = calculate_azimuth(launcher.x, launcher.y, target.at.x, target.at.y);
        Some(check_traverse(
            f64::from(emp.yaw_deg),
            az,
            weapon.yaw_min_deg?,
            weapon.yaw_max_deg?,
        ))
    }

    pub fn park_ring_enabled(&self) -> bool {
        self.settings.park_ring
    }

    pub fn set_park_ring(&mut self, enabled: bool) {
        self.settings.park_ring = enabled;
    }

    /// Whether Fire-From Ring adds local chassis terrain pitch along `P -> T1`.
    pub(crate) fn park_ring_include_slope(&self) -> bool {
        self.settings
            .park_ring_slope
            .unwrap_or_else(|| self.weapon().follows_chassis())
    }

    /// Active locked barrel elevation (degrees) and short HUD label for Fire-From Ring.
    pub(crate) fn park_ring_locked_angle(&self) -> (f64, String) {
        let weapon = self.weapon();
        let base_g = self.setup().base_gravity();
        if self.settings.park_ring_use_zero {
            let steps = weapon.zero_steps();
            let zero_m = self
                .inputs
                .manual_zero_m
                .filter(|z| steps.contains(z))
                .or(weapon.zero_default_m)
                .or_else(|| steps.first().copied());
            if let Some(z) = zero_m {
                if let Some(deg) = zero_locked_elev_deg(weapon, base_g, z) {
                    return (deg, format!("ZERO {z}M ({deg:.1}°)"));
                }
            }
        }
        let deg = default_locked_elev_deg(weapon, base_g);
        let label = if weapon.category == WeaponCategory::Mortar {
            format!("MAX {deg:.0}°")
        } else {
            format!("MAX {deg:.1}°")
        };
        (deg, label)
    }

    /// Refresh the cached reverse-solved Fire-From Ring around `T1` only when
    /// target, weapon, locked elevation, slope setting, or DOD layer changed.
    fn refresh_park_ring_cache(&mut self) {
        if !self.settings.park_ring {
            self.park_ring_cache = None;
            return;
        }
        let (Some(map), Some(target)) = (&self.map, self.mission.active_target()) else {
            self.park_ring_cache = None;
            return;
        };
        let weapon = self.weapon();
        if weapon.is_guided() {
            self.park_ring_cache = None;
            return;
        }
        let base_gravity = self.setup().base_gravity();
        let (locked_elev_deg, locked_label) = self.park_ring_locked_angle();
        let include_terrain_slope = self.park_ring_include_slope();
        let layer_id = self.active_dod_layer().map(|l| l.id.clone());
        let key = ParkRingKey {
            map_name: map.name.clone(),
            layer_id,
            weapon_id: weapon.id.clone(),
            target_bits: (
                target.at.x.to_bits(),
                target.at.y.to_bits(),
                target.offset_m.to_bits(),
            ),
            launcher_offset_bits: self.mission.launcher_offset_m.to_bits(),
            locked_elev_bits: locked_elev_deg.to_bits(),
            include_terrain_slope,
            gravity_bits: base_gravity.to_bits(),
        };
        if self.park_ring_cache.as_ref().is_some_and(|c| c.key == key) {
            return;
        }
        let opts = FireFromOptions {
            base_gravity,
            muzzle_above_ground_m: muzzle_height_m(weapon) + self.mission.launcher_offset_m,
            target_offset_m: target.offset_m,
            locked_elev_deg,
            include_terrain_slope,
            dod_layer: self.active_dod_layer(),
            rays: ENVELOPE_RAYS,
        };
        self.park_ring_cache =
            compute_fire_from_ring(&map.ground, target.at, weapon, opts).map(|ring| {
                CachedParkRing {
                    key,
                    ring,
                    locked_label,
                }
            });
    }

    /// Live driver forward/reverse cue along `T1 -> YOU` when Fire-From Ring is active.
    pub(crate) fn parking_delta(&self) -> Option<ParkingDelta> {
        if !self.settings.park_ring {
            return None;
        }
        let (Some(map), Some(launcher), Some(target)) =
            (&self.map, self.mission.launcher, self.mission.active_target())
        else {
            return None;
        };
        let weapon = self.weapon();
        if weapon.is_guided() {
            return None;
        }
        let base_gravity = self.setup().base_gravity();
        let (locked_elev_deg, _) = self.park_ring_locked_angle();
        let opts = FireFromOptions {
            base_gravity,
            muzzle_above_ground_m: muzzle_height_m(weapon) + self.mission.launcher_offset_m,
            target_offset_m: target.offset_m,
            locked_elev_deg,
            include_terrain_slope: self.park_ring_include_slope(),
            dod_layer: self.active_dod_layer(),
            rays: ENVELOPE_RAYS,
        };
        parking_delta_for_shooter(&map.ground, launcher, target.at, weapon, opts)
    }

    /// Which team's DOD currently contains the shooter `YOU`, if any.
    pub fn launcher_dod(&self) -> Option<DodTeam> {
        let (map, spot, layer) = (
            self.map.as_ref()?,
            self.mission.launcher?,
            self.active_dod_layer()?,
        );
        layer.contains(spot, map.info.size)
    }

    /// Which team's DOD currently contains the active target, if any.
    pub fn active_target_dod(&self) -> Option<DodTeam> {
        let (map, target, layer) = (
            self.map.as_ref()?,
            self.mission.active_target()?,
            self.active_dod_layer()?,
        );
        layer.contains(target.at, map.info.size)
    }

    /// Human-readable faction code for a DOD team on the active layer (e.g. `BLUE DOD (USA)`).
    pub(crate) fn dod_team_label(&self, team: DodTeam) -> String {
        let color = team.short_label();
        let faction = self
            .active_dod_layer()
            .and_then(|layer| layer.team_faction(team))
            .map(str::to_ascii_uppercase);
        match faction {
            Some(code) => format!("{color} DOD ({code})"),
            None => format!("{color} DOD"),
        }
    }

    /// Check whether the currently selected weapon is actually available on the
    /// active map + layer (non-blocking warning telemetry).
    pub fn active_weapon_availability(&self) -> WeaponAvailability {
        let weapon = self.weapon();
        if let Some(layer) = self.active_dod_layer() {
            return layer.check_weapon(weapon);
        }
        if let Some(map) = &self.map {
            if !on_map(weapon, &map.info) {
                return WeaponAvailability::Unavailable {
                    short_badge: "OFF MAP",
                    reason: "NOT FIELDED ON THIS MAP".to_owned(),
                };
            }
        }
        WeaponAvailability::Available
    }

    /// Apply a live PRSPY server's map and layer to the calculator.
    pub(crate) fn apply_live_server(&mut self, context: &Context, server: &LiveServer) {
        let Some(matched) =
            match_map_and_layer(server, &self.maps, &self.catalog, &self.dod)
        else {
            self.message = Some(format!(
                "PRSPY: '{}' is not in your installed map packs.",
                server.map_name
            ));
            return;
        };
        self.prspy.synced_label = Some(format!(
            "{} ({}/{})",
            server.clean_name(),
            server.players,
            server.max_players
        ));
        let already_loaded = self.map.as_ref().is_some_and(|m| m.name == matched.map_id);
        if already_loaded {
            if let Some(layer_id) = matched.layer_id {
                self.select_layer_inner(&layer_id);
            }
        } else {
            self.pending_layer = matched.layer_id;
            self.pick_map_inner(context, &matched.map_id, true);
        }
    }

    fn has_scripted_pins(&self) -> bool {
        self.scripted
            .as_ref()
            .is_some_and(|s| s.launcher.is_some() || !s.targets.is_empty() || s.snap_emplacement.is_some())
    }

    fn poll_prspy(&mut self, context: &Context, now_s: f64) {
        if self.settings.auto_sync_prspy
            && !self.auto_sync_triggered
            && !self.user_selected_map
            && !self.had_cli_map
            && !self.has_scripted_pins()
            && !self.maps.is_empty()
            && self.mission.launcher.is_none()
            && self.mission.targets.is_empty()
        {
            self.auto_sync_triggered = true;
            self.prspy.fetch(context, now_s, true);
        }
        if self.prspy.poll() && self.prspy.apply_top_on_finish {
            self.prspy.apply_top_on_finish = false;
            let pins_empty = self.mission.launcher.is_none()
                && self.mission.targets.is_empty()
                && !self.has_scripted_pins();
            if (pins_empty && !self.user_selected_map) || self.prspy.open {
                let top = select_top_english_server(&self.prspy.servers, self.prspy.include_coop)
                    .cloned();
                if let Some(server) = top {
                    self.apply_live_server(context, &server);
                }
            }
        }
    }

    /// Make `loaded` the current map, dropping the previous one's images.
    pub fn install_map(&mut self, context: &Context, loaded: LoadedMap) {
        let options = TextureOptions {
            mipmap_mode: Some(TextureFilter::Linear),
            ..TextureOptions::LINEAR
        };
        // Skip mipmapping on contours: linear mipmaps average 1-2px lines into
        // surrounding transparent pixels, washing them out at map-fit zoom.
        let contour_options = TextureOptions {
            mipmap_mode: None,
            ..TextureOptions::LINEAR
        };
        let building_options = TextureOptions {
            mipmap_mode: None,
            ..TextureOptions::NEAREST
        };
        let switching = self.map.as_ref().is_none_or(|m| m.name != loaded.name);
        let changed_map = self.map.as_ref().is_some_and(|m| m.name != loaded.name);
        let was_empty = self.map.is_none();
        let pending = self.pending_layer.take();
        self.settings.map = Some(loaded.name.clone());
        // Positions and vehicle tilt tweaks belong to the map they were placed on.
        if changed_map {
            self.mission = Mission::default();
            self.snapped = None;
            self.salvos.clear();
            self.close_grid_picker();
            self.inputs.pitch_offset_deg = 0.0;
            self.settings.layer = pending
                .as_deref()
                .and_then(|id| self.dod.layer(&loaded.name, Some(id)))
                .or_else(|| self.dod.layers_for(&loaded.name).first())
                .map(|l| l.id.clone());
        } else if was_empty {
            self.settings.layer = pending
                .as_deref()
                .or(self.settings.layer.as_deref())
                .and_then(|id| self.dod.layer(&loaded.name, Some(id)))
                .or_else(|| self.dod.layers_for(&loaded.name).first())
                .map(|l| l.id.clone());
        }
        if switching {
            self.canvas.reset();
            self.dod_cache = None;
        }
        self.flow.invalidate();
        let elev_bounds = crate::contours::elevation_bounds(&loaded.ground);
        let buildings = loaded
            .buildings
            .map(|img| context.load_texture("buildings", img, building_options));
        self.map = Some(ActiveMap {
            minimap: context.load_texture("minimap", loaded.minimap, options),
            contours: context.load_texture("contours", loaded.contours, contour_options),
            dsm: loaded.dsm,
            buildings,
            roads: loaded.roads,
            roads_note: loaded.roads_note,
            name: loaded.name,
            info: loaded.info,
            ground: loaded.ground,
            elev_bounds,
        });
        let had_snap = self
            .scripted
            .as_ref()
            .is_some_and(|s| s.snap_emplacement.is_some());
        self.place_scripted();
        if changed_map || (was_empty && !self.had_cli_weapon && !had_snap) {
            self.sync_weapon_to_layer();
        }
    }

    fn place_scripted(&mut self) {
        let (Some(map), Some(args)) = (&self.map, self.scripted.take()) else {
            return;
        };
        let size = map.info.size;
        let place = |grid: GridRef| grid_to_xy(grid, size).ok();
        if let Some(spot) = args.launcher.and_then(place) {
            self.mission.launcher = Some(spot);
        }
        for spot in args.targets.into_iter().filter_map(place) {
            self.mission.add_target(spot);
        }
        self.mission.active = 0;
        if let Some(idx) = args.snap_emplacement {
            self.snap_to_emplacement(idx);
        }
    }

    pub fn canvas_rect(&self) -> Option<egui::Rect> {
        self.canvas.rect
    }

    pub fn view(&self) -> Option<MapView> {
        self.canvas.view
    }

    pub fn weapon_ids(&self) -> Vec<String> {
        self.weapons.weapons.iter().map(|w| w.id.clone()).collect()
    }

    pub fn active_weapon_id(&self) -> &str {
        &self.settings.weapon
    }

    pub fn select_weapon(&mut self, id: &str) {
        if self.weapons.by_id(id).is_some() {
            if self.settings.weapon != id {
                self.inputs.manual_zero_m = None;
                let keep_snap = self.snapped.as_ref().is_some_and(|s| {
                    s.emplacement.weapon_id == id
                        || s.emplacement
                            .alt_weapon_id
                            .as_deref()
                            .is_some_and(|alt| alt == id)
                });
                if !keep_snap {
                    self.snapped = None;
                }
            }
            id.clone_into(&mut self.settings.weapon);
        }
    }

    pub(crate) fn weapon(&self) -> &WeaponProfile {
        // The bundled data always has weapons, and the setting is checked.
        self.weapons
            .by_id(&self.settings.weapon)
            .unwrap_or(&self.weapons.weapons[0])
    }

    pub(crate) fn setup(&self) -> Setup<'_> {
        let weapon = self.weapon();
        Setup {
            weapon,
            arc: arc_for(weapon, self.settings.arc),
            mortar_gravity: self.settings.mortar_gravity,
            pitch_offset_deg: self.inputs.pitch_offset_deg,
            near_obstacle: self.inputs.obstacle_enabled.then_some(NearObstacle {
                distance_m: self.inputs.obstacle_distance_m,
                height_m: self.inputs.obstacle_height_m,
            }),
        }
    }

    /// Refresh the cached terrain-adjusted max-range contour only when the
    /// shooter, map, weapon, gravity, or offsets actually changed.
    fn refresh_envelope_cache(&mut self) {
        if !self.settings.rings {
            self.envelope_cache = None;
            return;
        }
        let (Some(map), Some(launcher)) = (&self.map, self.mission.launcher) else {
            self.envelope_cache = None;
            return;
        };
        let setup = self.setup();
        let base_gravity = setup.base_gravity();
        let key = EnvelopeKey {
            map_name: map.name.clone(),
            weapon_id: setup.weapon.id.clone(),
            launcher_bits: (launcher.x.to_bits(), launcher.y.to_bits()),
            launcher_offset_bits: self.mission.launcher_offset_m.to_bits(),
            gravity_bits: base_gravity.to_bits(),
            pitch_offset_bits: if setup.weapon.follows_chassis() {
                setup.pitch_offset_deg.to_bits()
            } else {
                0
            },
        };
        if self.envelope_cache.as_ref().is_some_and(|c| c.key == key) {
            return;
        }
        let Some((near_flat, far_flat)) = range_envelope(setup.weapon, base_gravity) else {
            self.envelope_cache = None;
            return;
        };
        let muzzle_above_ground = muzzle_height_m(setup.weapon) + self.mission.launcher_offset_m;
        let terrain_ring = terrain_range_envelope(
            setup.weapon,
            &map.ground,
            launcher,
            muzzle_above_ground,
            base_gravity,
            setup.pitch_offset_deg,
            ENVELOPE_RAYS,
        )
        .unwrap_or_default();
        let (min_r, max_r) = terrain_ring.iter().fold((f64::MAX, 0.0_f64), |(lo, hi), p| {
            let d = (p.x - launcher.x).hypot(p.y - launcher.y);
            (lo.min(d), hi.max(d))
        });
        let terrain_varies = !terrain_ring.is_empty()
            && ((max_r - min_r) > 25.0 || (max_r - far_flat).abs() > 25.0);
        self.envelope_cache = Some(CachedEnvelope {
            key,
            near_flat,
            far_flat,
            terrain_ring,
            terrain_varies,
        });
    }

    /// A solution for every target, in list order; none until both ends exist.
    pub(crate) fn shots(&self) -> Vec<Shot> {
        let (Some(map), Some(launcher)) = (&self.map, self.mission.launcher) else {
            return Vec::new();
        };
        let setup = self.setup();
        let dsm = self
            .settings
            .building_occlusion
            .then_some(map.dsm.as_ref())
            .flatten();
        self.mission
            .targets
            .iter()
            .map(|t| {
                setup.solve_with_dsm(&map.ground, dsm, launcher, self.mission.launcher_offset_m, t)
            })
            .collect()
    }

    fn refresh_dod_cache(&mut self) {
        if !self.settings.dod {
            self.dod_cache = None;
            return;
        }
        let Some(map) = &self.map else {
            self.dod_cache = None;
            return;
        };
        let Some(layer) = self.dod.layer(&map.name, self.settings.layer.as_deref()) else {
            self.dod_cache = None;
            return;
        };
        if self
            .dod_cache
            .as_ref()
            .is_some_and(|c| c.map_name == map.name && c.layer_id == layer.id)
        {
            return;
        }
        let size = map.info.size;
        let zones = layer
            .zones
            .iter()
            .filter_map(|zone| {
                let map_pts = zone.map_points(size);
                if map_pts.len() < 3 {
                    return None;
                }
                let triangles = triangulate_polygon(&map_pts);
                Some(CachedDodZone {
                    team: zone.team,
                    map_pts,
                    triangles,
                })
            })
            .collect();
        self.dod_cache = Some(CachedDodLayer {
            map_name: map.name.clone(),
            layer_id: layer.id.clone(),
            zones,
        });
    }

    fn finish_loading(&mut self, context: &Context) {
        match self.loader.poll() {
            Some(Ok(loaded)) => self.install_map(context, loaded),
            Some(Err(error)) => {
                self.pending_layer = None;
                self.message = Some(error);
            }
            None => {}
        }
    }

    fn keyboard(&mut self, ui: &Ui) {
        // Leave keys alone while the user is typing.
        if ui.ctx().egui_wants_keyboard_input() {
            return;
        }
        let events = ui.input(|input| input.events.clone());
        for event in events {
            match event {
                Event::Copy => self.copy_call(ui.ctx()),
                Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    ..
                } if !modifiers.command && !modifiers.alt => self.key(key),
                _ => {}
            }
        }
    }

    fn key(&mut self, key: Key) {
        const DIGITS: [Key; 9] = [
            Key::Num1,
            Key::Num2,
            Key::Num3,
            Key::Num4,
            Key::Num5,
            Key::Num6,
            Key::Num7,
            Key::Num8,
            Key::Num9,
        ];
        match key {
            Key::Delete | Key::Backspace => self.mission.remove(self.mission.active),
            Key::OpenBracket => self.mission.cycle(-1),
            Key::CloseBracket => self.mission.cycle(1),
            Key::F => {
                self.canvas.view = None;
                self.canvas.fit_anim = None;
            }
            Key::G => self.settings.grid = !self.settings.grid,
            Key::L => self.settings.grid_labels = !self.settings.grid_labels,
            Key::D => self.settings.dod = !self.settings.dod,
            Key::E => self.settings.emplacements = !self.settings.emplacements,
            Key::P => self.settings.park_ring = !self.settings.park_ring,
            Key::C => self.settings.contours = !self.settings.contours,
            Key::B => self.settings.buildings = !self.settings.buildings,
            Key::O => self.settings.flow_enabled = !self.settings.flow_enabled,
            Key::R => self.canvas.crosshair = !self.canvas.crosshair,
            _ => {
                if let Some(index) = DIGITS.iter().position(|&digit| digit == key) {
                    if index < self.mission.targets.len() {
                        self.mission.active = index;
                    }
                }
            }
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn send_window_level(&self, context: &Context) {
        let level = if self.settings.always_on_top || self.settings.compact {
            WindowLevel::AlwaysOnTop
        } else {
            WindowLevel::Normal
        };
        context.send_viewport_cmd(ViewportCommand::WindowLevel(level));
    }

    /// Shrink to a small always-on-top readout, or grow back.
    pub(crate) fn set_compact(&mut self, context: &Context, compact: bool) {
        if compact && !self.settings.compact {
            let current = context
                .input(|i| i.viewport().inner_rect.map(|r| r.size()))
                .filter(|size| size.x >= 500.0 && size.y >= 300.0);
            if let Some(size) = current {
                self.full_size = size;
            }
        }
        self.settings.compact = compact;
        let size = if compact { COMPACT_SIZE } else { self.full_size };
        context.send_viewport_cmd(ViewportCommand::InnerSize(size));
        #[cfg(not(target_arch = "wasm32"))]
        self.send_window_level(context);
    }

    /// Draw one frame into the window's root `ui`.
    pub fn draw(&mut self, ui: &mut Ui) {
        let context = ui.ctx().clone();
        self.popup_was_open = egui::Popup::is_any_open(&context);
        self.open_popup_rect = None;
        if !self.theme_installed {
            theme::install(&context);
            self.theme_installed = true;
        }
        #[cfg(target_arch = "wasm32")]
        {
            let size = ui.available_size();
            if self.last_viewport_size != Some(size) {
                self.safe_insets = crate::web::read_safe_insets();
                self.last_viewport_size = Some(size);
            }
        }
        self.finish_loading(&context);
        let now_s = ui.input(|i| i.time);
        self.poll_prspy(&context, now_s);
        self.refresh_dod_cache();
        self.refresh_envelope_cache();
        self.refresh_park_ring_cache();
        if self.settings.flow_enabled {
            let domains = crate::flow::FlowDomains {
                land: self.settings.flow_land,
                sea: self.settings.flow_sea,
                air: self.settings.flow_air,
            };
            self.flow.set_domains(domains);
            let mission_targets: Vec<pr_core::Vec2> =
                self.mission.targets.iter().map(|t| t.at).collect();
            if let Some(map) = &self.map {
                let layer = self.dod.layer(&map.name, self.settings.layer.as_deref());
                self.flow.sync_context(
                    map,
                    layer,
                    &self.movers,
                    &mission_targets,
                    self.settings.flow_teams,
                    self.settings.flow_likelihood,
                    f64::from(self.settings.flow_exponent),
                );
                if self.flow.playing {
                    let dt_s = ui.input(|i| f64::from(i.stable_dt));
                    self.flow.advance(dt_s, crate::flow::MAX_HORIZON_S);
                    self.settings.flow_horizon_min = (self.flow.cursor_s / 60.0)
                        .clamp(0.0, f64::from(crate::flow::MAX_HORIZON_MIN))
                        as f32;
                } else {
                    let horizon_min = if self.settings.flow_horizon_min.is_finite() {
                        self.settings
                            .flow_horizon_min
                            .clamp(0.0, crate::flow::MAX_HORIZON_MIN)
                    } else {
                        5.0
                    };
                    self.flow.cursor_s = f64::from(horizon_min) * 60.0;
                }
                self.flow.pump(crate::flow::frame_pop_budget());
                self.flow.update_texture(
                    &context,
                    self.settings.flow_teams,
                    self.settings.flow_mover,
                    self.flow.cursor_s,
                    self.settings.flow_likelihood,
                );
                if self.flow.is_busy() || self.flow.playing {
                    context.request_repaint();
                }
            }
        }
        self.salvos.prune(now_s);
        if !self.salvos.active().is_empty() {
            context.request_repaint_after(Duration::from_millis(100));
        }
        self.keyboard(ui);
        context.set_theme(if self.settings.dark {
            ThemePreference::Dark
        } else {
            ThemePreference::Light
        });
        let shots = self.shots();
        if self.settings.compact {
            let colours = theme::palette(self.settings.dark);
            egui::CentralPanel::default()
                .frame(
                    Frame::NONE
                        .fill(colours.panel)
                        .stroke(Stroke::new(1.0, colours.hairline))
                        .inner_margin(Margin::same(10)),
                )
                .show(ui, |ui| self.compact_hud(ui, &shots));
        } else {
            self.full_layout(ui, &shots);
        }
    }

    fn full_layout(&mut self, ui: &mut Ui, shots: &[Shot]) {
        if ui.available_width() >= MOBILE_WIDTH {
            self.desktop_layout(ui, shots);
        } else {
            self.mobile_layout(ui, shots);
        }
    }

    fn desktop_layout(&mut self, ui: &mut Ui, shots: &[Shot]) {
        let colours = theme::palette(self.settings.dark);
        let right_frame = Frame::NONE
            .fill(colours.panel)
            .stroke(Stroke::new(1.0, colours.hairline))
            .inner_margin(Margin::symmetric(12, 10));
        egui::Panel::right("controls")
            .frame(right_frame)
            .default_size(336.0)
            .size_range(300.0..=460.0)
            .show(ui, |ui| self.side_panel(ui, shots));
        if self.settings.profile {
            let has_profile = shots
                .get(self.mission.active)
                .and_then(|shot| shot.solution.as_ref().ok())
                .is_some_and(|sol| sol.profile.len() >= 2);
            let panel_h = if has_profile {
                PROFILE_HEIGHT
            } else {
                EMPTY_PROFILE_HEIGHT
            };
            let profile_frame = Frame::NONE
                .fill(colours.panel)
                .stroke(Stroke::new(1.0, colours.hairline))
                .inner_margin(Margin::same(6));
            egui::Panel::bottom("profile")
                .frame(profile_frame)
                .exact_size(panel_h)
                .show(ui, |ui| self.side_view(ui, shots));
        }
        egui::CentralPanel::default()
            .frame(Frame::NONE.fill(colours.background).inner_margin(Margin::same(6)))
            .show(ui, |ui| {
                self.toolbar(ui);
                ui.add_space(4.0);
                self.map_canvas(ui, shots, false);
            });
    }

    fn mobile_layout(&mut self, ui: &mut Ui, shots: &[Shot]) {
        if !self.mobile_mode_initialized {
            self.canvas.mode = ClickMode::Pan;
            self.mobile_mode_initialized = true;
        }
        let viewport_h = ui.available_height();
        let insets = self.safe_insets;
        let colours = theme::palette(self.settings.dark);
        let top_frame = Frame::NONE
            .fill(colours.panel)
            .stroke(Stroke::new(1.0, colours.hairline))
            .inner_margin(Margin {
                top: clamp_margin(insets.top + 6.0),
                bottom: 6,
                left: clamp_margin(insets.left + 8.0),
                right: clamp_margin(insets.right + 8.0),
            });
        let bottom_frame = Frame::NONE
            .fill(colours.panel)
            .stroke(Stroke::new(1.0, colours.hairline))
            .inner_margin(Margin {
                top: 6,
                bottom: clamp_margin(insets.bottom + 8.0),
                left: clamp_margin(insets.left + 8.0),
                right: clamp_margin(insets.right + 8.0),
            });

        // 1. Permanent top Map Legend dropdown bar + live firing-solution bar (clears notch / Dynamic Island).
        egui::Panel::top("mobile-readout")
            .frame(top_frame)
            .show(ui, |ui| {
                self.mobile_legend_bar(ui);
                ui.add_space(4.0);
                self.mobile_readout_bar(ui, shots);
            });

        // 2. Bottom one-thumb Tap Mode bar + 4-tab collapsible sheet.
        egui::Panel::bottom("mobile-sheet")
            .frame(bottom_frame)
            .show(ui, |ui| {
                self.mobile_tap_bar(ui);
                ui.add_space(4.0);
                self.mobile_sheet_handle(ui);
                match self.active_mobile_tab() {
                    Some(MobileTab::Keypad) => {
                        ui.separator();
                        let safe_cap = (viewport_h - insets.top - insets.bottom - 236.0).max(90.0);
                        let keypad_h = self.keypad.preferred_height().min(safe_cap);
                        egui::ScrollArea::vertical()
                            .id_salt("mobile-grid-picker-scroll")
                            .auto_shrink([false, false])
                            .min_scrolled_height(keypad_h)
                            .max_height(safe_cap)
                            .show(ui, |ui| self.grid_picker_ui(ui));
                    }
                    Some(MobileTab::Controls) => {
                        ui.separator();
                        let safe_cap = (viewport_h - insets.top - insets.bottom - 276.0).max(120.0);
                        let body_max_h = (viewport_h * 0.46).clamp(160.0, 420.0).min(safe_cap);
                        self.mobile_sheet_body(ui, shots, body_max_h);
                    }
                    Some(MobileTab::Offset) => {
                        ui.separator();
                        let safe_cap = (viewport_h - insets.top - insets.bottom - 276.0).max(120.0);
                        let body_max_h = (viewport_h * 0.46).clamp(160.0, 420.0).min(safe_cap);
                        self.mobile_offset_tab(ui, body_max_h);
                    }
                    Some(MobileTab::Display) => {
                        ui.separator();
                        let safe_cap = (viewport_h - insets.top - insets.bottom - 276.0).max(120.0);
                        let body_max_h = (viewport_h * 0.46).clamp(160.0, 420.0).min(safe_cap);
                        self.mobile_display_tab(ui, body_max_h);
                    }
                    None => {}
                }
            });

        // 3. Map canvas occupies all remaining height between live readout and bottom sheet.
        egui::CentralPanel::default()
            .frame(Frame::NONE.fill(colours.background))
            .show(ui, |ui| {
                self.map_canvas(ui, shots, true);
            });
    }

    fn mobile_sheet_handle(&mut self, ui: &mut Ui) {
        const H: f32 = 44.0;
        let colours = theme::palette(self.settings.dark);
        let active = self.active_mobile_tab();
        let spacing = ui.spacing().item_spacing.x;
        let tab_w = ((ui.available_width() - spacing * 3.0) / 4.0).max(52.0);
        const TABS: [(MobileTab, &str); 4] = [
            (MobileTab::Controls, "CONTROLS"),
            (MobileTab::Keypad, "KEYPAD"),
            (MobileTab::Offset, "OFFSET"),
            (MobileTab::Display, "DISPLAY"),
        ];
        ui.horizontal(|ui| {
            for (tab, label) in TABS {
                let selected = active == Some(tab);
                if ui
                    .add(theme::tile(selected, label, colours, vec2(tab_w, H)))
                    .clicked()
                {
                    let next = if selected { None } else { Some(tab) };
                    self.set_mobile_tab(next);
                }
            }
        });
    }

    #[cfg(all(feature = "shots", not(target_arch = "wasm32")))]
    fn tick_screenshot(&mut self, context: &Context) {
        let ready = !self.loader.is_loading() && !self.flow.is_busy();
        if let Some(screenshot) = &mut self.screenshot {
            screenshot.tick(context, ready);
        }
    }

    /// Screenshot runs must not overwrite the user's remembered settings.
    fn remembers_settings(&self) -> bool {
        #[cfg(all(feature = "shots", not(target_arch = "wasm32")))]
        {
            self.screenshot.is_none()
        }
        #[cfg(not(all(feature = "shots", not(target_arch = "wasm32"))))]
        {
            true
        }
    }
}

impl eframe::App for CalcApp {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        self.draw(ui);
        #[cfg(all(feature = "shots", not(target_arch = "wasm32")))]
        self.tick_screenshot(ui.ctx());
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        if self.remembers_settings() {
            eframe::set_value(storage, STORAGE_KEY, &self.settings);
        }
    }

    /// Panel sizes from a screenshot run are not the user's either.
    fn persist_egui_memory(&self) -> bool {
        self.remembers_settings()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mobile_tab_and_keypad_stay_synchronized() {
        let mut app = CalcApp::headless(Args::default()).expect("app");
        assert_eq!(app.active_mobile_tab(), None);
        assert!(!app.sheet_open());

        // set_sheet_open(true/false) maps cleanly to Controls / None.
        app.set_sheet_open(true);
        assert_eq!(app.active_mobile_tab(), Some(MobileTab::Controls));
        assert!(app.sheet_open());
        assert!(!app.keypad.open);

        app.set_sheet_open(false);
        assert_eq!(app.active_mobile_tab(), None);
        assert!(!app.sheet_open());

        // open_grid_picker switches to Keypad and sets sheet_open() false.
        app.set_mobile_tab(Some(MobileTab::Controls));
        app.open_grid_picker(PickerTarget::Target);
        assert_eq!(app.active_mobile_tab(), Some(MobileTab::Keypad));
        assert!(app.keypad.open);
        assert!(!app.sheet_open());

        // close_grid_picker (DONE) clears Keypad -> None.
        app.close_grid_picker();
        assert_eq!(app.active_mobile_tab(), None);
        assert!(!app.keypad.open);

        // Switching from Keypad -> Offset closes Keypad.
        app.open_grid_picker(PickerTarget::Launcher);
        app.set_mobile_tab(Some(MobileTab::Offset));
        assert_eq!(app.active_mobile_tab(), Some(MobileTab::Offset));
        assert!(!app.keypad.open);
        assert!(app.sheet_open());

        // close_grid_picker must NOT close Controls (e.g. map switch inside Controls).
        app.set_mobile_tab(Some(MobileTab::Controls));
        app.close_grid_picker();
        assert_eq!(app.active_mobile_tab(), Some(MobileTab::Controls));

        // Direct keypad.open_for calls are honored by active_mobile_tab().
        app.set_mobile_tab(None);
        app.keypad.open_for(PickerTarget::Target, None);
        assert_eq!(app.active_mobile_tab(), Some(MobileTab::Keypad));
    }

    #[test]
    fn with_settings_wires_flow_domains_and_zero_horizon_cli() {
        let mut settings = Settings {
            flow_land: false,
            flow_sea: true,
            flow_air: false,
            flow_horizon_min: 0.0,
            ..Settings::default()
        };
        let app = CalcApp::with_settings(Args::default(), settings.clone()).expect("app");
        assert_eq!(app.settings.flow_horizon_min, 0.0);
        assert_eq!(app.flow.cursor_s, 0.0);
        assert_eq!(
            app.flow.domains(),
            crate::flow::FlowDomains {
                land: false,
                sea: true,
                air: false,
            }
        );

        settings.flow_horizon_min = -2.0;
        let clamped = CalcApp::with_settings(Args::default(), settings).expect("app");
        assert_eq!(clamped.settings.flow_horizon_min, 0.0);

        let args = Args {
            flow_seconds: Some(90.0),
            flow_horizon_s: Some(45.0),
            flow_air: true,
            ..Args::default()
        };
        let cli_app = CalcApp::with_settings(args, Settings::default()).expect("cli app");
        assert!(cli_app.settings.flow_enabled);
        assert!(cli_app.settings.flow_air);
        assert!((cli_app.settings.flow_horizon_min - 0.75).abs() < 1e-6);
        assert!((cli_app.flow.cursor_s - 45.0).abs() < 1e-6);
        assert_eq!(
            cli_app.flow.domains(),
            crate::flow::FlowDomains {
                land: true,
                sea: true,
                air: true,
            }
        );
    }
}
