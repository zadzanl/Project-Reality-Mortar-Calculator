//! Lightweight, offline-safe PRSPY live server sync (`servers.realitymod.com/api/ServerInfo`).
//!
//! Fetches the public JSON feed (`Access-Control-Allow-Origin: *`, `max-age=60`),
//! ranks populated PvP English servers, and maps `(mapname, gametype, bf2_mapsize)`
//! deterministically to our 84-map catalog and `dod_layers.bin` layer IDs.

use std::sync::mpsc::{channel, Receiver, TryRecvError};

use eframe::egui::Context;
use pr_core::{DodCatalog, MapCatalog};
use serde::Deserialize;

/// Live PRSPY JSON API endpoint (verified from `prspy.realitymod.org/javascript/prspy.min.js`).
pub const PRSPY_API_URL: &str = "https://servers.realitymod.com/api/ServerInfo";

/// Polite minimum interval between live refreshes (seconds).
pub const FETCH_COOLDOWN_S: f64 = 30.0;

#[cfg(not(target_arch = "wasm32"))]
const USER_AGENT: &str = concat!("PR-Mortar-Calculator/", env!("CARGO_PKG_VERSION"));

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveServer {
    pub id: String,
    pub name: String,
    pub country: String,
    pub players: u32,
    pub max_players: u32,
    pub map_name: String,
    pub game_mode: String,
    pub layer_size: u32,
    pub passworded: bool,
    pub team1: Option<String>,
    pub team2: Option<String>,
}

impl LiveServer {
    /// Display name without the leading `[PR v1.x.x.x] ` server prefix.
    pub fn clean_name(&self) -> &str {
        let s = self.name.trim();
        if let Some(rest) = s.strip_prefix("[PR ") {
            if let Some(end) = rest.find(']') {
                return rest[end + 1..].trim();
            }
        }
        s
    }

    pub fn is_coop(&self) -> bool {
        let m = self.game_mode.to_ascii_lowercase();
        m.contains("coop") || m.contains("co-op")
    }

    pub fn is_gungame(&self) -> bool {
        self.game_mode.to_ascii_lowercase().contains("gungame")
    }

    pub fn mode_short(&self) -> &'static str {
        match normalize_mode(&self.game_mode) {
            "gpm_cq" => "AAS",
            "gpm_insurgency" => "INS",
            "gpm_skirmish" => "SKIRM",
            "gpm_vehicles" => "VW",
            "gpm_cnc" => "CNC",
            "gpm_coop" => "COOP",
            "gpm_gungame" => "GG",
            _ => "MOD",
        }
    }

    pub fn layer_abbr(&self) -> &'static str {
        match self.layer_size {
            16 => "Inf",
            32 => "Alt",
            64 => "Std",
            128 => "Lrg",
            _ => "",
        }
    }
}

/// Resolved local map pack ID and layer ID for a [`LiveServer`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MatchedMapLayer {
    pub map_id: String,
    pub layer_id: Option<String>,
}

#[derive(Deserialize)]
struct ApiResponse {
    #[serde(default)]
    servers: Vec<ApiServer>,
}

#[derive(Deserialize)]
struct ApiServer {
    #[serde(rename = "serverId", default)]
    server_id: String,
    #[serde(rename = "countryFlag", default)]
    country_flag: String,
    #[serde(default)]
    properties: ApiProperties,
}

#[derive(Default, Deserialize)]
struct ApiProperties {
    #[serde(default)]
    hostname: String,
    #[serde(default)]
    mapname: String,
    #[serde(default)]
    gametype: String,
    #[serde(default)]
    gamevariant: String,
    #[serde(default, deserialize_with = "de_u32_flex")]
    numplayers: u32,
    #[serde(default, deserialize_with = "de_u32_flex")]
    maxplayers: u32,
    #[serde(default, deserialize_with = "de_u32_flex")]
    bf2_mapsize: u32,
    #[serde(default, deserialize_with = "de_bool_flex")]
    password: bool,
    #[serde(default)]
    bf2_team1: String,
    #[serde(default)]
    bf2_team2: String,
}

fn de_u32_flex<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<u32, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Flex {
        Num(u32),
        Str(String),
    }
    Ok(match Option::<Flex>::deserialize(deserializer)? {
        Some(Flex::Num(n)) => n,
        Some(Flex::Str(s)) => s.trim().parse().unwrap_or(0),
        None => 0,
    })
}

