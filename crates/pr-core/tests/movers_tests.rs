//! Unit and validation tests for `data/movers.toml` and `pr_core::movers`.

use pr_core::movers::{
    HeliArchitecture, HeliCatalog, HeliCatalogError, HeliProfile, MoverDomain, MoverKind,
    MoversConfig, MoversError, HELI_PILOT_ENTRY_S,
};

const DEFAULT_TOML: &str = include_str!("../../../data/movers.toml");

fn default_cfg() -> MoversConfig {
    MoversConfig::load_default().expect("data/movers.toml should parse and validate")
}

fn assert_valid_provenance_prefix(kind: MoverKind, field: &str, tag: &str) {
    let valid_prefix = tag.starts_with("published:")
        || tag.starts_with("extracted:")
        || tag.starts_with("assumed");
    assert!(
        valid_prefix,
        "mover '{}' field '{field}' has unexpected provenance tag: {tag:?}",
        kind.as_str()
    );
}

#[test]
fn load_default_covers_all_nine_kinds_and_provenance_prefixes() {
    let cfg = default_cfg();
    assert_eq!(cfg.version, 1);
    assert_eq!(MoverKind::COUNT, 9);
    assert_eq!(MoverKind::GROUND.len(), 7);
    assert_eq!(cfg.movers.len(), MoverKind::ALL.len());

    for kind in MoverKind::ALL {
        let profile = cfg
            .by_kind(kind)
            .unwrap_or_else(|| panic!("missing profile for {}", kind.as_str()));
        assert!(!profile.label.trim().is_empty());

        match kind.domain() {
            MoverDomain::Land => {
                for (field, tag) in [
                    ("road_paved_mps", profile.sources.road_paved_mps.as_str()),
                    ("road_dirt_mps", profile.sources.road_dirt_mps.as_str()),
                    ("offroad_mps", profile.sources.offroad_mps.as_str()),
                    ("max_grade_deg", profile.sources.max_grade_deg.as_str()),
                    ("grade_k", profile.sources.grade_k.as_str()),
                    ("min_width_m", profile.sources.min_width_m.as_str()),
                    (
                        "boarding_delay_s",
                        profile.sources.boarding_delay_s.as_str(),
                    ),
                ] {
                    assert_valid_provenance_prefix(kind, field, tag);
                }
                if profile.water_mps > 0.0 {
                    for (field, tag) in [
                        ("water_mps", profile.sources.water_mps.as_str()),
                        ("min_depth_m", profile.sources.min_depth_m.as_str()),
                        (
                            "min_bridge_clearance_m",
                            profile.sources.min_bridge_clearance_m.as_str(),
                        ),
                    ] {
                        assert_valid_provenance_prefix(kind, field, tag);
                    }
                }
            }
            MoverDomain::Sea => {
                for (field, tag) in [
                    ("water_mps", profile.sources.water_mps.as_str()),
                    ("min_width_m", profile.sources.min_width_m.as_str()),
                    (
                        "boarding_delay_s",
                        profile.sources.boarding_delay_s.as_str(),
                    ),
                    ("disembark_s", profile.sources.disembark_s.as_str()),
                    ("min_depth_m", profile.sources.min_depth_m.as_str()),
                    (
                        "min_bridge_clearance_m",
                        profile.sources.min_bridge_clearance_m.as_str(),
                    ),
                ] {
                    assert_valid_provenance_prefix(kind, field, tag);
                }
            }
            MoverDomain::Air => {
                for (field, tag) in [
                    ("air_mps", profile.sources.air_mps.as_str()),
                    (
                        "boarding_delay_s",
                        profile.sources.boarding_delay_s.as_str(),
                    ),
                    ("disembark_s", profile.sources.disembark_s.as_str()),
                    ("lz_radius_m", profile.sources.lz_radius_m.as_str()),
                    (
                        "lz_max_grade_deg",
                        profile.sources.lz_max_grade_deg.as_str(),
                    ),
                ] {
                    assert_valid_provenance_prefix(kind, field, tag);
                }
            }
        }
    }
}

