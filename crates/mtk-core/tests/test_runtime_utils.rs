use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use mtk_core::{
    canonicalize_host_path, determine_block_offset_type, get_block_offset, mc_coordinate_seed,
    ExecutionProfile, ExecutionProfiler, JavaRandom, OffsetType, ProgressReport, ProgressThrottler,
};

#[test]
fn test_execution_profiler_lifecycle() {
    let mut profiler = ExecutionProfiler::start();

    let val1 = profiler.measure("stage_one", "core", |_| {
        let mut sum = 0u64;
        for i in 0..10_000 {
            sum = sum.wrapping_add(i);
        }
        sum
    });
    assert!(val1 > 0);

    profiler.measure_with_count("stage_two", "core", 42, |_| {
        let _ = 1 + 1;
    });

    let profile = profiler.finish();
    assert_eq!(profile.stages.len(), 2);
    assert_eq!(profile.stages[0].name, "stage_one");
    assert_eq!(profile.stages[0].category, "core");
    assert_eq!(profile.stages[0].depth, 0);
    assert_eq!(profile.stages[1].name, "stage_two");
    assert_eq!(profile.stages[1].category, "core");
    assert_eq!(profile.stages[1].depth, 0);
    assert_eq!(profile.stages[1].items_count, Some(42));
    assert!(profile.total_duration_us >= profile.accounted_duration_us());
    assert!(profile.unaccounted_duration_us() <= profile.total_duration_us);
}

#[test]
fn test_nested_depth_automatic_calculation() {
    let mut profiler = ExecutionProfiler::start();

    profiler.measure("parent_op", "mesh", |p| {
        p.measure("child_step_1", "mesh", |p2| {
            p2.measure("grandchild_micro", "mesh", |_| {
                let mut s = 0u32;
                for i in 0..5_000 {
                    s = s.wrapping_add(i);
                }
                s
            });
        });
        p.measure("child_step_2", "mesh", |_| {
            let _ = 2 + 2;
        });
    });

    let profile = profiler.finish();
    assert_eq!(profile.stages.len(), 4);
    assert_eq!(profile.stages[0].name, "parent_op");
    assert_eq!(profile.stages[0].depth, 0);
    assert_eq!(profile.stages[1].name, "child_step_1");
    assert_eq!(profile.stages[1].depth, 1);
    assert_eq!(profile.stages[2].name, "grandchild_micro");
    assert_eq!(profile.stages[2].depth, 2);
    assert_eq!(profile.stages[3].name, "child_step_2");
    assert_eq!(profile.stages[3].depth, 1);

    for s in &profile.stages {
        assert!(
            s.start_offset_us + s.duration_us <= profile.total_duration_us,
            "Invariant violated for span {}: start {} + dur {} > total {}",
            s.name,
            s.start_offset_us,
            s.duration_us,
            profile.total_duration_us
        );
    }
}

#[test]
fn test_nested_preorder_preserved_on_sub_microsecond_spans() {
    // Regression: fast nested/sibling spans that start within the same microsecond
    // must retain exact entry pre-order rather than letting a later shallower
    // sibling jump ahead of an earlier deeper grandchild.
    for _ in 0..64 {
        let mut profiler = ExecutionProfiler::start();
        profiler.measure("parent", "mesh", |p| {
            p.measure("child_1", "mesh", |p2| {
                p2.measure("grandchild_1", "mesh", |_| {});
            });
            p.measure("child_2", "mesh", |p2| {
                p2.measure("grandchild_2", "mesh", |_| {});
            });
        });

        let profile = profiler.finish();
        let names_and_depths: Vec<(&str, u32)> = profile
            .stages
            .iter()
            .map(|s| (s.name.as_ref(), s.depth))
            .collect();
        assert_eq!(
            names_and_depths,
            vec![
                ("parent", 0),
                ("child_1", 1),
                ("grandchild_1", 2),
                ("child_2", 1),
                ("grandchild_2", 2),
            ]
        );
    }
}

#[test]
fn test_attach_sub_profile_semantics() {
    let mut main_profiler = ExecutionProfiler::start();
    main_profiler.measure("main_parent", "main_cat", |main_p| {
        let mut sub_profiler = ExecutionProfiler::start();
        sub_profiler.measure("sub_top", "original_cat", |sub_p| {
            sub_p.measure("sub_nested", "nested_cat", |_| {
                let mut sum = 0u64;
                for i in 0..3_000 {
                    sum = sum.wrapping_add(i);
                }
                sum
            });
        });
        let sub_profile = sub_profiler.finish();
        main_p.attach_sub_profile(sub_profile, Some("overridden_cat"));
    });
    let main_profile = main_profiler.finish();

    assert_eq!(main_profile.stages.len(), 3);
    assert_eq!(main_profile.stages[0].name, "main_parent");
    assert_eq!(main_profile.stages[0].depth, 0);
    assert_eq!(main_profile.stages[0].category, "main_cat");

    assert_eq!(main_profile.stages[1].name, "sub_top");
    assert_eq!(main_profile.stages[1].depth, 1);
    assert_eq!(main_profile.stages[1].category, "overridden_cat");

    assert_eq!(main_profile.stages[2].name, "sub_nested");
    assert_eq!(main_profile.stages[2].depth, 2);
    assert_eq!(main_profile.stages[2].category, "nested_cat");

    let parent_offset = main_profile.stages[0].start_offset_us;
    assert!(main_profile.stages[1].start_offset_us >= parent_offset);
    assert!(main_profile.stages[2].start_offset_us >= main_profile.stages[1].start_offset_us);

    for s in &main_profile.stages {
        assert!(
            s.start_offset_us + s.duration_us <= main_profile.total_duration_us,
            "Invariant violated for span {}: start {} + dur {} > total {}",
            s.name,
            s.start_offset_us,
            s.duration_us,
            main_profile.total_duration_us
        );
    }
}