fn de_bool_flex<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<bool, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Flex {
        Bool(bool),
        Num(u32),
        Str(String),
    }
    Ok(match Option::<Flex>::deserialize(deserializer)? {
        Some(Flex::Bool(b)) => b,
        Some(Flex::Num(n)) => n != 0,
        Some(Flex::Str(s)) => matches!(s.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes"),
        None => false,
    })
}

/// Parse raw JSON from `https://servers.realitymod.com/api/ServerInfo`.
pub fn parse_server_info(json: &str) -> Result<Vec<LiveServer>, String> {
    let payload: ApiResponse =
        serde_json::from_str(json).map_err(|e| format!("Invalid PRSPY JSON: {e}"))?;
    let mut out = Vec::with_capacity(payload.servers.len());
    for entry in payload.servers {
        let p = entry.properties;
        if p.hostname.trim().is_empty() || p.mapname.trim().is_empty() {
            continue;
        }
        if !p.gamevariant.is_empty() && !p.gamevariant.eq_ignore_ascii_case("pr") {
            continue;
        }
        out.push(LiveServer {
            id: entry.server_id,
            name: p.hostname,
            country: entry.country_flag,
            players: p.numplayers,
            max_players: p.maxplayers,
            map_name: p.mapname,
            game_mode: p.gametype,
            layer_size: p.bf2_mapsize,
            passworded: p.password,
            team1: (!p.bf2_team1.trim().is_empty()).then_some(p.bf2_team1),
            team2: (!p.bf2_team2.trim().is_empty()).then_some(p.bf2_team2),
        });
    }
    Ok(out)
}

/// Whether `server` is likely an English-language PR:BF2 server.
pub fn is_english_server(server: &LiveServer) -> bool {
    let lower = server.clean_name().to_ascii_lowercase();
    const NON_ENG_TAGS: &[&str] = &[
        "[ru]",
        "[rus]",
        "[cn]",
        "[ch]",
        "[br]",
        "[latino]",
        "[latam]",
        "[latamsquad]",
        "[es]",
        "[esp]",
        "[ar]",
        "[fr]",
        "[de]",
        "[ger]",
        "[pl]",
        "[tr]",
        "[kr]",
        "[jp]",
        "realitybrasil",
        "tiktok war",
        "arabic battlefield",
        "latamsquad",
        "espanol",
        "español",
        "russian",
    ];
    if NON_ENG_TAGS.iter().any(|tag| lower.contains(tag)) {
        return false;
    }
    const ENG_TAGS: &[&str] = &[
        "[eng]",
        "(eng)",
        "[en]",
        " eng ",
        "english",
        "[us]",
        "[usa]",
        "[uk]",
        "[au]",
        "[na]",
        "[eu/eng]",
        "alliance eu",
        "eurozone",
        "hog ",
        "prta",
        "free candy",
    ];
    if ENG_TAGS.iter().any(|tag| lower.contains(tag)) {
        return true;
    }
    matches!(
        server.country.to_ascii_uppercase().as_str(),
        "US" | "GB" | "UK" | "CA" | "AU" | "NZ" | "IE" | "EU"
    )
}

fn is_eligible(server: &LiveServer, include_coop: bool) -> bool {
    !server.passworded
        && server.players > 0
        && !server.is_gungame()
        && (include_coop || !server.is_coop())
}

/// Eligible populated servers sorted by player count descending.
pub fn rank_servers(servers: &[LiveServer], include_coop: bool) -> Vec<&LiveServer> {
    let mut list: Vec<&LiveServer> = servers
        .iter()
        .filter(|s| is_eligible(s, include_coop))
        .collect();
    list.sort_by(|a, b| {
        b.players
            .cmp(&a.players)
            .then_with(|| is_english_server(b).cmp(&is_english_server(a)))
            .then_with(|| a.clean_name().cmp(b.clean_name()))
    });
    list
}

/// Pick the highest-populated English server (falling back to the highest-populated
/// eligible server if no English server is currently populated).
pub fn select_top_english_server(servers: &[LiveServer], include_coop: bool) -> Option<&LiveServer> {
    let ranked = rank_servers(servers, include_coop);
    ranked
        .iter()
        .copied()
        .find(|s| is_english_server(s))
        .or_else(|| ranked.first().copied())
}

fn normalize_mode(mode: &str) -> &str {
    match mode.trim().to_ascii_lowercase().as_str() {
        "gpm_cq" | "aas" | "advance and secure" => "gpm_cq",
        "gpm_insurgency" | "insurgency" | "ins" => "gpm_insurgency",
        "gpm_skirmish" | "skirmish" => "gpm_skirmish",
        "gpm_vehicles" | "vehicle warfare" | "vw" => "gpm_vehicles",
        "gpm_cnc" | "cnc" | "command and control" => "gpm_cnc",
        "gpm_coop" | "co-operative" | "coop" | "co-op" => "gpm_coop",
        "gpm_gungame" | "gungame" => "gpm_gungame",
        _ => "gpm_cq",
    }
}