#[test]
fn mover_kind_index_roundtrip_and_bounds() {
    assert_eq!(MoverKind::COUNT, 9);
    assert_eq!(MoverKind::ALL.len(), 9);
    assert_eq!(MoverKind::GROUND.len(), 7);
    for (expected_idx, kind) in MoverKind::ALL.into_iter().enumerate() {
        assert_eq!(kind.index(), expected_idx);
        assert_eq!(MoverKind::from_index(expected_idx as u8), Some(kind));
    }
    assert_eq!(MoverKind::from_index(7), Some(MoverKind::Boat));
    assert_eq!(MoverKind::from_index(8), Some(MoverKind::Heli));
    assert_eq!(MoverKind::from_index(9), None);
    assert_eq!(MoverKind::from_index(u8::MAX), None);

    for kind in MoverKind::GROUND {
        assert_eq!(kind.domain(), MoverDomain::Land);
    }
    assert_eq!(MoverKind::Boat.domain(), MoverDomain::Sea);
    assert_eq!(MoverKind::Heli.domain(), MoverDomain::Air);
}

#[test]
fn class_ordering_and_surface_monotonicity() {
    let cfg = default_cfg();
    let bike = cfg.by_kind(MoverKind::Bike).unwrap();
    let jeep = cfg.by_kind(MoverKind::Jeep).unwrap();
    let apc_wheeled = cfg.by_kind(MoverKind::ApcWheeled).unwrap();
    let truck = cfg.by_kind(MoverKind::Truck).unwrap();

    assert!(bike.road_paved_mps >= jeep.road_paved_mps);
    assert!(jeep.road_paved_mps >= apc_wheeled.road_paved_mps);
    assert!(apc_wheeled.road_paved_mps >= truck.road_paved_mps);

    for kind in MoverKind::GROUND {
        let profile = cfg.by_kind(kind).unwrap();
        assert!(
            profile.road_paved_mps >= profile.road_dirt_mps,
            "{}: paved must be >= dirt",
            profile.id.as_str()
        );
        assert!(
            profile.road_dirt_mps >= profile.offroad_mps,
            "{}: dirt must be >= offroad",
            profile.id.as_str()
        );
    }
}

#[test]
fn missing_or_blank_provenance_source_fails() {
    let mut missing = default_cfg();
    missing.movers[0].sources.offroad_mps.clear();
    assert_eq!(
        missing.validate(),
        Err(MoversError::MissingSource {
            id: missing.movers[0].id,
            field: "offroad_mps",
        })
    );

    let mut whitespace = default_cfg();
    whitespace.movers[2].sources.grade_k = "   \t  ".to_owned();
    assert_eq!(
        whitespace.validate(),
        Err(MoversError::MissingSource {
            id: whitespace.movers[2].id,
            field: "grade_k",
        })
    );

    let omitted_line = "offroad_mps = \"published:";
    let without_offroad: String = DEFAULT_TOML
        .lines()
        .filter(|line| !line.trim_start().starts_with(omitted_line))
        .collect::<Vec<_>>()
        .join("\n");
    assert_ne!(without_offroad, DEFAULT_TOML);
    assert!(matches!(
        MoversConfig::from_toml_str(&without_offroad),
        Err(MoversError::MissingSource {
            field: "offroad_mps",
            ..
        })
    ));
}

#[test]
fn empty_label_fails() {
    let mut cfg = default_cfg();
    cfg.movers[0].label = "   ".to_owned();
    assert_eq!(
        cfg.validate(),
        Err(MoversError::EmptyLabel {
            id: cfg.movers[0].id
        })
    );
}