#[test]
#[should_panic(expected = "attach_sub_profile must be called within an active measure scope")]
fn test_attach_sub_profile_outside_measure_panics() {
    let sub_profile = ExecutionProfile::new();
    let mut profiler = ExecutionProfiler::start();
    profiler.attach_sub_profile(sub_profile, None);
}

#[test]
fn test_progress_report_percent() {
    let r = ProgressReport::new("meshing", 50, 100, "Halfway");
    assert_eq!(r.percent(), 50.0);
    let r_zero = ProgressReport::new("meshing", 0, 0, "Empty");
    assert_eq!(r_zero.percent(), 100.0);
}

#[test]
fn test_progress_throttler() {
    let call_count = Arc::new(AtomicUsize::new(0));
    let call_count_clone = Arc::clone(&call_count);

    let cb = move |r: ProgressReport| {
        assert_eq!(r.stage, "test_stage");
        call_count_clone.fetch_add(1, Ordering::SeqCst);
    };

    let throttler = ProgressThrottler::new("test_stage", 100, Some(&cb)).with_step(10);

    for _ in 0..100 {
        throttler.inc();
    }

    assert_eq!(throttler.current(), 100);
    assert!(call_count.load(Ordering::SeqCst) >= 9);
}

#[test]
fn reports_never_go_backwards_under_parallel_progress() {
    let observed: Mutex<Vec<usize>> = Mutex::new(Vec::new());
    let callback = |report: ProgressReport| {
        observed.lock().expect("observed").push(report.current);
    };

    const THREADS: usize = 8;
    const PER_THREAD: usize = 400;
    let total = THREADS * PER_THREAD;
    let throttler =
        ProgressThrottler::new("parallel_progress", total, Some(&callback)).with_step(1);

    std::thread::scope(|scope| {
        for _ in 0..THREADS {
            scope.spawn(|| {
                for _ in 0..PER_THREAD {
                    throttler.inc();
                }
            });
        }
    });

    let observed = observed.into_inner().expect("observed");
    assert_eq!(
        observed.last().copied(),
        Some(total),
        "the last report must be the completed total"
    );
    for window in observed.windows(2) {
        assert!(
            window[0] <= window[1],
            "progress went backwards: {} then {} (full sequence head: {:?})",
            window[0],
            window[1],
            &observed[..observed.len().min(16)]
        );
    }
}

#[test]
fn test_mc_coordinate_seed_parity() {
    assert_eq!(mc_coordinate_seed(0, 0, 0), 0);
    assert_eq!(mc_coordinate_seed(10, 64, -20), -62212282568415);
    assert_eq!(mc_coordinate_seed(15, 0, -25), -97009344846680);
}

#[test]
fn test_java_random_parity() {
    let seed = mc_coordinate_seed(10, 64, -20);
    let mut rng = JavaRandom::new(seed);
    assert_eq!(rng.next_int(4), 0);
    assert_eq!(rng.next_int(4), 0);
    assert_eq!(rng.next_int(4), 1);
}

#[test]
fn test_plant_offset_parity() {
    let offset_xyz = get_block_offset(OffsetType::XYZ, 15, 0, -25);
    let expected_dx = 0.01666668;
    let expected_dy = -0.06666666;
    let expected_dz = -0.11666666;

    assert!((offset_xyz.x - expected_dx).abs() < 1e-6);
    assert!((offset_xyz.y - expected_dy).abs() < 1e-6);
    assert!((offset_xyz.z - expected_dz).abs() < 1e-6);

    let offset_at_height = get_block_offset(OffsetType::XYZ, 15, 80, -25);
    assert_eq!(offset_xyz.x, offset_at_height.x);
    assert_eq!(offset_xyz.z, offset_at_height.z);

    for x in -50..50 {
        for z in -50..50 {
            let off_xz = get_block_offset(OffsetType::XZ, x, 0, z);
            assert!(off_xz.x >= -0.25 && off_xz.x <= 0.25);
            assert_eq!(off_xz.y, 0.0);
            assert!(off_xz.z >= -0.25 && off_xz.z <= 0.25);

            let off_xyz = get_block_offset(OffsetType::XYZ, x, 0, z);
            assert!(off_xyz.x >= -0.25 && off_xyz.x <= 0.25);
            assert!(off_xyz.y >= -0.2000001 && off_xyz.y <= 0.0000001);
            assert!(off_xyz.z >= -0.25 && off_xyz.z <= 0.25);
        }
    }
}

#[test]
fn test_determine_block_offset_type() {
    assert_eq!(
        determine_block_offset_type("minecraft:short_grass"),
        OffsetType::XYZ
    );
    assert_eq!(
        determine_block_offset_type("minecraft:fern"),
        OffsetType::XYZ
    );
    assert_eq!(
        determine_block_offset_type("minecraft:poppy"),
        OffsetType::XZ
    );
    assert_eq!(
        determine_block_offset_type("minecraft:dandelion[half=lower]"),
        OffsetType::XZ
    );
    assert_eq!(
        determine_block_offset_type("minecraft:stone"),
        OffsetType::None
    );
    assert_eq!(
        determine_block_offset_type("minecraft:dirt"),
        OffsetType::None
    );
}

#[test]
fn test_canonicalize_host_path_removes_verbatim_prefix_and_missing_fallback() {
    let missing = Path::new("/nonexistent_mtk_test_dir_12345");
    assert_eq!(canonicalize_host_path(missing), missing.to_path_buf());

    let cwd = std::env::current_dir().expect("cwd");
    let resolved = canonicalize_host_path(&cwd);
    assert!(resolved.exists());
    assert!(!resolved.to_string_lossy().starts_with(r"\\?\"));
}
