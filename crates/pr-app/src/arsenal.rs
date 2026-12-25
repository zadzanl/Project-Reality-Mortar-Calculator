//! Which weapons to offer on a map or specific map layer.

use pr_core::{DodLayer, MapInfo, WeaponCategory, WeaponProfile};

pub const CATEGORIES: [(WeaponCategory, &str); 6] = [
    (WeaponCategory::Mortar, "Mortar"),
    (WeaponCategory::Grenadier, "Grenadier"),
    (WeaponCategory::Vehicle, "Vehicle"),
    (WeaponCategory::Rocket, "Rocket"),
    (WeaponCategory::Atgm, "ATGM"),
    (WeaponCategory::Emplacement, "Static"),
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

/// Weapons of one category filtered against the active map layer when present.
pub fn offered_for_layer<'a>(
    weapons: &'a [WeaponProfile],
    map: Option<&MapInfo>,
    layer: Option<&DodLayer>,
    category: WeaponCategory,
    everything: bool,
) -> Vec<&'a WeaponProfile> {
    weapons
        .iter()
        .filter(|w| w.category == category)
        .filter(|w| {
            everything
                || match layer {
                    Some(layer) => layer.is_weapon_available(w),
                    None => map.is_none_or(|info| on_map(w, info)),
                }
        })
        .collect()
}