#[test]
fn invalid_speeds_fail() {
    for bad in [0.0, -1.0, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        for field in ["road_paved_mps", "road_dirt_mps", "offroad_mps"] {
            let mut cfg = default_cfg();
            let m = &mut cfg.movers[1];
            match field {
                "road_paved_mps" => m.road_paved_mps = bad,
                "road_dirt_mps" => m.road_dirt_mps = bad,
                "offroad_mps" => m.offroad_mps = bad,
                _ => unreachable!(),
            }
            assert!(
                matches!(cfg.validate(), Err(MoversError::InvalidSpeed { field: f, .. }) if f == field),
                "expected InvalidSpeed for {field}={bad}"
            );
        }
    }
}

#[test]
fn invalid_max_grade_deg_fails() {
    for bad in [0.0, 90.0, 95.0, -5.0, f64::NAN, f64::INFINITY] {
        let mut cfg = default_cfg();
        cfg.movers[0].max_grade_deg = bad;
        assert!(
            matches!(cfg.validate(), Err(MoversError::InvalidMaxGradeDeg { .. })),
            "expected InvalidMaxGradeDeg for {bad}"
        );
    }
}

#[test]
fn invalid_grade_k_and_boarding_delay_fail() {
    for bad in [-0.01, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        let mut cfg = default_cfg();
        cfg.movers[2].grade_k = bad;
        assert!(
            matches!(cfg.validate(), Err(MoversError::InvalidGradeK { .. })),
            "expected InvalidGradeK for {bad}"
        );

        let mut cfg = default_cfg();
        cfg.movers[2].boarding_delay_s = bad;
        assert!(
            matches!(
                cfg.validate(),
                Err(MoversError::InvalidBoardingDelayS { .. })
            ),
            "expected InvalidBoardingDelayS for {bad}"
        );
    }
}

#[test]
fn min_width_bounds_enforced_with_inclusive_upper_limit() {
    let mut at_limit = default_cfg();
    at_limit.movers[6].min_width_m = 8.0;
    assert!(at_limit.validate().is_ok());

    for bad in [0.0, -1.0, 8.01, f64::NAN, f64::INFINITY] {
        let mut cfg = default_cfg();
        cfg.movers[6].min_width_m = bad;
        assert!(
            matches!(cfg.validate(), Err(MoversError::InvalidMinWidthM { .. })),
            "expected InvalidMinWidthM for {bad}"
        );
    }
}

#[test]
fn duplicate_and_missing_mover_kinds_fail() {
    let mut dup = default_cfg();
    let cloned = dup.movers[0].clone();
    dup.movers.push(cloned);
    assert_eq!(
        dup.validate(),
        Err(MoversError::DuplicateMover {
            id: dup.movers[0].id
        })
    );

    let mut missing = default_cfg();
    let removed = missing.movers.pop().expect("non-empty movers");
    assert_eq!(
        missing.validate(),
        Err(MoversError::MissingMover { id: removed.id })
    );
}

#[test]
fn foot_grade_factor_normalized_tobler_behavior() {
    let cfg = default_cfg();
    let foot = cfg.by_kind(MoverKind::Foot).unwrap();

    assert!((foot.grade_factor(0.0) - 1.0).abs() < 1e-12);

    let peak_expected = 0.175_f64.exp();
    let peak = foot.grade_factor(-0.05);
    assert!(
        (peak - peak_expected).abs() < 1e-12,
        "expected {peak_expected}, got {peak}"
    );
    assert!(peak > foot.grade_factor(-0.06));
    assert!(peak > foot.grade_factor(-0.04));

    let max_slope = foot.max_grade_deg.to_radians().tan();
    assert!((foot.grade_factor(max_slope + 1e-4) - 0.0).abs() < 1e-12);
    assert!((foot.grade_factor(-max_slope - 1e-4) - 0.0).abs() < 1e-12);
    for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        assert!((foot.grade_factor(bad) - 0.0).abs() < 1e-12);
    }
}

