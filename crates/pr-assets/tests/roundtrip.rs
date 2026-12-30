//! The `.prmap` file must give back exactly what was packed, and refuse junk.

use pr_assets::{MapPack, PackError};

fn sample(resolution: usize) -> MapPack {
    // Rolling terrain with a cliff, so deltas go both ways and wrap.
    let heights = (0..resolution * resolution)
        .map(|i| {
            let (x, y) = (i % resolution, i / resolution);
            if x > resolution / 2 {
                65535 - (y as u16)
            } else {
                (x * 7 + y * 3) as u16
            }
        })
        .collect();
    MapPack {
        resolution,
        heights,
        minimap: b"RIFF....WEBP".to_vec(),
    }
}

#[test]
fn packing_is_lossless_and_shrinks_terrain() {
    let pack = sample(129);
    let bytes = pack.encode().unwrap();
    assert_eq!(MapPack::decode(&bytes).unwrap(), pack);
    assert!(bytes.len() < 129 * 129 * 2 / 10, "{} bytes", bytes.len());
}

#[test]
fn small_bumps_either_way_do_not_cost_a_second_byte_plane() {
    // Flat ground with a little noise: differences are tiny but have both signs.
    let resolution = 129;
    let mut seed = 1u32;
    let heights = (0..resolution * resolution)
        .map(|_| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            1000 + ((seed >> 16) % 3) as u16
        })
        .collect();
    let pack = MapPack {
        resolution,
        heights,
        minimap: Vec::new(),
    };
    let bytes = pack.encode().unwrap();
    assert_eq!(MapPack::decode(&bytes).unwrap(), pack);
    // The noise itself is worth about 6200 bytes.
    assert!(bytes.len() < 7000, "{} bytes", bytes.len());
}

#[test]
fn the_largest_possible_jumps_survive() {
    let pack = MapPack {
        resolution: 3,
        heights: vec![0, 32768, 65535, 32767, 1, 65534, 32769, 0, 65535],
        minimap: Vec::new(),
    };
    assert_eq!(MapPack::decode(&pack.encode().unwrap()).unwrap(), pack);
}

#[test]
fn junk_and_cut_off_files_are_errors() {
    assert!(matches!(MapPack::decode(b"PNG something"), Err(PackError::NotAPack)));
    let bytes = sample(33).encode().unwrap();
    for cut in [10, 20, bytes.len() - 3] {
        assert!(MapPack::decode(&bytes[..cut]).is_err(), "cut at {cut}");
    }
    // A header that claims a different size than the data holds.
    let mut lying = bytes.clone();
    lying[8] = 65;
    assert!(matches!(MapPack::decode(&lying), Err(PackError::Corrupt(_))));
}