fn normalize_map_key(name: &str) -> String {
    let trimmed = name.trim();
    // Strip PR display suffixes such as " - BETA", " - ALPHA", " - TEST".
    let base = match trimmed.find(" - ") {
        Some(idx) => {
            let tail = trimmed[idx + 3..].trim().to_ascii_lowercase();
            if tail.starts_with("beta") || tail.starts_with("alpha") || tail.starts_with("test") {
                &trimmed[..idx]
            } else {
                trimmed
            }
        }
        None => trimmed,
    };
    base.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

/// Match a PRSPY server's `(map_name, game_mode, layer_size)` to our local
/// `available_maps` pack ID and `dod_layers.bin` layer ID.
///
/// Verified 84/84 against every PR:BF2 v1.9.0.1 `.desc` `<name>` entry.
pub fn match_map_and_layer(
    server: &LiveServer,
    available_maps: &[String],
    catalog: &MapCatalog,
    dod: &DodCatalog,
) -> Option<MatchedMapLayer> {
    let key = normalize_map_key(&server.map_name);
    if key.is_empty() {
        return None;
    }
    // 5 irregular PR:BF2 .desc display names whose folder stem differs beyond a `_2` suffix.
    let explicit_alias = match key.as_str() {
        "kafrhalab" => Some("kafar_halab"),
        "korengalvalley" => Some("korengal"),
        "operationbarracuda" => Some("op_barracuda"),
        "routee106" => Some("route"),
        "tadsaeoffensive" => Some("tad_sae"),
        _ => None,
    };

    let map_id = if let Some(alias) = explicit_alias {
        available_maps.iter().find(|id| id.as_str() == alias).cloned()
    } else {
        let with_v2 = format!("{key}2");
        available_maps
            .iter()
            .find(|id| {
                catalog.get(id).is_some()
                    && (normalize_map_key(id) == key || normalize_map_key(id) == with_v2)
            })
            .cloned()
    }?;

    let mode = normalize_mode(&server.game_mode);
    let layer_id = if server.layer_size > 0 {
        let exact = format!("{mode}/{}", server.layer_size);
        let layers = dod.layers_for(&map_id);
        if layers.iter().any(|l| l.id == exact) {
            Some(exact)
        } else {
            // Co-Op servers run standard AAS layer layouts on the same size.
            let aas_fallback = format!("gpm_cq/{}", server.layer_size);
            layers
                .iter()
                .find(|l| l.id == aas_fallback)
                .or_else(|| layers.first())
                .map(|l| l.id.clone())
        }
    } else {
        dod.layers_for(&map_id).first().map(|l| l.id.clone())
    };

    Some(MatchedMapLayer { map_id, layer_id })
}

/// Maximum PRSPY JSON payload accepted by native/WASM fetchers (10 MiB).
#[cfg(target_arch = "wasm32")]
const MAX_PRSPY_BYTES: usize = 10 * 1024 * 1024;
#[cfg(target_arch = "wasm32")]
const FETCH_TIMEOUT_MS: i32 = 10_000;

/// Non-blocking PRSPY client with polite `30 s` cooldown and zero startup stalling.
#[derive(Default)]
pub struct PrspyClient {
    pub open: bool,
    pub include_coop: bool,
    pub in_flight: bool,
    pub servers: Vec<LiveServer>,
    pub error: Option<String>,
    pub synced_label: Option<String>,
    /// When true, applies the top English server automatically once this fetch finishes.
    pub apply_top_on_finish: bool,
    last_fetch_time_s: Option<f64>,
    pending: Option<Receiver<Result<Vec<LiveServer>, String>>>,
}

impl PrspyClient {
    /// Seconds remaining before another live request is permitted (`0.0` when ready).
    pub fn cooldown_remaining_s(&self, now_s: f64) -> f64 {
        match self.last_fetch_time_s {
            Some(prev) => (FETCH_COOLDOWN_S - (now_s - prev)).max(0.0),
            None => 0.0,
        }
    }

    /// Start a background fetch if not already running and past cooldown.
    pub fn fetch(&mut self, ctx: &Context, now_s: f64, apply_top: bool) -> bool {
        if self.in_flight {
            self.apply_top_on_finish |= apply_top;
            return false;
        }
        if !self.servers.is_empty() && self.cooldown_remaining_s(now_s) > 0.0 {
            return false;
        }
        self.in_flight = true;
        self.error = None;
        self.last_fetch_time_s = Some(now_s);
        self.apply_top_on_finish |= apply_top;
        let (tx, rx) = channel();
        self.pending = Some(rx);
        spawn_fetch(ctx.clone(), tx);
        true
    }

    /// Poll for a completed background fetch. Returns `true` when new data arrived.
    pub fn poll(&mut self) -> bool {
        let Some(rx) = self.pending.as_ref() else {
            return false;
        };
        let result = match rx.try_recv() {
            Ok(outcome) => outcome,
            Err(TryRecvError::Empty) => return false,
            Err(TryRecvError::Disconnected) => Err("PRSPY fetch worker stopped unexpectedly".to_owned()),
        };
        self.pending = None;
        self.in_flight = false;
        match result {
            Ok(servers) => {
                self.servers = servers;
                self.error = None;
                true
            }
            Err(err) => {
                self.error = Some(err);
                self.apply_top_on_finish = false;
                false
            }
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn spawn_fetch(ctx: Context, tx: std::sync::mpsc::Sender<Result<Vec<LiveServer>, String>>) {
    std::thread::spawn(move || {
        let outcome = fetch_blocking();
        let _ = tx.send(outcome);
        ctx.request_repaint();
    });
}

#[cfg(not(target_arch = "wasm32"))]
fn fetch_blocking() -> Result<Vec<LiveServer>, String> {
    let agent = ureq::AgentBuilder::new()
        .timeout(std::time::Duration::from_secs(10))
        .user_agent(USER_AGENT)
        .build();
    let response = agent
        .get(PRSPY_API_URL)
        .call()
        .map_err(|e| format!("PRSPY offline or unreachable ({e})"))?;
    let body = response
        .into_string()
        .map_err(|e| format!("Failed reading PRSPY response: {e}"))?;
    parse_server_info(&body)
}

#[cfg(target_arch = "wasm32")]
fn spawn_fetch(ctx: Context, tx: std::sync::mpsc::Sender<Result<Vec<LiveServer>, String>>) {
    wasm_bindgen_futures::spawn_local(async move {
        let outcome = fetch_wasm().await;
        let _ = tx.send(outcome);
        ctx.request_repaint();
    });
}

#[cfg(target_arch = "wasm32")]
async fn fetch_wasm() -> Result<Vec<LiveServer>, String> {
    use eframe::wasm_bindgen::closure::Closure;
    use eframe::wasm_bindgen::JsCast;
    use wasm_bindgen_futures::JsFuture;

    let window = web_sys::window().ok_or_else(|| "No browser window".to_owned())?;
    let controller = web_sys::AbortController::new()
        .map_err(|_| "AbortController unavailable".to_owned())?;
    let signal = controller.signal();
    let abort_ctrl = controller.clone();
    let abort_cb = Closure::once(move || abort_ctrl.abort());
    let timer_id = window
        .set_timeout_with_callback_and_timeout_and_arguments_0(
            abort_cb.as_ref().unchecked_ref(),
            FETCH_TIMEOUT_MS,
        )
        .ok();

    let init = web_sys::RequestInit::new();
    init.set_method("GET");
    init.set_signal(Some(&signal));

    let fetched = async {
        let value = JsFuture::from(window.fetch_with_str_and_init(PRSPY_API_URL, &init))
            .await
            .map_err(|_| "PRSPY offline or blocked".to_owned())?;
        let response: web_sys::Response = value
            .dyn_into()
            .map_err(|_| "Unexpected fetch response".to_owned())?;
        if !response.ok() {
            return Err(format!("PRSPY HTTP {}", response.status()));
        }
        if let Ok(Some(len_hdr)) = response.headers().get("content-length") {
            if let Ok(len) = len_hdr.parse::<u64>() {
                if len > MAX_PRSPY_BYTES as u64 {
                    return Err("PRSPY response too large".to_owned());
                }
            }
        }
        let text_promise = response
            .text()
            .map_err(|_| "Failed to read PRSPY body".to_owned())?;
        let text = JsFuture::from(text_promise)
            .await
            .map_err(|_| "Failed awaiting PRSPY body".to_owned())?
            .as_string()
            .ok_or_else(|| "Non-text PRSPY response".to_owned())?;
        if text.len() > MAX_PRSPY_BYTES {
            return Err("PRSPY response exceeded size limit".to_owned());
        }
        parse_server_info(&text)
    }
    .await;

    if let Some(id) = timer_id {
        window.clear_timeout_with_handle(id);
    }
    drop(abort_cb);
    fetched
}