#[test]
fn vehicle_grade_factor_sweep_is_finite_bounded_and_pole_free() {
    let cfg = default_cfg();
    let samples = 240usize;

    for kind in MoverKind::GROUND {
        if kind == MoverKind::Foot {
            continue;
        }
        let profile = cfg.by_kind(kind).unwrap();
        let max_slope = profile.max_grade_deg.to_radians().tan();
        assert!((profile.grade_factor(0.0) - 1.0).abs() < 1e-12);

        for i in 0..=samples {
            let frac = -1.0 + 2.0 * (i as f64) / (samples as f64);
            let slope = frac * max_slope;
            let f = profile.grade_factor(slope);
            assert!(
                f.is_finite() && (0.2..=1.0).contains(&f),
                "{} slope={slope} produced invalid factor {f}",
                profile.id.as_str()
            );
        }

        // Explicitly probe the uphill hyperbolic pole -1.0 / grade_k when in range.
        if profile.grade_k > 0.0 {
            let pole = -1.0 / profile.grade_k;
            if pole.abs() <= max_slope {
                let f = profile.grade_factor(pole);
                assert!(
                    f.is_finite() && (0.2..=1.0).contains(&f),
                    "{} hit pole at {pole}: {f}",
                    profile.id.as_str()
                );
            }
        }

        // Outside max_grade_deg and non-finite slopes return 0.0.
        assert!((profile.grade_factor(max_slope + 1e-4) - 0.0).abs() < 1e-12);
        assert!((profile.grade_factor(-max_slope - 1e-4) - 0.0).abs() < 1e-12);
        for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert!((profile.grade_factor(bad) - 0.0).abs() < 1e-12);
        }
    }

    for non_land in [MoverKind::Boat, MoverKind::Heli] {
        let profile = cfg.by_kind(non_land).unwrap();
        assert_eq!(profile.grade_factor(0.0), 0.0);
        assert_eq!(profile.grade_factor(0.1), 0.0);
    }

    // Explicit max_grade_deg <= 12.0 returns 1.0 on downhill slopes inside the limit.
    let mut gentle = cfg.by_kind(MoverKind::Jeep).unwrap().clone();
    gentle.max_grade_deg = 10.0;
    let max_gentle = gentle.max_grade_deg.to_radians().tan();
    assert!((gentle.grade_factor(-0.5 * max_gentle) - 1.0).abs() < 1e-12);
    assert!((gentle.grade_factor(-max_gentle) - 1.0).abs() < 1e-12);
}

#[test]
fn bad_toml_syntax_returns_parse_error() {
    assert!(matches!(
        MoversConfig::from_toml_str("[[mover\nid = "),
        Err(MoversError::Parse(_))
    ));
}

fn mutate_mover(
    base: &MoversConfig,
    kind: MoverKind,
    f: impl FnOnce(&mut pr_core::movers::MoverProfile),
) -> MoversConfig {
    let mut cfg = base.clone();
    let profile = cfg
        .movers
        .iter_mut()
        .find(|m| m.id == kind)
        .expect("mover exists");
    f(profile);
    cfg
}