#[test]
fn memory_and_dir_providers_list_and_load_packs() {
    use std::sync::mpsc::channel;
    use pr_assets::{candidate_map_dirs, DirMapProvider, MapProvider, MemoryMapProvider};

    let bytes = sample(17).encode().unwrap();
    let mut mem = MemoryMapProvider::default();
    mem.insert("korengal", bytes.clone());
    mem.insert("adak", bytes.clone());
    assert_eq!(mem.list_maps(), vec!["adak", "korengal"]);

    let (tx, rx) = channel();
    mem.load_pack("adak", Box::new(move |res| { let _ = tx.send(res); }));
    assert_eq!(rx.recv().unwrap().unwrap(), bytes);

    // Explicit override must be the sole candidate directory.
    let custom = std::path::Path::new("custom_maps_dir");
    assert_eq!(candidate_map_dirs(Some(custom)), vec![custom.to_path_buf()]);
    // Default discovery must include CWD packed_maps and OS app-data roots.
    let defaults = candidate_map_dirs(None);
    assert!(defaults.iter().any(|p| p.ends_with("packed_maps")));
    assert!(defaults.len() >= 4, "{defaults:?}");

    // DirMapProvider lists sorted .prmap stems and loads off-thread.
    let folder = std::env::temp_dir().join(format!("pr-assets-provider-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("muttrah_city_2.prmap"), &bytes).unwrap();
    std::fs::write(folder.join("notes.txt"), b"ignore").unwrap();

    let dir_provider = DirMapProvider::new(folder.clone());
    assert_eq!(dir_provider.list_maps(), vec!["muttrah_city_2"]);
    let (tx2, rx2) = channel();
    dir_provider.load_pack("muttrah_city_2", Box::new(move |res| { let _ = tx2.send(res); }));
    assert_eq!(rx2.recv().unwrap().unwrap(), bytes);

    // Layered DirMapProvider merges bundled maps with user overrides, giving earlier dirs priority.
    let override_folder =
        std::env::temp_dir().join(format!("pr-assets-override-{}", std::process::id()));
    std::fs::create_dir_all(&override_folder).unwrap();
    let custom_bytes = sample(9).encode().unwrap();
    std::fs::write(override_folder.join("muttrah_city_2.prmap"), &custom_bytes).unwrap();
    std::fs::write(override_folder.join("adak.prmap"), &custom_bytes).unwrap();
    let layered = DirMapProvider::from_dirs(vec![override_folder.clone(), folder.clone()])
        .expect("layered");
    assert_eq!(layered.list_maps(), vec!["adak", "muttrah_city_2"]);
    assert_eq!(layered.read_pack_sync("muttrah_city_2").unwrap(), custom_bytes);
    // User app-data roots must precede executable/system bundled directories.
    if let Some(user_dir) = pr_assets::user_maps_dir() {
        let user_pos = defaults.iter().position(|p| p == &user_dir).expect("user_maps_dir");
        let cwd_pos = defaults
            .iter()
            .position(|p| p == std::path::Path::new("./packed_maps") || p == std::path::Path::new(".\\packed_maps"))
            .expect("cwd packed_maps");
        assert!(user_pos < cwd_pos, "user overrides must take priority over bundled/cwd dirs");
    }

    std::fs::remove_dir_all(&override_folder).unwrap();
    std::fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn manifest_roundtrips_and_sorts_entries() {
    use pr_assets::{pretty_map_name, MapManifest, MapManifestEntry};

    assert_eq!(pretty_map_name("muttrah_city_2"), "Muttrah City 2");
    let manifest = MapManifest::new(vec![
        MapManifestEntry {
            id: "muttrah_city_2".into(),
            name: "Muttrah City 2".into(),
            size: 2048,
            bytes: 1_234_567,
            dsm_bytes: Some(42_000),
            roads_bytes: None,
        },
        MapManifestEntry {
            id: "al_basrah_2".into(),
            name: "Al Basrah 2".into(),
            size: 2048,
            bytes: 987_654,
            dsm_bytes: None,
            roads_bytes: None,
        },
    ]);
    assert_eq!(manifest.map_ids(), vec!["al_basrah_2", "muttrah_city_2"]);
    let json = manifest.to_json_pretty().unwrap();
    assert_eq!(MapManifest::from_json(&json).unwrap(), manifest);
    assert!(MapManifest::from_json(r#"{"version": 99, "maps": []}"#).is_err());
    assert!(MapManifest::from_json(
        r#"{"version": 1, "maps": [{"id":"../evil","name":"Evil","size":1024,"bytes":10}]}"#
    )
    .is_err());
}

#[test]
fn encode_and_decode_reject_bad_dimensions_trailing_bytes_and_traversal() {
    use pr_assets::{is_valid_map_id, DirMapProvider, MapProvider};
    use std::sync::mpsc::channel;

    // Invalid encode inputs must return Err, never panic.
    let zero = MapPack {
        resolution: 0,
        heights: vec![1, 2],
        minimap: Vec::new(),
    };
    assert!(matches!(zero.encode(), Err(PackError::Corrupt(_))));
    let mismatch = MapPack {
        resolution: 4,
        heights: vec![0; 15],
        minimap: Vec::new(),
    };
    assert!(matches!(mismatch.encode(), Err(PackError::Corrupt(_))));

    // Trailing bytes after heights must be rejected.
    let mut bytes = sample(17).encode().unwrap();
    bytes.push(0xAA);
    assert!(matches!(MapPack::decode(&bytes), Err(PackError::Corrupt(_))));

    // Path traversal map IDs rejected by validator and DirMapProvider.
    for bad in ["", "../secret", "a/b", "a\\b", "C:foo", "Foo", "foo.prmap"] {
        assert!(!is_valid_map_id(bad), "expected invalid: {bad:?}");
    }
    assert!(is_valid_map_id("muttrah_city_2"));
    assert!(is_valid_map_id("kashan-desert"));

    let dir_provider = DirMapProvider::new(std::env::temp_dir());
    assert!(dir_provider.read_pack_sync("../evil").is_err());
    let (tx, rx) = channel();
    dir_provider.load_pack("../evil", Box::new(move |r| { let _ = tx.send(r); }));
    assert!(rx.recv().unwrap().is_err());
}

#[test]
fn bundled_dod_catalog_roundtrips_matches_adak_and_triangulates_all_maps() {
    use pr_assets::{decode_dod_catalog, encode_dod_catalog, load_default_dod_catalog};
    use pr_core::{bf2_to_map, signed_area2, triangulate_polygon, DodTeam, MapCatalog};

    let catalog = load_default_dod_catalog().expect("bundled dod catalog");
    assert!(catalog.maps.len() >= 80, "{} maps", catalog.maps.len());

    let encoded = encode_dod_catalog(&catalog).expect("encode");
    // Option A (Phase C): 0.1 m / 1 deg rounded CPs, spawn clusters, and t=0 ground transports
    // bring PRDOD v1 from 68 KiB to ~362 KiB (< 400 KiB cap, << 2 MiB MAX_DOD_PACK_BYTES).
    assert!(encoded.len() < 400 * 1024, "too large: {} bytes", encoded.len());
    assert_eq!(decode_dod_catalog(&encoded).expect("decode"), catalog);

    // Verify Adak gpm_cq/64 (Std) is default, and gpm_cq/128 (Lrg) has Blue DOD North G1 + Red DOD East L7.
    let adak_std = catalog.layer("adak", None).expect("adak default layer");
    assert_eq!(adak_std.id, "gpm_cq/64");
    assert_eq!(adak_std.label, "AAS 64 (Std)");

    let adak_128 = catalog
        .layer("adak", Some("gpm_cq/128"))
        .expect("adak gpm_cq/128");
    assert_eq!(adak_128.id, "gpm_cq/128");
    assert_eq!(adak_128.label, "AAS 128 (Lrg)");
    assert_eq!(adak_128.team1.as_deref(), Some("ch"));
    assert_eq!(adak_128.team2.as_deref(), Some("usa"));

    let us_main = bf2_to_map(67.532, 1769.240, 4096.0);
    let ch_main = bf2_to_map(1576.905, -131.317, 4096.0);
    let airport = bf2_to_map(-557.074, 344.005, 4096.0);
    assert_eq!(adak_128.contains(us_main, 4096.0), Some(DodTeam::Team2));
    assert_eq!(adak_128.contains(ch_main, 4096.0), Some(DodTeam::Team1));
    assert_eq!(adak_128.contains(airport, 4096.0), None);

    // Every single extracted DOD polygon across all 80 maps must triangulate cleanly.
    let map_catalog = MapCatalog::load_default().expect("maps.toml");
    let mut checked = 0usize;
    for (map_id, layers) in &catalog.maps {
        let size = map_catalog.get(map_id).expect(map_id).size;
        for layer in layers {
            for zone in &layer.zones {
                let pts = zone.map_points(size);
                let tris = triangulate_polygon(&pts);
                assert!(!tris.is_empty(), "{map_id} {} produced 0 triangles", layer.id);
                let mut tri_area = 0.0;
                for &[a, b, c] in &tris {
                    assert!(a < pts.len() && b < pts.len() && c < pts.len());
                    let (pa, pb, pc) = (pts[a], pts[b], pts[c]);
                    tri_area +=
                        0.5 * ((pb.x - pa.x) * (pc.y - pa.y) - (pb.y - pa.y) * (pc.x - pa.x)).abs();
                }
                let poly_area = 0.5 * signed_area2(&pts).abs();
                if poly_area > 10.0 {
                    let rel_err = (tri_area - poly_area).abs() / poly_area;
                    assert!(
                        rel_err < 0.05,
                        "{map_id} {} area mismatch: tri={tri_area:.1} vs poly={poly_area:.1} (err={rel_err:.3})",
                        layer.id
                    );
                }
                checked += 1;
            }
        }
    }
    assert!(checked > 1000, "only checked {checked} zones");

    // Verify per-layer asset availability rules against diverse PR:BF2 v1.9.0.1 layers.
    use pr_core::{MortarStatus, WeaponAvailability, WeaponsConfig};
    let weapons = WeaponsConfig::load_default().expect("weapons.toml");
    let w = |id: &str| weapons.by_id(id).expect(id);

    // 1. < 2 km map: mortars disabled by map size, but Rocket Technical still spawned on INS.
    let fallujah_ins = catalog
        .layer("fallujah_west", Some("gpm_insurgency/64"))
        .expect("fallujah ins");
    assert_eq!(fallujah_ins.assets.mortars, MortarStatus::DisabledByMapSize);
    assert!(matches!(
        fallujah_ins.check_weapon(w("mortar_m252")),
        WeaponAvailability::Unavailable { short_badge: "NO MORTAR", .. }
    ));
    assert!(fallujah_ins.is_weapon_available(w("rocket_technical_ub_32_57_mm")));
    assert!(fallujah_ins.is_weapon_available(w("aavp_7a1_mk_19")));

    // 2. 4 km AAS vs Skirmish on Adak.
    assert!(adak_128.is_weapon_available(w("mortar_m252")));
    assert!(adak_128.is_weapon_available(w("mortar_pp87")));
    assert!(!adak_128.is_weapon_available(w("mortar_2b14")));
    let adak_skirmish = catalog
        .layer("adak", Some("gpm_skirmish/64"))
        .expect("adak skirmish");
    assert_eq!(
        adak_skirmish.assets.mortars,
        MortarStatus::DisabledByLayerConfig
    );
    assert!(!adak_skirmish.is_weapon_available(w("mortar_m252")));

    // 2b. Lashkar Valley defaults to INS 64 (Std) (GER vs Taliban) with 2x Fennek 40 mm GMG.
    let lashkar_std = catalog.layer("lashkar_valley", None).expect("lashkar default");
    assert_eq!(lashkar_std.id, "gpm_insurgency/64");
    assert_eq!(lashkar_std.label, "INS 64 (Std)");
    assert_eq!(lashkar_std.team1.as_deref(), Some("taliban"));
    assert_eq!(lashkar_std.team2.as_deref(), Some("ger"));
    assert!(lashkar_std.is_weapon_available(w("fennek_40_mm_gmg")));
    assert_eq!(
        lashkar_std
            .assets
            .vehicles
            .iter()
            .find(|v| v.weapon_id == "fennek_40_mm_gmg")
            .map(|v| v.count),
        Some(2)
    );

    // 3. 2 km Insurgency on Al Basrah: Insurgent mortars OK, BLUFOR M252 blocked, UB-32 + GMG spawned.
    let basrah_ins = catalog
        .layer("albasrah_2", Some("gpm_insurgency/64"))
        .expect("albasrah ins");
    assert_eq!(basrah_ins.assets.mortars, MortarStatus::Available);
    assert!(basrah_ins.is_weapon_available(w("mortar_insurgent")));
    assert!(!basrah_ins.is_weapon_available(w("mortar_m252")));
    assert!(basrah_ins.is_weapon_available(w("rocket_technical_ub_32_57_mm")));
    assert!(basrah_ins.is_weapon_available(w("land_rover_gmg_l134a1")));

    // 4. WW2 layers: Brecourt Assault has no mortars, while Omaha Beach has pre-placed static M252s for Team 1.
    let brecourt = catalog
        .layer("brecourt_assault", Some("gpm_cq/64"))
        .expect("brecourt");
    assert_eq!(brecourt.assets.mortars, MortarStatus::DisabledByLayerConfig);
    assert!(!brecourt.is_weapon_available(w("mortar_m252")));
    let omaha = catalog
        .layer("omaha_beach", Some("gpm_cq/64"))
        .expect("omaha");
    assert_eq!(omaha.assets.mortars, MortarStatus::Available);
    assert!(omaha.is_weapon_available(w("mortar_m252")));

    // 5. Vehicle Warfare (Kashan): no mortars and no infantry grenadiers.
    let kashan_vw = catalog
        .layer("kashan_desert", Some("gpm_vehicles/64"))
        .expect("kashan vw");
    assert_eq!(kashan_vw.assets.mortars, MortarStatus::DisabledByLayerConfig);
    assert!(kashan_vw.assets.no_infantry_kits);
    assert!(!kashan_vw.is_weapon_available(w("gl_m16a4")));
}

#[test]
fn exhaustive_84_map_layer_and_weapon_sanity_check() {
    use pr_assets::load_default_dod_catalog;
    use pr_core::{
        range_envelope, solve_firing_solution, MapCatalog, SolveOptions, Vec3, WeaponCategory,
        WeaponsConfig, PR_GAME_GRAVITY,
    };

    let maps = MapCatalog::load_default().expect("maps.toml");
    let weapons = WeaponsConfig::load_default().expect("weapons.toml");
    let dod = load_default_dod_catalog().expect("dod_layers.bin");

    // 1. Every map in maps.toml is covered in dod_layers.bin except GunGame-only maps.
    for map_id in maps.maps.keys() {
        if dod.layers_for(map_id).is_empty() {
            assert!(
                matches!(map_id.as_str(), "deagle5" | "shipment"),
                "unexpected map missing from dod_layers.bin: {map_id}"
            );
        }
    }

    // 2. Every layer's team factions, mortars, and spawned vehicles reference valid weapons.toml IDs.
    let mut layer_count = 0usize;
    for (map_id, layers) in &dod.maps {
        assert!(maps.get(map_id).is_some(), "unknown map in dod_layers: {map_id}");
        for layer in layers {
            layer_count += 1;
            assert!(
                layer.team1.is_some() && layer.team2.is_some(),
                "{map_id} {} missing faction(s): {:?} vs {:?}",
                layer.id,
                layer.team1,
                layer.team2
            );
            for mortar_id in [&layer.assets.team1_mortar, &layer.assets.team2_mortar]
                .into_iter()
                .flatten()
            {
                let profile = weapons
                    .by_id(mortar_id)
                    .unwrap_or_else(|| panic!("{map_id} {}: unknown mortar {mortar_id}", layer.id));
                assert_eq!(profile.category, WeaponCategory::Mortar);
            }
            for spawn in &layer.assets.vehicles {
                let profile = weapons.by_id(&spawn.weapon_id).unwrap_or_else(|| {
                    panic!("{map_id} {}: unknown vehicle {}", layer.id, spawn.weapon_id)
                });
                assert!(matches!(
                    profile.category,
                    WeaponCategory::Vehicle | WeaponCategory::Rocket
                ));
                assert!(spawn.count >= 1);
            }
        }
    }
    assert!(layer_count >= 700, "expected 700+ layers, got {layer_count}");

    // 3. Every single weapon produces a valid solution on its default arc AND every listed arc is reachable.
    for weapon in &weapons.weapons {
        let (near, far) = range_envelope(weapon, PR_GAME_GRAVITY)
            .unwrap_or_else(|| panic!("{}: empty range envelope", weapon.id));
        assert!(far > near + 10.0, "{}: invalid envelope ({near}, {far})", weapon.id);

        let mid = 0.5 * (near + far);
        let default_sol = solve_firing_solution(
            weapon,
            Vec3::new(0.0, 0.0, 0.0),
            Vec3::new(mid, 0.0, 0.0),
            SolveOptions {
                arc: weapon.default_arc(),
                base_gravity: PR_GAME_GRAVITY,
                ..Default::default()
            },
        );
        assert!(
            default_sol.is_ok(),
            "{} failed default arc {:?} at mid-range {mid:.0} m: {default_sol:?}",
            weapon.id,
            weapon.default_arc()
        );

        for &arc in &weapon.arcs {
            let reachable = (1..=20).any(|step| {
                let d = near + (far - near) * f64::from(step) / 21.0;
                solve_firing_solution(
                    weapon,
                    Vec3::new(0.0, 0.0, 0.0),
                    Vec3::new(d, 0.0, 0.0),
                    SolveOptions {
                        arc,
                        base_gravity: PR_GAME_GRAVITY,
                        ..Default::default()
                    },
                )
                .is_ok()
            });
            assert!(
                reachable,
                "{} lists impossible arc {arc:?} (elev [{}, {}])",
                weapon.id, weapon.min_elev_deg, weapon.max_elev_deg
            );
        }
    }
}

#[test]
fn decode_rejects_oversized_image_len_and_manifest_rejects_duplicates() {
    use pr_assets::{read_file_capped, DirMapProvider, MapManifest, MapProvider, MAX_PACK_BYTES};

    // Craft header with image_len > MAX_IMAGE_LEN (32 MiB) without allocating the payload.
    let mut header = Vec::new();
    header.extend_from_slice(b"PRMAP\x01\0\0");
    header.extend_from_slice(&2u32.to_le_bytes());
    header.extend_from_slice(&(33u32 * 1024 * 1024).to_le_bytes());
    header.extend_from_slice(&0u32.to_le_bytes());
    assert!(matches!(MapPack::decode(&header), Err(PackError::Corrupt(_))));

    // Duplicate IDs in manifest.json must be rejected.
    let dup = r#"{
        "version": 1,
        "maps": [
            { "id": "adak", "name": "Adak", "size": 4096, "bytes": 100 },
            { "id": "adak", "name": "Adak Dup", "size": 4096, "bytes": 200 }
        ]
    }"#;
    assert!(MapManifest::from_json(dup).is_err());

    // read_file_capped enforces the byte limit.
    let tmp = std::env::temp_dir().join(format!("pr_cap_test_{}.bin", std::process::id()));
    std::fs::write(&tmp, [0u8; 32]).unwrap();
    assert!(read_file_capped(&tmp, 16).is_err());
    assert_eq!(read_file_capped(&tmp, 32).unwrap().len(), 32);
    let _ = std::fs::remove_file(&tmp);

    // DirMapProvider::list_maps ignores filenames that fail is_valid_map_id.
    let dir = std::env::temp_dir().join(format!("pr_list_test_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("valid_map.prmap"), b"x").unwrap();
    std::fs::write(dir.join("BadName.prmap"), b"x").unwrap();
    std::fs::write(dir.join("has space.prmap"), b"x").unwrap();
    let list = DirMapProvider::new(dir.clone()).list_maps();
    assert_eq!(list, vec!["valid_map".to_owned()]);
    let _ = std::fs::remove_dir_all(&dir);
    let _ = MAX_PACK_BYTES;
}

#[test]
fn dsm_roundtrip_empty_and_dense_and_security_bounds() {
    use miniz_oxide::deflate::compress_to_vec;
    use pr_assets::{decode_dsm, encode_dsm, DSM_MAGIC, MAX_DSM_PACK_BYTES};
    use pr_core::{DsmGrid, DsmTile, DSM_TILE_CELLS, DSM_TILE_DIM};

    // 1. Empty DSM (tile_count == 0) roundtrips cleanly and handles both empty and deflated-empty bodies.
    let empty = DsmGrid::new(2048, 1.0, 0.5, Vec::new()).expect("empty dsm");
    let empty_bytes = encode_dsm(&empty).expect("encode empty");
    assert_eq!(empty_bytes.len(), 20);
    assert_eq!(decode_dsm(&empty_bytes).expect("decode empty"), empty);

    let mut empty_deflated = empty_bytes.clone();
    let deflated_zero = compress_to_vec(&[], 9);
    empty_deflated[16..20].copy_from_slice(&(deflated_zero.len() as u32).to_le_bytes());
    empty_deflated.extend_from_slice(&deflated_zero);
    assert_eq!(decode_dsm(&empty_deflated).expect("decode deflated empty"), empty);

    // 2. Non-empty sparse DSM roundtrips losslessly.
    let mut h0 = Box::new([0u8; DSM_TILE_CELLS]);
    h0[2 * DSM_TILE_DIM + 3] = 24; // 12.0 m
    let mut h1 = Box::new([0u8; DSM_TILE_CELLS]);
    h1[31 * DSM_TILE_DIM + 31] = 255; // 127.5 m
    let grid = DsmGrid::new(
        64,
        1.0,
        0.5,
        vec![
            DsmTile { tx: 0, ty: 0, heights: h0 },
            DsmTile { tx: 1, ty: 1, heights: h1 },
        ],
    )
    .expect("valid dsm");
    let encoded = encode_dsm(&grid).expect("encode dsm");
    let decoded = decode_dsm(&encoded).expect("decode dsm");
    assert_eq!(decoded, grid);
    assert_eq!(decoded.height_agl_at(3.5, 2.5), 12.0);
    assert_eq!(decoded.height_agl_at(63.5, 63.5), 127.5);

    // 3. Bad magic, truncated header, truncated body, trailing bytes.
    assert!(matches!(decode_dsm(b"NOTDSM\x01\0"), Err(PackError::NotAPack)));
    assert!(matches!(decode_dsm(&encoded[..12]), Err(PackError::Truncated)));
    assert!(matches!(
        decode_dsm(&encoded[..encoded.len() - 1]),
        Err(PackError::Truncated)
    ));
    let mut trailing = encoded.clone();
    trailing.push(0xFF);
    assert!(matches!(decode_dsm(&trailing), Err(PackError::Corrupt(_))));

    // 4. Oversized input > MAX_DSM_PACK_BYTES rejected immediately.
    let mut huge = vec![0u8; MAX_DSM_PACK_BYTES + 1];
    huge[..8].copy_from_slice(DSM_MAGIC);
    assert!(matches!(decode_dsm(&huge), Err(PackError::Corrupt(_))));

    // 5. Non-zero flags, zero grid_size, grid_size > 4096, zero cell/step rejected.
    let mut bad_flags = encoded.clone();
    bad_flags[14] = 1;
    assert!(matches!(decode_dsm(&bad_flags), Err(PackError::Corrupt(_))));

    let mut zero_grid = encoded.clone();
    zero_grid[8..10].copy_from_slice(&0u16.to_le_bytes());
    assert!(matches!(decode_dsm(&zero_grid), Err(PackError::Corrupt(_))));

    let mut big_grid = encoded.clone();
    big_grid[8..10].copy_from_slice(&4097u16.to_le_bytes());
    assert!(matches!(decode_dsm(&big_grid), Err(PackError::Corrupt(_))));

    let mut zero_cell = encoded.clone();
    zero_cell[10] = 0;
    assert!(matches!(decode_dsm(&zero_cell), Err(PackError::Corrupt(_))));

    let mut zero_step = encoded.clone();
    zero_step[11] = 0;
    assert!(matches!(decode_dsm(&zero_step), Err(PackError::Corrupt(_))));

    // Helper to build a raw `.prdsm` with custom decompressed payload.
    let build_raw = |grid_size: u16, tile_count: u16, raw_payload: &[u8]| {
        let comp = compress_to_vec(raw_payload, 9);
        let mut out = Vec::new();
        out.extend_from_slice(DSM_MAGIC);
        out.extend_from_slice(&grid_size.to_le_bytes());
        out.push(10);
        out.push(50);
        out.extend_from_slice(&tile_count.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&(comp.len() as u32).to_le_bytes());
        out.extend_from_slice(&comp);
        out
    };

    // 6. Truncated deflate payload (decompressed.len() < expected) rejected.
    let short_payload = build_raw(64, 1, &[0u8; 500]);
    assert!(matches!(decode_dsm(&short_payload), Err(PackError::Corrupt(_))));

    // 7. Out-of-bounds, duplicate, and unsorted tiles rejected.
    let mut oob_raw = vec![0u8; 1028];
    oob_raw[0..2].copy_from_slice(&0u16.to_le_bytes()); // ty = 0
    oob_raw[2..4].copy_from_slice(&2u16.to_le_bytes()); // tx = 2 (max is 1 for grid_size=64)
    assert!(matches!(decode_dsm(&build_raw(64, 1, &oob_raw)), Err(PackError::Corrupt(_))));

    let dup_raw = vec![0u8; 2 * 1028];
    // both tiles at (ty=0, tx=0)
    assert!(matches!(decode_dsm(&build_raw(64, 2, &dup_raw)), Err(PackError::Corrupt(_))));

    let mut unsorted_raw = vec![0u8; 2 * 1028];
    unsorted_raw[0..2].copy_from_slice(&1u16.to_le_bytes()); // tile 0: ty=1, tx=0
    unsorted_raw[2..4].copy_from_slice(&0u16.to_le_bytes());
    unsorted_raw[4..6].copy_from_slice(&0u16.to_le_bytes()); // tile 1: ty=0, tx=1
    unsorted_raw[6..8].copy_from_slice(&1u16.to_le_bytes());
    assert!(matches!(
        decode_dsm(&build_raw(64, 2, &unsorted_raw)),
        Err(PackError::Corrupt(_))
    ));
}

#[test]
fn legacy_manifest_without_dsm_bytes_and_provider_dsm_security() {
    use pr_assets::{
        encode_dsm, DirMapProvider, MapManifest, MapProvider, MemoryMapProvider, MAX_DSM_PACK_BYTES,
    };
    use pr_core::DsmGrid;
    use std::sync::mpsc::channel;

    // 1. Legacy v1 manifest without `dsm_bytes` still parses cleanly and omits `None` on re-serialize.
    let legacy_json = r#"{
        "version": 1,
        "maps": [
            { "id": "muttrah_city_2", "name": "Muttrah City 2", "size": 2048, "bytes": 123456 }
        ]
    }"#;
    let parsed = MapManifest::from_json(legacy_json).expect("legacy manifest");
    assert_eq!(parsed.maps[0].dsm_bytes, None);
    let reserialized = parsed.to_json_pretty().expect("serialize");
    assert!(!reserialized.contains("dsm_bytes"));

    // 2. MemoryMapProvider::load_dsm returns inserted DSM, Ok(None) when missing, Err on invalid ID.
    let dsm_a = encode_dsm(&DsmGrid::new(64, 1.0, 0.5, vec![]).unwrap()).unwrap();
    let mut mem = MemoryMapProvider::default();
    mem.insert_dsm("muttrah_city_2", dsm_a.clone());

    let (tx, rx) = channel();
    mem.load_dsm("muttrah_city_2", Box::new(move |r| { let _ = tx.send(r); }));
    assert_eq!(rx.recv().unwrap().unwrap(), Some(dsm_a.clone()));

    let (tx, rx) = channel();
    mem.load_dsm("adak", Box::new(move |r| { let _ = tx.send(r); }));
    assert_eq!(rx.recv().unwrap().unwrap(), None);

    for bad in ["../x", "a/b", "a\0b"] {
        let (tx, rx) = channel();
        mem.load_dsm(bad, Box::new(move |r| { let _ = tx.send(r); }));
        assert!(rx.recv().unwrap().is_err(), "expected Err for {bad:?}");
    }

    // 3. DirMapProvider::load_dsm traversal rejection, layered precedence, missing Ok(None), oversized Err.
    let base = std::env::temp_dir().join(format!("pr_dsm_base_{}", std::process::id()));
    let over = std::env::temp_dir().join(format!("pr_dsm_over_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let _ = std::fs::remove_dir_all(&over);
    std::fs::create_dir_all(&base).unwrap();
    std::fs::create_dir_all(&over).unwrap();

    let dsm_b = encode_dsm(&DsmGrid::new(128, 1.0, 0.5, vec![]).unwrap()).unwrap();
    std::fs::write(base.join("muttrah_city_2.prdsm"), &dsm_a).unwrap();
    std::fs::write(over.join("muttrah_city_2.prdsm"), &dsm_b).unwrap();
    std::fs::write(base.join("adak.prdsm"), &dsm_a).unwrap();

    // Create an oversized > MAX_DSM_PACK_BYTES sparse/regular file to test size rejection.
    let oversized_path = base.join("huge_map.prdsm");
    {
        let f = std::fs::File::create(&oversized_path).unwrap();
        f.set_len((MAX_DSM_PACK_BYTES + 1) as u64).unwrap();
    }

    let layered = DirMapProvider::from_dirs(vec![over.clone(), base.clone()]).expect("layered");

    // Traversal IDs must return Err (never Ok(None)).
    for bad in ["../x", "a/b", "a\0b"] {
        assert!(layered.read_dsm_sync(bad).is_err(), "sync {bad:?}");
        let (tx, rx) = channel();
        layered.load_dsm(bad, Box::new(move |r| { let _ = tx.send(r); }));
        assert!(rx.recv().unwrap().is_err(), "async {bad:?}");
    }

    // Layered override precedence: `over` wins over `base` for muttrah_city_2, `base` serves adak.
    assert_eq!(layered.read_dsm_sync("muttrah_city_2").unwrap(), Some(dsm_b.clone()));
    let (tx, rx) = channel();
    layered.load_dsm("muttrah_city_2", Box::new(move |r| { let _ = tx.send(r); }));
    assert_eq!(rx.recv().unwrap().unwrap(), Some(dsm_b));

    let (tx, rx) = channel();
    layered.load_dsm("adak", Box::new(move |r| { let _ = tx.send(r); }));
    assert_eq!(rx.recv().unwrap().unwrap(), Some(dsm_a));

    // Missing sidecar -> Ok(None).
    assert_eq!(layered.read_dsm_sync("gaza_2").unwrap(), None);
    let (tx, rx) = channel();
    layered.load_dsm("gaza_2", Box::new(move |r| { let _ = tx.send(r); }));
    assert_eq!(rx.recv().unwrap().unwrap(), None);

    // Oversized sidecar -> Err.
    assert!(layered.read_dsm_sync("huge_map").is_err());
    let (tx, rx) = channel();
    layered.load_dsm("huge_map", Box::new(move |r| { let _ = tx.send(r); }));
    assert!(rx.recv().unwrap().is_err());

    let _ = std::fs::remove_dir_all(&over);
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn roads_roundtrip_empty_and_dense_and_security_bounds() {
    use miniz_oxide::deflate::compress_to_vec;
    use pr_assets::{decode_roads, encode_roads, MAX_ROAD_PACK_BYTES, ROAD_MAGIC};
    use pr_core::{RoadClass, RoadGrid, RoadTile, MAX_ROAD_GRID, ROAD_TILE_CELLS, ROAD_TILE_DIM};

    let make_tile = |tx: u16, ty: u16, cells: &[(usize, usize, u8)]| -> RoadTile {
        let mut classes = Box::new([0u8; ROAD_TILE_CELLS]);
        for &(lx, ly, val) in cells {
            classes[ly * ROAD_TILE_DIM + lx] = val;
        }
        RoadTile { tx, ty, classes }
    };

    // 1. Multi-tile roundtrip with None / Dirt / Paved / Bridge values.
    let grid = RoadGrid::new(
        128,
        2.0,
        vec![
            make_tile(
                0,
                0,
                &[
                    (0, 0, RoadClass::None as u8),
                    (1, 2, RoadClass::Dirt as u8),
                    (31, 31, RoadClass::Paved as u8),
                ],
            ),
            make_tile(
                1,
                0,
                &[
                    (0, 0, RoadClass::Bridge as u8),
                    (10, 5, RoadClass::Dirt as u8),
                ],
            ),
            make_tile(
                2,
                1,
                &[
                    (4, 6, RoadClass::Paved as u8),
                    (7, 8, RoadClass::Bridge as u8),
                ],
            ),
            make_tile(
                3,
                3,
                &[(31, 31, RoadClass::Dirt as u8)],
            ),
        ],
    )
    .expect("valid road grid");

    let encoded = encode_roads(&grid).expect("encode roads");
    let decoded = decode_roads(&encoded).expect("decode roads");
    assert_eq!(decoded, grid);
    assert_eq!(decoded.grid_size(), 128);
    assert_eq!(decoded.cell_size_m(), 2.0);
    assert_eq!(decoded.tile_coords(), &[(0, 0), (0, 1), (1, 2), (3, 3)]);
    for idx in 0..grid.tile_count() {
        assert_eq!(decoded.tile_classes(idx), grid.tile_classes(idx));
    }
    assert_eq!(decoded.class_at(1.0, 1.0), RoadClass::None);
    assert_eq!(decoded.class_at(3.0, 5.0), RoadClass::Dirt);
    assert_eq!(decoded.class_at(63.0, 63.0), RoadClass::Paved);
    assert_eq!(decoded.class_at(65.0, 1.0), RoadClass::Bridge);
    assert_eq!(decoded.class_at(143.0, 81.0), RoadClass::Bridge);
    assert_eq!(decoded.class_at(255.0, 255.0), RoadClass::Dirt);

    // 2. tile_count == 0 with empty body AND with deflated empty payload.
    let empty = RoadGrid::new(2048, 2.0, Vec::new()).expect("empty road grid");
    let empty_bytes = encode_roads(&empty).expect("encode empty roads");
    assert_eq!(empty_bytes.len(), 20);
    assert_eq!(u32::from_le_bytes(empty_bytes[16..20].try_into().unwrap()), 0);
    assert_eq!(decode_roads(&empty_bytes).expect("decode empty roads"), empty);

    let deflated_zero = compress_to_vec(&[], 9);
    let mut empty_deflated = empty_bytes.clone();
    empty_deflated[16..20].copy_from_slice(&(deflated_zero.len() as u32).to_le_bytes());
    empty_deflated.extend_from_slice(&deflated_zero);
    assert_eq!(
        decode_roads(&empty_deflated).expect("decode deflated empty roads"),
        empty
    );

    // 3. Bad magic, > MAX_ROAD_PACK_BYTES, truncated header, truncated body, trailing bytes.
    assert!(matches!(
        decode_roads(b"NOTROAD\x01"),
        Err(PackError::NotAPack)
    ));
    assert!(matches!(
        decode_roads(b"PRDSM\x01\0\0rest"),
        Err(PackError::NotAPack)
    ));

    let mut huge = vec![0u8; MAX_ROAD_PACK_BYTES + 1];
    huge[..8].copy_from_slice(ROAD_MAGIC);
    assert!(matches!(decode_roads(&huge), Err(PackError::Corrupt(_))));

    for cut in [8, 12, 19] {
        assert!(
            matches!(decode_roads(&encoded[..cut]), Err(PackError::Truncated)),
            "expected Truncated at header cut {cut}"
        );
    }
    assert!(matches!(
        decode_roads(&encoded[..encoded.len() - 1]),
        Err(PackError::Truncated)
    ));

    let mut trailing = encoded.clone();
    trailing.push(0xFF);
    assert!(matches!(decode_roads(&trailing), Err(PackError::Corrupt(_))));

    // 4. Non-zero reserved byte [11] and non-zero flags [14..16].
    for reserved_val in [1u8, 0xFF] {
        let mut bad_reserved = encoded.clone();
        bad_reserved[11] = reserved_val;
        assert!(matches!(
            decode_roads(&bad_reserved),
            Err(PackError::Corrupt(_))
        ));
    }
    for flag_idx in [14usize, 15usize] {
        let mut bad_flags = encoded.clone();
        bad_flags[flag_idx] = 1;
        assert!(matches!(
            decode_roads(&bad_flags),
            Err(PackError::Corrupt(_))
        ));
    }

    // 5. Zero/oversize grid_size, zero cell_size_dm, tile_count == u16::MAX, tile_count > max_tiles.
    let mut zero_grid = encoded.clone();
    zero_grid[8..10].copy_from_slice(&0u16.to_le_bytes());
    assert!(matches!(decode_roads(&zero_grid), Err(PackError::Corrupt(_))));

    let mut big_grid = encoded.clone();
    big_grid[8..10].copy_from_slice(&(MAX_ROAD_GRID + 1).to_le_bytes());
    assert!(matches!(decode_roads(&big_grid), Err(PackError::Corrupt(_))));

    let mut zero_cell = encoded.clone();
    zero_cell[10] = 0;
    assert!(matches!(decode_roads(&zero_cell), Err(PackError::Corrupt(_))));

    let mut max_u16_tiles = empty_bytes.clone();
    max_u16_tiles[8..10].copy_from_slice(&MAX_ROAD_GRID.to_le_bytes());
    max_u16_tiles[12..14].copy_from_slice(&u16::MAX.to_le_bytes());
    assert!(matches!(
        decode_roads(&max_u16_tiles),
        Err(PackError::Corrupt(_))
    ));

    let mut over_max_tiles = empty_bytes.clone();
    over_max_tiles[8..10].copy_from_slice(&64u16.to_le_bytes()); // 2x2 = 4 max tiles
    over_max_tiles[12..14].copy_from_slice(&5u16.to_le_bytes());
    assert!(matches!(
        decode_roads(&over_max_tiles),
        Err(PackError::Corrupt(_))
    ));

    // Helper to build a raw `.prroad` with custom decompressed payload.
    let build_raw_roads = |grid_size: u16, tile_count: u16, raw_payload: &[u8]| {
        let comp = compress_to_vec(raw_payload, 9);
        let mut out = Vec::with_capacity(20 + comp.len());
        out.extend_from_slice(ROAD_MAGIC);
        out.extend_from_slice(&grid_size.to_le_bytes());
        out.push(20); // 2.0 m = 20 dm
        out.push(0);  // reserved = 0
        out.extend_from_slice(&tile_count.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes()); // flags = 0
        out.extend_from_slice(&(comp.len() as u32).to_le_bytes());
        out.extend_from_slice(&comp);
        out
    };

    let tile_bytes = 4 + ROAD_TILE_CELLS; // 1028 bytes per tile

    // 6. Deflate bomb (decompressed > expected), short deflate (decompressed < expected),
    // and non-empty decompressed body when tile_count == 0.
    let bomb_one_over = build_raw_roads(64, 1, &vec![0u8; tile_bytes + 1]);
    assert!(matches!(
        decode_roads(&bomb_one_over),
        Err(PackError::Corrupt(_))
    ));
    let bomb_multi = build_raw_roads(64, 1, &vec![0u8; tile_bytes * 4]);
    assert!(matches!(
        decode_roads(&bomb_multi),
        Err(PackError::Corrupt(_))
    ));

    let short_one_under = build_raw_roads(64, 1, &vec![0u8; tile_bytes - 1]);
    assert!(matches!(
        decode_roads(&short_one_under),
        Err(PackError::Corrupt(_))
    ));
    let short_small = build_raw_roads(64, 1, &[0u8; 500]);
    assert!(matches!(
        decode_roads(&short_small),
        Err(PackError::Corrupt(_))
    ));

    let non_empty_zero_tiles = build_raw_roads(64, 0, &[1, 2, 3]);
    assert!(matches!(
        decode_roads(&non_empty_zero_tiles),
        Err(PackError::Corrupt(_))
    ));

    let mut corrupt_deflate = empty_bytes.clone();
    corrupt_deflate[12..14].copy_from_slice(&1u16.to_le_bytes());
    corrupt_deflate[16..20].copy_from_slice(&3u32.to_le_bytes());
    corrupt_deflate.extend_from_slice(&[0xFF, 0xFF, 0xFF]);
    assert!(matches!(
        decode_roads(&corrupt_deflate),
        Err(PackError::Corrupt(_))
    ));

    // 7. OOB tile coords, duplicate tile coords, unsorted tile coords, cell class byte >= 4.
    let mut oob_tx = vec![0u8; tile_bytes];
    oob_tx[0..2].copy_from_slice(&0u16.to_le_bytes()); // ty = 0
    oob_tx[2..4].copy_from_slice(&2u16.to_le_bytes()); // tx = 2 (max is 1 for grid_size = 64)
    assert!(matches!(
        decode_roads(&build_raw_roads(64, 1, &oob_tx)),
        Err(PackError::Corrupt(_))
    ));

    let mut oob_ty = vec![0u8; tile_bytes];
    oob_ty[0..2].copy_from_slice(&2u16.to_le_bytes()); // ty = 2 (max is 1 for grid_size = 64)
    oob_ty[2..4].copy_from_slice(&0u16.to_le_bytes()); // tx = 0
    assert!(matches!(
        decode_roads(&build_raw_roads(64, 1, &oob_ty)),
        Err(PackError::Corrupt(_))
    ));

    let dup_raw = vec![0u8; 2 * tile_bytes]; // both tiles at (ty=0, tx=0)
    assert!(matches!(
        decode_roads(&build_raw_roads(64, 2, &dup_raw)),
        Err(PackError::Corrupt(_))
    ));

    let mut unsorted_ty = vec![0u8; 2 * tile_bytes];
    unsorted_ty[0..2].copy_from_slice(&1u16.to_le_bytes()); // tile 0: ty=1, tx=0
    unsorted_ty[2..4].copy_from_slice(&0u16.to_le_bytes());
    unsorted_ty[4..6].copy_from_slice(&0u16.to_le_bytes()); // tile 1: ty=0, tx=1
    unsorted_ty[6..8].copy_from_slice(&1u16.to_le_bytes());
    assert!(matches!(
        decode_roads(&build_raw_roads(64, 2, &unsorted_ty)),
        Err(PackError::Corrupt(_))
    ));

    let mut unsorted_tx = vec![0u8; 2 * tile_bytes];
    unsorted_tx[0..2].copy_from_slice(&0u16.to_le_bytes()); // tile 0: ty=0, tx=1
    unsorted_tx[2..4].copy_from_slice(&1u16.to_le_bytes());
    unsorted_tx[4..6].copy_from_slice(&0u16.to_le_bytes()); // tile 1: ty=0, tx=0
    unsorted_tx[6..8].copy_from_slice(&0u16.to_le_bytes());
    assert!(matches!(
        decode_roads(&build_raw_roads(64, 2, &unsorted_tx)),
        Err(PackError::Corrupt(_))
    ));

    for bad_class in [4u8, 255u8] {
        let mut bad_class_raw = vec![0u8; tile_bytes];
        // bytes [0..4] are (ty=0, tx=0), bytes [4..] are tile cells
        bad_class_raw[4 + 17] = bad_class;
        assert!(
            matches!(
                decode_roads(&build_raw_roads(64, 1, &bad_class_raw)),
                Err(PackError::Corrupt(_))
            ),
            "expected Corrupt for road class byte {bad_class}"
        );
    }
}

#[test]
fn legacy_manifest_without_roads_bytes_and_provider_roads_security() {
    use pr_assets::{
        encode_roads, DirMapProvider, MapManifest, MapProvider, MemoryMapProvider, PackCallback,
        MAX_ROAD_PACK_BYTES,
    };
    use pr_core::RoadGrid;
    use std::sync::mpsc::channel;

    // 1. Legacy v1 manifest without `roads_bytes` parses cleanly to `None` and omits on re-serialize.
    let legacy_json = r#"{
        "version": 1,
        "maps": [
            { "id": "muttrah_city_2", "name": "Muttrah City 2", "size": 2048, "bytes": 123456 }
        ]
    }"#;
    let parsed = MapManifest::from_json(legacy_json).expect("legacy manifest");
    assert_eq!(parsed.maps[0].roads_bytes, None);
    let reserialized = parsed.to_json_pretty().expect("serialize");
    assert!(!reserialized.contains("roads_bytes"));

    // 2. `roads_bytes: Some(0)` and positive `roads_bytes` roundtrip cleanly in manifest JSON.
    // (Note: `FetchMapProvider` is `#[cfg(target_arch = "wasm32")]`, where `from_manifest_url`
    // filters `roads_bytes` with `b > 0 && b <= MAX_ROAD_PACK_BYTES as u64`.)
    let zero_roads_json = r#"{
        "version": 1,
        "maps": [
            { "id": "adak", "name": "Adak", "size": 4096, "bytes": 123456, "roads_bytes": 0 },
            { "id": "muttrah_city_2", "name": "Muttrah City 2", "size": 2048, "bytes": 123456, "roads_bytes": 4096 }
        ]
    }"#;
    let parsed_zero = MapManifest::from_json(zero_roads_json).expect("roads_bytes zero manifest");
    assert_eq!(parsed_zero.maps[0].roads_bytes, Some(0));
    assert_eq!(parsed_zero.maps[1].roads_bytes, Some(4096));
    let zero_reserialized = parsed_zero.to_json_pretty().expect("serialize zero roads_bytes");
    assert!(zero_reserialized.contains("\"roads_bytes\": 0"));
    assert_eq!(
        MapManifest::from_json(&zero_reserialized).expect("re-parse"),
        parsed_zero
    );

    // 3. Default `MapProvider::load_roads` rejects traversal IDs with Err and returns Ok(None) otherwise.
    struct DefaultRoadsProvider;
    impl MapProvider for DefaultRoadsProvider {
        fn list_maps(&self) -> Vec<String> {
            Vec::new()
        }
        fn load_pack(&self, _name: &str, on_done: PackCallback) {
            on_done(Err("unused".into()));
        }
        fn describe(&self) -> String {
            "default-stub".into()
        }
    }

    let default_provider = DefaultRoadsProvider;
    let (tx, rx) = channel();
    default_provider.load_roads("adak", Box::new(move |r| { let _ = tx.send(r); }));
    assert_eq!(rx.recv().unwrap().unwrap(), None);
    for bad in ["../x", "a/b", "a\0b"] {
        let (tx, rx) = channel();
        default_provider.load_roads(bad, Box::new(move |r| { let _ = tx.send(r); }));
        assert!(rx.recv().unwrap().is_err(), "default provider expected Err for {bad:?}");
    }

    // 4. MemoryMapProvider::load_roads returns inserted pack, Ok(None) when missing,
    // Err on invalid ID, and Err when payload exceeds MAX_ROAD_PACK_BYTES.
    let road_a = encode_roads(&RoadGrid::new(64, 2.0, Vec::new()).unwrap()).unwrap();
    let mut mem = MemoryMapProvider::default();
    mem.insert_roads("muttrah_city_2", road_a.clone());
    mem.insert_roads("../x", road_a.clone());
    mem.insert_roads("huge_map", vec![0u8; MAX_ROAD_PACK_BYTES + 1]);

    let (tx, rx) = channel();
    mem.load_roads("muttrah_city_2", Box::new(move |r| { let _ = tx.send(r); }));
    assert_eq!(rx.recv().unwrap().unwrap(), Some(road_a.clone()));

    let (tx, rx) = channel();
    mem.load_roads("adak", Box::new(move |r| { let _ = tx.send(r); }));
    assert_eq!(rx.recv().unwrap().unwrap(), None);

    for bad in ["../x", "a/b", "a\0b"] {
        let (tx, rx) = channel();
        mem.load_roads(bad, Box::new(move |r| { let _ = tx.send(r); }));
        assert!(rx.recv().unwrap().is_err(), "memory provider expected Err for {bad:?}");
    }

    let (tx, rx) = channel();
    mem.load_roads("huge_map", Box::new(move |r| { let _ = tx.send(r); }));
    assert!(rx.recv().unwrap().is_err(), "memory provider must reject > MAX_ROAD_PACK_BYTES");

    // 5. DirMapProvider::load_roads traversal rejection, layered precedence, missing Ok(None), oversized Err.
    let base = std::env::temp_dir().join(format!("pr_roads_base_{}", std::process::id()));
    let over = std::env::temp_dir().join(format!("pr_roads_over_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let _ = std::fs::remove_dir_all(&over);
    std::fs::create_dir_all(&base).unwrap();
    std::fs::create_dir_all(&over).unwrap();

    let road_b = encode_roads(&RoadGrid::new(128, 2.0, Vec::new()).unwrap()).unwrap();
    std::fs::write(base.join("muttrah_city_2.prroad"), &road_a).unwrap();
    std::fs::write(over.join("muttrah_city_2.prroad"), &road_b).unwrap();
    std::fs::write(base.join("adak.prroad"), &road_a).unwrap();

    let oversized_path = base.join("huge_map.prroad");
    {
        let f = std::fs::File::create(&oversized_path).unwrap();
        f.set_len((MAX_ROAD_PACK_BYTES + 1) as u64).unwrap();
    }

    let layered = DirMapProvider::from_dirs(vec![over.clone(), base.clone()]).expect("layered");

    for bad in ["../x", "a/b", "a\0b"] {
        assert!(layered.read_roads_sync(bad).is_err(), "sync {bad:?}");
        let (tx, rx) = channel();
        layered.load_roads(bad, Box::new(move |r| { let _ = tx.send(r); }));
        assert!(rx.recv().unwrap().is_err(), "async {bad:?}");
    }

    // Layered override precedence: `over` wins over `base` for muttrah_city_2, `base` serves adak.
    assert_eq!(layered.read_roads_sync("muttrah_city_2").unwrap(), Some(road_b.clone()));
    let (tx, rx) = channel();
    layered.load_roads("muttrah_city_2", Box::new(move |r| { let _ = tx.send(r); }));
    assert_eq!(rx.recv().unwrap().unwrap(), Some(road_b));

    let (tx, rx) = channel();
    layered.load_roads("adak", Box::new(move |r| { let _ = tx.send(r); }));
    assert_eq!(rx.recv().unwrap().unwrap(), Some(road_a));

    // Missing sidecar -> Ok(None).
    assert_eq!(layered.read_roads_sync("gaza_2").unwrap(), None);
    let (tx, rx) = channel();
    layered.load_roads("gaza_2", Box::new(move |r| { let _ = tx.send(r); }));
    assert_eq!(rx.recv().unwrap().unwrap(), None);

    // Oversized sidecar -> Err.
    assert!(layered.read_roads_sync("huge_map").is_err());
    let (tx, rx) = channel();
    layered.load_roads("huge_map", Box::new(move |r| { let _ = tx.send(r); }));
    assert!(rx.recv().unwrap().is_err());

    let _ = std::fs::remove_dir_all(&over);
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn dod_muttrah_gpm_cq_64_golden() {
    use pr_assets::load_default_dod_catalog;
    use pr_core::{DodTeam, MoversConfig};

    let catalog = load_default_dod_catalog().expect("bundled dod catalog");
    let layer = catalog
        .layer("muttrah_city_2", Some("gpm_cq/64"))
        .expect("muttrah_city_2 gpm_cq/64");

    assert_eq!(layer.team1.as_deref(), Some("mec"));
    assert_eq!(layer.team2.as_deref(), Some("us"));

    let mut cp_names: Vec<&str> = layer.control_points.iter().map(|c| c.name.as_str()).collect();
    cp_names.sort_unstable();
    assert_eq!(
        cp_names,
        vec![
            "carrier",
            "docks",
            "mecmain",
            "northcity",
            "southcity",
            "westcitycenter"
        ]
    );

    // 20 human carrier spawns on Team 2 (AI-only spawns excluded).
    let carrier_human: u32 = layer
        .spawns
        .iter()
        .filter(|s| s.team == DodTeam::Team2 && s.cp == 500)
        .map(|s| u32::from(s.n))
        .sum();
    assert_eq!(carrier_human, 20);

    // Neutral docks (cp = 501) contributes zero t = 0 spawns or transports.
    assert!(!layer.spawns.iter().any(|s| s.cp == 501));
    assert!(!layer.transports.iter().any(|t| t.cp == 501));

    // Team 2 (US carrier): 5 transport helis and 2 boats are now modelled;
    // 1 attack heli remains unmodelled.
    let (helis_t2, boats_t2) = layer.unmodelled_counts(DodTeam::Team2);
    assert_eq!(helis_t2, 1);
    assert_eq!(boats_t2, 0);

    let t2_helis = layer
        .transports
        .iter()
        .filter(|t| t.team == DodTeam::Team2 && t.kind == pr_core::MoverKind::Heli)
        .count();
    let t2_boats = layer
        .transports
        .iter()
        .filter(|t| t.team == DodTeam::Team2 && t.kind == pr_core::MoverKind::Boat)
        .count();
    let t2_amphib = layer
        .transports
        .iter()
        .filter(|t| t.team == DodTeam::Team2 && t.amphibious)
        .count();
    assert_eq!(t2_helis, 5);
    assert_eq!(t2_boats, 2);
    assert!(t2_amphib >= 1);

    // opening_sources produces Team 1 ground sources and excludes neutral docks.
    let movers = MoversConfig::load_default().expect("movers config");
    let t1_sources = layer.opening_sources(DodTeam::Team1, 2048.0, &movers, 900.0);
    assert!(!t1_sources.is_empty());
}

#[test]
fn dod_backward_compat_old_schema_json_decodes() {
    use miniz_oxide::deflate::compress_to_vec;
    use pr_assets::decode_dod_catalog;
    use pr_core::{DodCatalog, MortarStatus};

    // Pre-Phase-C DodCatalog JSON lacking `spawns`, `control_points`,
    // `transports`, `unmodelled_helis`, and `unmodelled_boats`.
    let old_json = r#"{
        "game_version": "1.9.0.1",
        "maps": {
            "muttrah_city_2": [
                {
                    "id": "gpm_cq/64",
                    "label": "AAS 64 (Std)",
                    "team1": "mec",
                    "team2": "usmc",
                    "zones": [{"t": "2", "p": [[-500.0, 400.0], [-400.0, 400.0], [-450.0, 500.0]]}],
                    "emplacements": [],
                    "assets": {"mortars": "available"}
                }
            ]
        }
    }"#;

    let from_json: DodCatalog = serde_json::from_str(old_json).expect("old schema json decodes");
    let mut blob = b"PRDOD\x01\0\0".to_vec();
    blob.extend_from_slice(&compress_to_vec(old_json.as_bytes(), 9));
    let from_blob = decode_dod_catalog(&blob).expect("old schema PRDOD blob decodes");
    assert_eq!(from_json, from_blob);

    let layer = from_blob.layer("muttrah_city_2", Some("gpm_cq/64")).expect("layer");
    assert_eq!(layer.assets.mortars, MortarStatus::Available);
    assert!(layer.spawns.is_empty());
    assert!(layer.control_points.is_empty());
    assert!(layer.transports.is_empty());
    assert_eq!(layer.unmodelled_helis, [0, 0]);
    assert_eq!(layer.unmodelled_boats, [0, 0]);
}

#[test]
fn dod_forward_compat_new_schema_json_decodes_into_old_struct() {
    use miniz_oxide::inflate::decompress_to_vec_with_limit;
    use pr_assets::encode_dod_catalog;
    use pr_core::{
        DodCatalog, DodLayer, DodTeam, LayerAssets, LayerControlPoint, LayerSpawnCluster,
        LayerTransportSpawn, MoverKind, SpawnKind,
    };
    use serde::Deserialize;
    use std::collections::BTreeMap;

    #[derive(Debug, Deserialize, PartialEq)]
    struct LegacyDodLayer {
        id: String,
        label: String,
        #[serde(default)]
        team1: Option<String>,
        #[serde(default)]
        team2: Option<String>,
        #[serde(default)]
        zones: Vec<pr_core::DodZone>,
        #[serde(default)]
        emplacements: Vec<pr_core::LayerEmplacement>,
        #[serde(default)]
        assets: LayerAssets,
    }

    #[derive(Debug, Deserialize, PartialEq)]
    struct LegacyDodCatalog {
        game_version: String,
        maps: BTreeMap<String, Vec<LegacyDodLayer>>,
    }

    let mut maps = BTreeMap::new();
    maps.insert(
        "muttrah_city_2".to_owned(),
        vec![DodLayer {
            id: "gpm_cq/64".to_owned(),
            label: "AAS 64 (Std)".to_owned(),
            team1: Some("mec".to_owned()),
            team2: Some("usmc".to_owned()),
            zones: Vec::new(),
            emplacements: Vec::new(),
            assets: LayerAssets::default(),
            spawns: vec![LayerSpawnCluster {
                team: DodTeam::Team2,
                cp: 1,
                group: 1,
                n: 12,
                bf2_x: -600.0,
                bf2_z: 300.0,
                radius_m: 15.0,
                kind: SpawnKind::MainBase,
            }],
            control_points: vec![LayerControlPoint {
                id: 1,
                name: "usmc_main".to_owned(),
                team: Some(DodTeam::Team2),
                bf2_x: -600.0,
                bf2_z: 300.0,
                sgid: 1,
                fixed: true,
            }],
            transports: vec![LayerTransportSpawn {
                template: "us_trk_logistics".to_owned(),
                kind: MoverKind::Truck,
                team: DodTeam::Team2,
                bf2_x: -580.0,
                bf2_z: 310.0,
                yaw_deg: 90.0,
                seats: 12,
                cp: 1,
                delay_s: 0,
                once: false,
                amphibious: false,
            }],
            unmodelled_helis: [1, 2],
            unmodelled_boats: [0, 3],
        }],
    );

    let catalog = DodCatalog {
        game_version: "1.9.0.1".to_owned(),
        maps,
    };
    let blob = encode_dod_catalog(&catalog).expect("encode new schema catalog");
    let inflated = decompress_to_vec_with_limit(&blob[8..], 4 * 1024 * 1024).expect("inflate");
    let legacy: LegacyDodCatalog =
        serde_json::from_slice(&inflated).expect("old struct ignores new phase-c fields");

    assert_eq!(legacy.game_version, "1.9.0.1");
    let layers = legacy.maps.get("muttrah_city_2").expect("muttrah layer");
    assert_eq!(layers.len(), 1);
    assert_eq!(layers[0].id, "gpm_cq/64");
    assert_eq!(layers[0].team1.as_deref(), Some("mec"));
    assert_eq!(layers[0].team2.as_deref(), Some("usmc"));
}

#[test]
fn dod_codec_rejects_bad_magic_oversized_and_inflate_bomb() {
    use miniz_oxide::deflate::compress_to_vec;
    use pr_assets::{decode_dod_catalog, MAX_DOD_PACK_BYTES};

    // Bad magic / short input -> NotAPack.
    assert!(matches!(decode_dod_catalog(b""), Err(PackError::NotAPack)));
    assert!(matches!(
        decode_dod_catalog(b"PRDOD\x02\0\0abc"),
        Err(PackError::NotAPack)
    ));
    assert!(matches!(
        decode_dod_catalog(b"NOT_DOD_PACK"),
        Err(PackError::NotAPack)
    ));

    // Oversized input (> MAX_DOD_PACK_BYTES) -> Corrupt even before magic check.
    let oversized_garbage = vec![0u8; MAX_DOD_PACK_BYTES + 1];
    assert!(matches!(
        decode_dod_catalog(&oversized_garbage),
        Err(PackError::Corrupt(_))
    ));
    let mut oversized_with_magic = vec![0u8; MAX_DOD_PACK_BYTES + 1];
    oversized_with_magic[..8].copy_from_slice(b"PRDOD\x01\0\0");
    assert!(matches!(
        decode_dod_catalog(&oversized_with_magic),
        Err(PackError::Corrupt(_))
    ));

    // Inflate bomb: small compressed payload expanding past MAX_JSON_BYTES (4 MiB) -> Corrupt.
    let bomb_raw = vec![b' '; 4 * 1024 * 1024 + 1024];
    let bomb_deflated = compress_to_vec(&bomb_raw, 9);
    assert!(bomb_deflated.len() + 8 <= MAX_DOD_PACK_BYTES);
    let mut bomb = Vec::with_capacity(8 + bomb_deflated.len());
    bomb.extend_from_slice(b"PRDOD\x01\0\0");
    bomb.extend_from_slice(&bomb_deflated);
    assert!(matches!(
        decode_dod_catalog(&bomb),
        Err(PackError::Corrupt(_))
    ));
}

#[test]
fn dod_encode_rejects_json_over_max_bytes() {
    use pr_assets::encode_dod_catalog;
    use pr_core::{DodCatalog, DodLayer, LayerAssets};
    use std::collections::BTreeMap;

    let mut maps = BTreeMap::new();
    maps.insert(
        "huge_map".to_owned(),
        vec![DodLayer {
            id: "gpm_cq/64".to_owned(),
            label: "x".repeat(4 * 1024 * 1024 + 1),
            team1: None,
            team2: None,
            zones: Vec::new(),
            emplacements: Vec::new(),
            assets: LayerAssets::default(),
            spawns: Vec::new(),
            control_points: Vec::new(),
            transports: Vec::new(),
            unmodelled_helis: [0, 0],
            unmodelled_boats: [0, 0],
        }],
    );
    let catalog = DodCatalog {
        game_version: "1.9.0.1".to_owned(),
        maps,
    };

    assert!(matches!(
        encode_dod_catalog(&catalog),
        Err(PackError::Corrupt(_))
    ));
}
