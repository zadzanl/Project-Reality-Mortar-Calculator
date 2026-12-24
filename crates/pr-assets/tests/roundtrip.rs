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
    let bytes = pack.encode();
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
    let bytes = pack.encode();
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
    assert_eq!(MapPack::decode(&pack.encode()).unwrap(), pack);
}

#[test]
fn junk_and_cut_off_files_are_errors() {
    assert!(matches!(MapPack::decode(b"PNG something"), Err(PackError::NotAPack)));
    let bytes = sample(33).encode();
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

    let bytes = sample(17).encode();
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
        },
        MapManifestEntry {
            id: "al_basrah_2".into(),
            name: "Al Basrah 2".into(),
            size: 2048,
            bytes: 987_654,
        },
    ]);
    assert_eq!(manifest.map_ids(), vec!["al_basrah_2", "muttrah_city_2"]);
    let json = manifest.to_json_pretty().unwrap();
    assert_eq!(MapManifest::from_json(&json).unwrap(), manifest);
    assert!(MapManifest::from_json(r#"{"version": 99, "maps": []}"#).is_err());
}