#[test]
fn boat_sea_domain_validation_and_provenance() {
    let base = default_cfg();

    for bad in [0.0, -1.0, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        let cfg = mutate_mover(&base, MoverKind::Boat, |m| m.water_mps = bad);
        assert!(
            matches!(
                cfg.validate(),
                Err(MoversError::InvalidSpeed {
                    id: MoverKind::Boat,
                    field: "water_mps",
                    ..
                })
            ),
            "expected InvalidSpeed for boat.water_mps={bad}"
        );

        let cfg = mutate_mover(&base, MoverKind::Boat, |m| m.min_width_m = bad);
        assert!(
            matches!(
                cfg.validate(),
                Err(MoversError::InvalidField {
                    id: MoverKind::Boat,
                    field: "min_width_m",
                    ..
                })
            ),
            "expected InvalidField for boat.min_width_m={bad}"
        );
    }

    for bad in [-0.01, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        let cfg = mutate_mover(&base, MoverKind::Boat, |m| m.boarding_delay_s = bad);
        assert!(matches!(
            cfg.validate(),
            Err(MoversError::InvalidBoardingDelayS {
                id: MoverKind::Boat,
                ..
            })
        ));

        for field in ["disembark_s", "min_depth_m", "min_bridge_clearance_m"] {
            let cfg = mutate_mover(&base, MoverKind::Boat, |m| match field {
                "disembark_s" => m.disembark_s = bad,
                "min_depth_m" => m.min_depth_m = bad,
                "min_bridge_clearance_m" => m.min_bridge_clearance_m = bad,
                _ => unreachable!(),
            });
            assert!(
                matches!(
                    cfg.validate(),
                    Err(MoversError::InvalidField {
                        id: MoverKind::Boat,
                        field: f,
                        ..
                    }) if f == field
                ),
                "expected InvalidField for boat.{field}={bad}"
            );
        }
    }

    for field in [
        "water_mps",
        "min_width_m",
        "boarding_delay_s",
        "disembark_s",
        "min_depth_m",
        "min_bridge_clearance_m",
    ] {
        let cfg = mutate_mover(&base, MoverKind::Boat, |m| match field {
            "water_mps" => m.sources.water_mps.clear(),
            "min_width_m" => m.sources.min_width_m.clear(),
            "boarding_delay_s" => m.sources.boarding_delay_s.clear(),
            "disembark_s" => m.sources.disembark_s.clear(),
            "min_depth_m" => m.sources.min_depth_m.clear(),
            "min_bridge_clearance_m" => m.sources.min_bridge_clearance_m.clear(),
            _ => unreachable!(),
        });
        assert_eq!(
            cfg.validate(),
            Err(MoversError::MissingSource {
                id: MoverKind::Boat,
                field,
            })
        );
    }
}

#[test]
fn heli_air_domain_validation_and_provenance() {
    let base = default_cfg();

    let at_limit = mutate_mover(&base, MoverKind::Heli, |m| m.lz_max_grade_deg = 45.0);
    assert!(at_limit.validate().is_ok());

    for bad in [0.0, -1.0, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        let cfg = mutate_mover(&base, MoverKind::Heli, |m| m.air_mps = bad);
        assert!(matches!(
            cfg.validate(),
            Err(MoversError::InvalidSpeed {
                id: MoverKind::Heli,
                field: "air_mps",
                ..
            })
        ));

        let cfg = mutate_mover(&base, MoverKind::Heli, |m| m.lz_radius_m = bad);
        assert!(matches!(
            cfg.validate(),
            Err(MoversError::InvalidField {
                id: MoverKind::Heli,
                field: "lz_radius_m",
                ..
            })
        ));
    }

    for bad in [0.0, -1.0, 45.01, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        let cfg = mutate_mover(&base, MoverKind::Heli, |m| m.lz_max_grade_deg = bad);
        assert!(
            matches!(
                cfg.validate(),
                Err(MoversError::InvalidField {
                    id: MoverKind::Heli,
                    field: "lz_max_grade_deg",
                    ..
                })
            ),
            "expected InvalidField for heli.lz_max_grade_deg={bad}"
        );
    }

    for bad in [-0.01, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        let cfg = mutate_mover(&base, MoverKind::Heli, |m| m.boarding_delay_s = bad);
        assert!(matches!(
            cfg.validate(),
            Err(MoversError::InvalidBoardingDelayS {
                id: MoverKind::Heli,
                ..
            })
        ));

        let cfg = mutate_mover(&base, MoverKind::Heli, |m| m.disembark_s = bad);
        assert!(matches!(
            cfg.validate(),
            Err(MoversError::InvalidField {
                id: MoverKind::Heli,
                field: "disembark_s",
                ..
            })
        ));
    }

    for field in [
        "air_mps",
        "boarding_delay_s",
        "disembark_s",
        "lz_radius_m",
        "lz_max_grade_deg",
    ] {
        let cfg = mutate_mover(&base, MoverKind::Heli, |m| match field {
            "air_mps" => m.sources.air_mps.clear(),
            "boarding_delay_s" => m.sources.boarding_delay_s.clear(),
            "disembark_s" => m.sources.disembark_s.clear(),
            "lz_radius_m" => m.sources.lz_radius_m.clear(),
            "lz_max_grade_deg" => m.sources.lz_max_grade_deg.clear(),
            _ => unreachable!(),
        });
        assert_eq!(
            cfg.validate(),
            Err(MoversError::MissingSource {
                id: MoverKind::Heli,
                field,
            })
        );
    }
}

