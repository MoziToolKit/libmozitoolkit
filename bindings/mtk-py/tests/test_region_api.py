"""Unit tests for VoxelWorld region-partitioned assembly and localized point cloud APIs."""

from __future__ import annotations

import pytest
import libmtk_py


def _make_two_region_world(origin_anchor=(0.0, 0.0, 0.0)):
    storage = libmtk_py.VoxelStorage()
    storage.set_block(0, 0, 0, "minecraft:stone")   # chunk (0, 0) -> region (0, 0)
    storage.set_block(64, 0, 0, "minecraft:dirt")   # chunk (4, 0) -> region (1, 0)
    cfg = libmtk_py.MesherConfig(origin_anchor=origin_anchor)
    return libmtk_py.VoxelWorld.from_storage(storage, config=cfg)


def test_region_size_validation_raises_value_error():
    world = _make_two_region_world()
    with pytest.raises(ValueError):
        world.active_regions(0)
    with pytest.raises(ValueError):
        world.assemble_region(0, 0, -1)
    with pytest.raises(ValueError):
        world.rebuild_dirty_regions(0)
    with pytest.raises(ValueError):
        world.extract_region_point_cloud(0, 0, 0)


def test_rebuild_sections_only_active_regions_and_assemble_region():
    world = _make_two_region_world()
    sections = world.rebuild_sections_only()
    assert sections == 2

    regions = world.active_regions(4)
    assert regions == [(0, 0), (1, 0)]

    # Center at chunk (4, 0) -> region (1, 0) comes first
    ordered = world.active_regions(4, center_chunk=(4, 0))
    assert ordered == [(1, 0), (0, 0)]

    r0 = world.assemble_region(0, 0, 4)
    r1 = world.assemble_region(1, 0, 4)
    r_missing = world.assemble_region(9, 9, 4)
    assert r0 is not None and r0.face_count == 6
    assert r1 is not None and r1.face_count == 6
    assert r_missing is None


def test_extract_and_replace_region_point_cloud_with_cross_boundary_edit():
    storage = libmtk_py.VoxelStorage()
    storage.set_block(15, 0, 0, "minecraft:stone")       # region (0, 0) with rc=1
    storage.set_block(16, 0, 0, "minecraft:dirt")        # region (1, 0) with rc=1
    storage.set_block(17, 0, 0, "minecraft:oak_planks")  # region (1, 0) with rc=1
    cfg = libmtk_py.MesherConfig(origin_anchor=(0.0, 0.0, 0.0))
    world = libmtk_py.VoxelWorld.from_storage(storage, config=cfg)
    assert world.rebuild_sections_only() == 2

    cloud_r0 = world.extract_region_point_cloud(0, 0, 1)
    assert len(cloud_r0) == 1

    # Delete x=15 from region (0, 0) and place a block across the border at x=18 in region (1, 0)
    edited = libmtk_py.VoxelPointCloud()
    edited.push([18.5, 0.5, 0.5], [18, 0, 0], "minecraft:gold_block")

    report = world.replace_region_from_point_cloud(0, 0, 1, edited)
    assert report["dirty_sections"] > 0
    assert report["rebalance_regions"] == [(0, 0), (1, 0)]

    updated = world.rebuild_dirty_regions(1)
    assert (0, 0) in updated
    assert (1, 0) in updated
    assert updated[(0, 0)] is None
    assert updated[(1, 0)] is not None
    assert updated[(1, 0)].face_count > 0

    # Neighbor region preserved its original blocks and gained x=18
    cloud_r1 = world.extract_region_point_cloud(1, 0, 1)
    assert len(cloud_r1) == 3


def test_voxel_world_matches_config_detects_flag_changes():
    world = _make_two_region_world(origin_anchor=(0.0, 0.0, 0.0))
    assert world.matches_config(libmtk_py.MesherConfig(origin_anchor=(0.0, 0.0, 0.0))) is True
    assert world.matches_config(libmtk_py.MesherConfig(origin_anchor=None)) is False
    assert world.matches_config(libmtk_py.MesherConfig(origin_anchor=(10.0, 64.0, 0.0))) is False
    assert world.matches_config(libmtk_py.MesherConfig(origin_anchor=(0.0, 0.0, 0.0)), enable_ctm=False) is True
    assert world.matches_config(libmtk_py.MesherConfig(origin_anchor=(0.0, 0.0, 0.0)), enable_ctm=True) is False
    assert world.matches_config(libmtk_py.MesherConfig(origin_anchor=(0.0, 0.0, 0.0), enable_ao=False)) is False
    assert world.matches_config(libmtk_py.MesherConfig(origin_anchor=(0.0, 0.0, 0.0), enable_greedy_meshing=False)) is False


def test_origin_anchor_transforms_and_world_resize():
    cfg = libmtk_py.MesherConfig(origin_anchor=(100.5, 64.0, -20.0), z_up_coordinates=True)
    assert cfg.origin_anchor == (100.5, 64.0, -20.0)
    assert cfg.resolved_origin_anchor() == (100.5, 64.0, -20.0)

    local = cfg.transform_position(105.5, 70.0, -16.0)
    assert local == pytest.approx((5.0, -4.0, 6.0))
    back = cfg.inverse_transform_position(*local)
    assert back == pytest.approx((105.5, 70.0, -16.0))

    dyn_cfg = libmtk_py.MesherConfig(origin_anchor=None)
    assert dyn_cfg.origin_anchor is None
    assert dyn_cfg.resolved_origin_anchor((0, 64, 0, 16, 16, 16)) == pytest.approx((8.0, 64.0, 8.0))

    world = _make_two_region_world(origin_anchor=(10.0, 0.0, 20.0))
    assert world.origin_anchor == (10.0, 0.0, 20.0)
    assert world.resolved_origin_anchor() == pytest.approx((10.0, 0.0, 20.0))
    assert world.set_origin_anchor((10.0, 0.0, 20.0)) is False
    assert world.set_origin_anchor((0.0, 0.0, 0.0)) is True
    assert world.resolved_origin_anchor() == pytest.approx((0.0, 0.0, 0.0))


def test_region_stream_task_delivers_center_outward():
    import time

    world = _make_two_region_world(origin_anchor=(0.0, 0.0, 0.0))
    assert world.rebuild_sections_only() == 2

    task = world.start_region_stream(4, center_chunk=(4, 0), include_point_cloud=True, buffer_capacity=2)
    assert task.total_regions == 2

    received = []
    deadline = time.monotonic() + 5.0
    while not task.is_finished() and time.monotonic() < deadline:
        item = task.try_next()
        if item is not None:
            received.append(item)
        else:
            time.sleep(0.001)

    assert len(received) == 2
    assert received[0][0] == (1, 0)
    assert received[1][0] == (0, 0)
    assert received[0][1] is not None and received[0][1].face_count == 6
    assert received[0][2] is not None and len(received[0][2]) == 1
    assert task.completed_regions == 2
    assert task.error is None
