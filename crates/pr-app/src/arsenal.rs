//! Which weapons to offer on a map.

use pr_core::{MapInfo, WeaponCategory, WeaponProfile};

pub const CATEGORIES: [(WeaponCategory, &str); 4] = [
    (WeaponCategory::Mortar, "Mortar"),
    (WeaponCategory::Grenadier, "Grenadier"),
    (WeaponCategory::Vehicle, "Vehicle"),
    (WeaponCategory::Rocket, "Rocket"),
];

/// Whether the game can put `weapon` on this map: a playing faction carries
/// it, or (for vehicle mounts) a vehicle with it spawns there.
pub fn on_map(weapon: &WeaponProfile, info: &MapInfo) -> bool {
    if weapon.follows_chassis() {
        info.vehicle_weapons.contains(&weapon.id)
    } else {
        weapon.factions.iter().any(|f| info.factions.contains(f))
    }
}

/// Weapons of one category; only those on the map unless `everything`.
pub fn offered<'a>(
    weapons: &'a [WeaponProfile],
    map: Option<&MapInfo>,
    category: WeaponCategory,
    everything: bool,
) -> Vec<&'a WeaponProfile> {
    weapons
        .iter()
        .filter(|w| w.category == category)
        .filter(|w| everything || map.is_none_or(|info| on_map(w, info)))
        .collect()
}