#[test]
fn amphibious_land_mover_validation_and_provenance() {
    let base = default_cfg();

    for kind in [
        MoverKind::Jeep,
        MoverKind::ApcWheeled,
        MoverKind::ApcTracked,
        MoverKind::Tank,
    ] {
        let m = base.by_kind(kind).unwrap();
        assert!(m.water_mps > 0.0, "{} should be amphibious", kind.as_str());
    }
    for kind in [MoverKind::Foot, MoverKind::Bike, MoverKind::Truck] {
        let m = base.by_kind(kind).unwrap();
        assert_eq!(m.water_mps, 0.0, "{} should be non-amphibious", kind.as_str());
    }

    for field in ["water_mps", "min_depth_m", "min_bridge_clearance_m"] {
        let cfg = mutate_mover(&base, MoverKind::Jeep, |m| match field {
            "water_mps" => m.sources.water_mps.clear(),
            "min_depth_m" => m.sources.min_depth_m.clear(),
            "min_bridge_clearance_m" => m.sources.min_bridge_clearance_m.clear(),
            _ => unreachable!(),
        });
        assert_eq!(
            cfg.validate(),
            Err(MoversError::MissingSource {
                id: MoverKind::Jeep,
                field,
            })
        );
    }

    for bad in [-0.01, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        for field in ["min_depth_m", "min_bridge_clearance_m"] {
            let cfg = mutate_mover(&base, MoverKind::Jeep, |m| match field {
                "min_depth_m" => m.min_depth_m = bad,
                "min_bridge_clearance_m" => m.min_bridge_clearance_m = bad,
                _ => unreachable!(),
            });
            assert!(
                matches!(
                    cfg.validate(),
                    Err(MoversError::InvalidField {
                        id: MoverKind::Jeep,
                        field: f,
                        ..
                    }) if f == field
                ),
                "expected InvalidField for jeep.{field}={bad}"
            );
        }
    }
}

#[test]
fn inactive_fields_reject_negative_nan_and_inf_across_all_domains() {
    let base = default_cfg();
    let bad_values = [-0.01, f64::NAN, f64::INFINITY, f64::NEG_INFINITY];

    let truck_inactive = [
        "water_mps",
        "air_mps",
        "disembark_s",
        "lz_radius_m",
        "lz_max_grade_deg",
        "min_depth_m",
        "min_bridge_clearance_m",
    ];
    let boat_inactive = [
        "road_paved_mps",
        "road_dirt_mps",
        "offroad_mps",
        "max_grade_deg",
        "grade_k",
        "air_mps",
        "lz_radius_m",
        "lz_max_grade_deg",
    ];
    let heli_inactive = [
        "road_paved_mps",
        "road_dirt_mps",
        "offroad_mps",
        "max_grade_deg",
        "grade_k",
        "min_width_m",
        "water_mps",
        "min_depth_m",
        "min_bridge_clearance_m",
    ];

    for (kind, fields) in [
        (MoverKind::Truck, truck_inactive.as_slice()),
        (MoverKind::Boat, boat_inactive.as_slice()),
        (MoverKind::Heli, heli_inactive.as_slice()),
    ] {
        for &field in fields {
            for &bad in &bad_values {
                let cfg = mutate_mover(&base, kind, |m| match field {
                    "road_paved_mps" => m.road_paved_mps = bad,
                    "road_dirt_mps" => m.road_dirt_mps = bad,
                    "offroad_mps" => m.offroad_mps = bad,
                    "max_grade_deg" => m.max_grade_deg = bad,
                    "grade_k" => m.grade_k = bad,
                    "min_width_m" => m.min_width_m = bad,
                    "water_mps" => m.water_mps = bad,
                    "air_mps" => m.air_mps = bad,
                    "disembark_s" => m.disembark_s = bad,
                    "lz_radius_m" => m.lz_radius_m = bad,
                    "lz_max_grade_deg" => m.lz_max_grade_deg = bad,
                    "min_depth_m" => m.min_depth_m = bad,
                    "min_bridge_clearance_m" => m.min_bridge_clearance_m = bad,
                    _ => unreachable!(),
                });
                let err = cfg.validate();
                if kind.domain() == MoverDomain::Land
                    && field == "water_mps"
                    && bad.is_infinite()
                    && bad.is_sign_positive()
                {
                    assert!(
                        matches!(
                            err,
                            Err(MoversError::InvalidSpeed {
                                id,
                                field: "water_mps",
                                ..
                            }) if id == kind
                        ),
                        "expected InvalidSpeed for {}.water_mps={bad}, got {err:?}",
                        kind.as_str()
                    );
                } else {
                    assert!(
                        matches!(
                            err,
                            Err(MoversError::InvalidField {
                                id,
                                field: f,
                                ..
                            }) if id == kind && f == field
                        ),
                        "expected InvalidField for {}.{field}={bad}, got {err:?}",
                        kind.as_str()
                    );
                }
            }
        }
    }
}

#[test]
fn heli_catalog_load_default_validates_all_63_templates() {
    let catalog = HeliCatalog::load_default().expect("data/helicopters.toml must validate");
    assert_eq!(catalog.version, 1);
    assert_eq!(catalog.helicopters.len(), 63);

    for (template, profile) in &catalog.helicopters {
        assert_eq!(template, &template.trim().to_ascii_lowercase());
        assert!(!profile.label.trim().is_empty());
        assert!(profile.cruise_mps.is_finite() && profile.cruise_mps > 0.0);
        assert!(profile.accel_mps2.is_finite() && profile.accel_mps2 > 0.0);
        assert!(profile.decel_mps2.is_finite() && profile.decel_mps2 > 0.0);
        assert!(profile.climb_mps.is_finite() && profile.climb_mps > 0.0);
        assert!(profile.spool_s.is_finite() && profile.spool_s >= 0.0);
        if template == "us_the_mv22" {
            assert_eq!(profile.architecture, HeliArchitecture::Tiltrotor);
            assert!(profile.source.starts_with("fallback:"));
        } else {
            assert!(
                matches!(
                    profile.architecture,
                    HeliArchitecture::PureHeli | HeliArchitecture::HybridRocket
                ),
                "unexpected architecture for {template}: {:?}",
                profile.architecture
            );
            assert_eq!(profile.source, "sim:pr-1.9.0.1");
        }
    }
}

#[test]
fn heli_catalog_rejects_invalid_nan_negative_and_non_canonical_entries() {
    let mut base = HeliCatalog::load_default().expect("default heli catalog");

    // spool_s == 0.0 is valid.
    base.helicopters
        .get_mut("us_the_uh60")
        .expect("us_the_uh60")
        .spool_s = 0.0;
    base.validate().expect("zero spool_s must validate");

    // Non-canonical keys rejected.
    for bad_key in ["", "US_THE_UH60", " us_the_uh60", "us_the_uh60 "] {
        let mut c = base.clone();
        let sample = c.helicopters["us_the_uh60"].clone();
        c.helicopters.insert(bad_key.to_owned(), sample);
        assert!(
            matches!(c.validate(), Err(HeliCatalogError::NonCanonicalKey { .. })),
            "expected NonCanonicalKey for {bad_key:?}"
        );
    }

    // Empty/whitespace label and source rejected.
    for bad_str in ["", "   "] {
        let mut c_lbl = base.clone();
        c_lbl.helicopters.get_mut("us_the_uh60").unwrap().label = bad_str.to_owned();
        assert!(matches!(
            c_lbl.validate(),
            Err(HeliCatalogError::EmptyLabel { .. })
        ));

        let mut c_src = base.clone();
        c_src.helicopters.get_mut("us_the_uh60").unwrap().source = bad_str.to_owned();
        assert!(matches!(
            c_src.validate(),
            Err(HeliCatalogError::EmptySource { .. })
        ));
    }

    // Positive finite fields reject <= 0, NaN, Inf.
    for field in ["cruise_mps", "accel_mps2", "decel_mps2", "climb_mps"] {
        for bad in [0.0, -1.0, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            let mut c = base.clone();
            let p: &mut HeliProfile = c.helicopters.get_mut("us_the_uh60").unwrap();
            match field {
                "cruise_mps" => p.cruise_mps = bad,
                "accel_mps2" => p.accel_mps2 = bad,
                "decel_mps2" => p.decel_mps2 = bad,
                "climb_mps" => p.climb_mps = bad,
                _ => unreachable!(),
            }
            assert!(
                matches!(c.validate(), Err(HeliCatalogError::InvalidField { field: f, .. }) if f == field),
                "expected InvalidField({field}) for {bad}"
            );
        }
    }

    // spool_s rejects negative, NaN, Inf.
    for bad in [-0.1, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        let mut c = base.clone();
        c.helicopters.get_mut("us_the_uh60").unwrap().spool_s = bad;
        assert!(matches!(
            c.validate(),
            Err(HeliCatalogError::InvalidField {
                field: "spool_s",
                ..
            })
        ));
    }

    assert!(matches!(
        HeliCatalog::from_toml_str("not = [valid"),
        Err(HeliCatalogError::Parse(_))
    ));
}

#[test]
fn heli_catalog_normalizes_case_and_bf2_suffix_and_preserves_disembark() {
    let catalog = HeliCatalog::load_default().expect("default heli catalog");
    let movers = default_cfg();
    let mut fallback = movers.by_kind(MoverKind::Heli).expect("heli").clone();
    fallback.disembark_s = 22.5;

    let canonical = catalog.by_template("us_the_uh60").expect("us_the_uh60");
    assert_eq!(catalog.by_template("US_THE_UH60"), Some(canonical));
    assert_eq!(catalog.by_template("  us_the_uh60_bf2  "), Some(canonical));
    assert_eq!(catalog.by_template("unknown_heli_tpl"), None);

    let matched = catalog.resolve_or_fallback("  US_THE_UH60_BF2 ", &fallback);
    assert_eq!(matched.template.as_deref(), Some("us_the_uh60_bf2"));
    assert_eq!(matched.label.as_deref(), Some(canonical.label.as_str()));
    assert_eq!(
        matched.cruise_mps,
        canonical.cruise_mps * pr_core::HELI_CRUISE_EFFICIENCY
    );
    assert_eq!(
        matched.accel_mps2,
        canonical.accel_mps2 * pr_core::HELI_MANEUVER_EFFICIENCY
    );
    assert_eq!(
        matched.decel_mps2,
        canonical.decel_mps2 * pr_core::HELI_MANEUVER_EFFICIENCY
    );
    assert_eq!(matched.climb_mps, canonical.climb_mps);
    assert_eq!(matched.spool_s, canonical.spool_s + pr_core::HELI_WARMUP_MARGIN_S);
    assert_eq!(matched.disembark_s, 22.5);

    let fb = catalog.resolve_or_fallback("UNKNOWN_HELI_TPL", &fallback);
    assert_eq!(fb.template.as_deref(), Some("unknown_heli_tpl"));
    assert_eq!(fb.label, None);
    assert_eq!(fb.cruise_mps, fallback.air_mps);
    assert_eq!(fb.accel_mps2, 5.0 * pr_core::HELI_MANEUVER_EFFICIENCY);
    assert_eq!(fb.decel_mps2, 5.0 * pr_core::HELI_MANEUVER_EFFICIENCY);
    assert_eq!(fb.climb_mps, 10.0);
    assert_eq!(fb.spool_s, (fallback.boarding_delay_s - HELI_PILOT_ENTRY_S).max(0.0));
    assert_eq!(fb.disembark_s, 22.5);
}
