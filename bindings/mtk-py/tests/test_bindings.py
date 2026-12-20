import unittest

import libmtk_py


def quad_mesh():
    return libmtk_py.MeshData.from_flat_polygons(
        [0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 1.0, 0.0, 0.0, 1.0, 0.0],
        [0, 1, 2, 3],
        [0.0, 0.0, 1.0, 0.0, 1.0, 1.0, 0.0, 1.0],
        [0],
        [4],
        None,
        [0],
    )


class TestLibMtkPy(unittest.TestCase):
    def test_version(self):
        self.assertIsInstance(libmtk_py.api_version(), int)
        self.assertGreater(libmtk_py.api_version(), 0)
        self.assertTrue(len(libmtk_py.version()) > 0)
        self.assertEqual(libmtk_py.version(), libmtk_py.__version__)

    def test_mesh_data_buffers(self):
        mesh = quad_mesh()
        self.assertEqual(mesh.vertex_count, 4)
        self.assertEqual(mesh.triangle_count, 2)
        self.assertEqual(mesh.face_count, 1)
        self.assertEqual(mesh.quad_count, 1)

        pos_mv = mesh.positions_memoryview()
        self.assertEqual(len(pos_mv), 4 * 3)
        self.assertEqual(pos_mv.format, "f")
        self.assertEqual(pos_mv.nbytes, 4 * 3 * 4)

        uv_mv = mesh.uvs_memoryview()
        self.assertEqual(len(uv_mv), 4 * 2)
        self.assertEqual(uv_mv.format, "f")
        self.assertEqual(uv_mv.nbytes, 4 * 2 * 4)

        idx_mv = mesh.indices_memoryview()
        self.assertEqual(len(idx_mv), 6)
        self.assertEqual(idx_mv.format, "I")
        self.assertEqual(idx_mv.nbytes, 6 * 4)

        quad_mv = mesh.quad_indices_memoryview()
        self.assertEqual(len(quad_mv), 4)
        self.assertEqual(quad_mv.format, "I")
        self.assertEqual(quad_mv.nbytes, 4 * 4)

    def test_custom_attributes_memoryview_and_list(self):
        import numpy as np

        mesh = quad_mesh()
        mesh.add_string_attribute("mtk_source_texture", "face", ["minecraft:block/dirt"])
        mesh.add_attribute_from_buffer(
            "mtk_emission", "face", "float", np.array([1.0], dtype=np.float32)
        )
        with self.assertRaises(ValueError):
            mesh.add_attribute_from_buffer(
                "mtk_bad_emission", "face", "float", bytes([0, 0, 128, 63])
            )

        self.assertIn("mtk_source_texture", mesh.attribute_names())
        self.assertIn("mtk_emission", mesh.attribute_names())
        self.assertEqual(
            mesh.get_string_attribute("mtk_source_texture"),
            ["minecraft:block/dirt"],
        )
        emission_mv = mesh.attribute_memoryview("mtk_emission")
        self.assertIsNotNone(emission_mv)
        self.assertAlmostEqual(np.frombuffer(emission_mv, dtype=np.float32)[0], 1.0)

    def test_mesh_data_memoryviews(self):
        import numpy as np

        mesh = quad_mesh()
        pos = np.frombuffer(mesh.positions_memoryview(), dtype=np.float32)
        self.assertEqual(len(pos), 12)
        np.testing.assert_allclose(
            pos.reshape(-1, 3)[1], [1.0, 0.0, 0.0]
        )

        idx = np.frombuffer(mesh.indices_memoryview(), dtype=np.uint32)
        np.testing.assert_array_equal(idx, [0, 1, 2, 0, 2, 3])

        loop_uv = np.frombuffer(mesh.loop_uvs_memoryview(), dtype=np.float32)
        np.testing.assert_array_equal(
            loop_uv, [0.0, 0.0, 1.0, 0.0, 1.0, 1.0, 0.0, 1.0]
        )
        bufs = mesh.to_buffers()
        self.assertEqual(len(bufs["loop_starts"]), 1)
        self.assertEqual(len(bufs["loop_totals"]), 1)

    def test_point_cloud_palette_indices(self):
        import numpy as np

        cloud = libmtk_py.VoxelPointCloud()
        cloud.push([0.5, 0.5, 0.5], [0, 0, 0], "minecraft:stone", "minecraft:plains", 0)
        cloud.push([1.5, 0.5, 0.5], [1, 0, 0], "minecraft:dirt", "minecraft:desert", 0)
        cloud.push([2.5, 0.5, 0.5], [2, 0, 0], "minecraft:stone", "minecraft:plains", 0)

        self.assertEqual(
            cloud.get_state_palette(), ["minecraft:stone", "minecraft:dirt"]
        )
        self.assertEqual(
            cloud.get_biome_palette(), ["minecraft:plains", "minecraft:desert"]
        )
        np.testing.assert_array_equal(
            np.frombuffer(cloud.state_indices_memoryview(), dtype=np.int32),
            [0, 1, 0],
        )
        np.testing.assert_array_equal(
            np.frombuffer(cloud.biome_indices_memoryview(), dtype=np.int32),
            [0, 1, 0],
        )

        self.assertFalse(cloud.has_entities())
        self.assertEqual(cloud.get_entity_palette(), [])

    def test_point_cloud_entity_palette_and_from_indexed_arrays(self):
        import numpy as np

        positions = np.array([0.5, 0.5, 0.5, 1.5, 0.5, 0.5], dtype=np.float32)
        bx = np.array([0, 1], dtype=np.int32)
        by = np.array([0, 0], dtype=np.int32)
        bz = np.array([0, 0], dtype=np.int32)
        st_idx = np.array([0, 1], dtype=np.int32)
        st_pal = ["minecraft:stone", "minecraft:decorated_pot"]
        ent_idx = np.array([-1, 0], dtype=np.int32)
        ent_pal = ['{"id":"minecraft:decorated_pot","sherds":["angler",null,null,null]}']

        cloud = libmtk_py.VoxelPointCloud.from_indexed_arrays(
            positions,
            bx,
            by,
            bz,
            st_idx,
            st_pal,
            entity_indices=ent_idx,
            entity_palette=ent_pal,
        )

        self.assertTrue(cloud.has_entities())
        self.assertEqual(cloud.get_entity_palette(), ent_pal)
        np.testing.assert_array_equal(
            np.frombuffer(cloud.entity_indices_memoryview(), dtype=np.int32),
            [-1, 0],
        )

    def test_mesh_data_from_polygon_offsets(self):
        positions = [0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 1.0, 0.0, 0.0, 1.0, 0.0]
        loop_verts = [0, 1, 2, 3]
        loop_uvs = [0.0, 0.0, 1.0, 0.0, 1.0, 1.0, 0.0, 1.0]
        face_offsets = [0, 4]

        # 1. via from_polygon_offsets
        mesh1 = libmtk_py.MeshData.from_polygon_offsets(
            positions,
            loop_verts,
            loop_uvs,
            face_offsets,
        )
        self.assertEqual(mesh1.vertex_count, 4)
        self.assertEqual(mesh1.face_count, 1)
        self.assertEqual(mesh1.quad_count, 1)

        # 2. via from_flat_polygons with face_offsets keyword
        mesh2 = libmtk_py.MeshData.from_flat_polygons(
            positions=positions,
            loop_vertices=loop_verts,
            loop_uvs=loop_uvs,
            face_offsets=face_offsets,
        )
        self.assertEqual(mesh2.vertex_count, 4)
        self.assertEqual(mesh2.face_count, 1)
        self.assertEqual(mesh2.quad_count, 1)

    def test_repair_mesh_fluid_uv_inplace_overlapping_memory(self):
        import numpy as np

        # Create a single contiguous float32 buffer
        shared_buf = np.zeros(32, dtype=np.float32)
        # Slices with distinct Python objects but overlapping memory spans:
        pos_view = shared_buf[0:12]  # 12 floats = 4 verts * 3
        uvs_view = shared_buf[8:16]  # 8 floats = 4 loops * 2 (overlaps pos at indices 8..11)
        self.assertIsNot(pos_view, uvs_view)

        loops = np.array([0, 1, 2, 3], dtype=np.uint32)
        starts = np.array([0], dtype=np.uint32)
        totals = np.array([4], dtype=np.uint32)

        with self.assertRaises(ValueError) as ctx:
            libmtk_py.repair_mesh_fluid_uv_inplace(
                pos_view,
                loops,
                starts,
                totals,
                uvs_view,
            )
        self.assertIn("must not overlap in memory", str(ctx.exception))

    def test_baked_model_database_is_empty_and_debug_world(self):
        db = libmtk_py.BakedModelDatabase()
        self.assertTrue(db.is_empty())
        self.assertEqual(len(db), 0)

        # Empty db rejection gate
        with self.assertRaises(ValueError) as ctx:
            libmtk_py.VoxelStorage.create_debug_world_from_model_db(db)
        self.assertIn("baked model database is empty", str(ctx.exception))

        with self.assertRaises(ValueError) as ctx:
            libmtk_py.VoxelStorage.create_debug_world(model_db=db)
        self.assertIn("baked model database is empty", str(ctx.exception))

    def test_mesher_config_allow_network_property(self):
        cfg_default = libmtk_py.MesherConfig()
        self.assertTrue(cfg_default.allow_network)
        cfg_default.allow_network = False
        self.assertFalse(cfg_default.allow_network)

        cfg_offline = libmtk_py.MesherConfig(allow_network=False)
        self.assertFalse(cfg_offline.allow_network)

    def test_world_mesh_keeps_raw_chunk_ids_and_reports_materials_are_slots_false(self):
        import json
        import numpy as np

        mapping = {
            "format_version": 1,
            "category": "blocks",
            "chunks": [
                {
                    "chunk_id": 0,
                    "category": "blocks",
                    "category_chunk_index": 1,
                    "width": 1024,
                    "height": 1024,
                    "is_animated": False,
                    "has_normal": False,
                    "has_specular": False,
                    "has_overlay": False,
                },
                {
                    "chunk_id": 6,
                    "category": "chests",
                    "category_chunk_index": 1,
                    "width": 1024,
                    "height": 1024,
                    "is_animated": False,
                    "has_normal": False,
                    "has_specular": False,
                    "has_overlay": False,
                },
            ],
            "sprites": {
                "minecraft:block/stone": {
                    "chunk_id": 0,
                    "texture_id": 1,
                    "uv_bounds": [0.0, 0.0, 0.5, 0.5],
                    "frame_0_uv_bounds": [0.0, 0.0, 0.5, 0.5],
                    "pixel_rect": [0, 0, 16, 16],
                    "frame_size": [16, 16],
                    "frame_count": 1,
                    "is_animated": False,
                    "has_normal": False,
                    "has_specular": False,
                    "has_overlay": False,
                },
                "minecraft:block/water_still": {
                    "chunk_id": 6,
                    "texture_id": 2,
                    "uv_bounds": [0.0, 0.0, 0.5, 0.5],
                    "frame_0_uv_bounds": [0.0, 0.0, 0.5, 0.5],
                    "pixel_rect": [0, 0, 16, 16],
                    "frame_size": [16, 16],
                    "frame_count": 1,
                    "is_animated": False,
                    "has_normal": False,
                    "has_specular": False,
                    "has_overlay": False,
                },
            },
        }
        atlas = libmtk_py.BakedAtlas.from_mapping_json(json.dumps(mapping))
        storage = libmtk_py.VoxelStorage()
        storage.set_bounds(0, 0, 0, 4, 4, 4)
        storage.set_block(0, 0, 0, "minecraft:stone")
        storage.set_block(2, 0, 0, "minecraft:water")

        cfg = libmtk_py.MesherConfig(atlas=atlas)
        world = libmtk_py.VoxelWorld.from_storage(storage, config=cfg)

        rebuilt = world.rebuild_all()
        self.assertFalse(rebuilt.materials_are_slots)
        self.assertEqual(sorted(rebuilt.used_materials()), [0, 6])
        fm = np.frombuffer(rebuilt.face_materials_memoryview(), dtype=np.uint16)
        self.assertEqual(sorted(set(fm.tolist())), [0, 6])

        fetched = world.get_world_mesh()
        self.assertFalse(fetched.materials_are_slots)
        self.assertEqual(sorted(fetched.used_materials()), [0, 6])

    def test_precompile_oversized_animated_sprite_falls_back_with_warning(self):
        from pathlib import Path
        import struct
        import tempfile
        import zlib

        def make_solid_png(width: int, height: int, rgba: tuple[int, int, int, int]) -> bytes:
            row = b"\x00" + bytes(rgba) * width
            raw = row * height

            def chunk(tag: bytes, data: bytes) -> bytes:
                crc = zlib.crc32(tag + data) & 0xFFFFFFFF
                return struct.pack(">I", len(data)) + tag + data + struct.pack(">I", crc)

            ihdr = struct.pack(">IIBBBBB", width, height, 8, 6, 0, 0, 0)
            return (
                b"\x89PNG\r\n\x1a\n"
                + chunk(b"IHDR", ihdr)
                + chunk(b"IDAT", zlib.compress(raw))
                + chunk(b"IEND", b"")
            )

        with tempfile.TemporaryDirectory() as tmpdir:
            pack_dir = Path(tmpdir) / "vanilla_pack"
            (pack_dir / "assets/minecraft/textures/block").mkdir(parents=True)
            (pack_dir / "assets/minecraft/textures/item").mkdir(parents=True)
            (pack_dir / "assets/minecraft/models/block").mkdir(parents=True)
            (pack_dir / "assets/minecraft/blockstates").mkdir(parents=True)

            (pack_dir / "assets/minecraft/textures/block/stone.png").write_bytes(
                make_solid_png(16, 16, (128, 128, 128, 255))
            )
            (pack_dir / "assets/minecraft/models/block/stone.json").write_text(
                '{"textures":{"all":"minecraft:block/stone"},"elements":[{"from":[0,0,0],"to":[16,16,16],"faces":{"up":{"texture":"#all"}}}]}',
                encoding="utf-8",
            )
            (pack_dir / "assets/minecraft/blockstates/stone.json").write_text(
                '{"variants":{"":{"model":"minecraft:block/stone"}}}',
                encoding="utf-8",
            )

            (pack_dir / "assets/minecraft/textures/item/giant_anim.png").write_bytes(
                make_solid_png(64, 320, (0, 200, 255, 255))
            )
            (pack_dir / "assets/minecraft/textures/item/giant_anim.png.mcmeta").write_text(
                '{"animation":{"frametime":4}}',
                encoding="utf-8",
            )

            stack = libmtk_py.ResourcePackStack()
            stack.add_directory_pack(str(pack_dir), "TestOversizedPack")

            cache_dir = Path(tmpdir) / "cache"
            res = libmtk_py.precompile_all_assets(
                stack,
                str(cache_dir),
                atlas_category="blocks",
                max_atlas_width=256,
                max_atlas_height=256,
            )
            self.assertTrue(res.success)
            self.assertEqual(len(res.warnings), 1)
            self.assertIn("minecraft:item/giant_anim", res.warnings[0])
            self.assertIn("TestOversizedPack", res.warnings[0])

    def test_scene_package_reader_reads_v11_fixture(self):
        import os
        from pathlib import Path

        env_path = os.environ.get("MTK_TEST_SCENE_V11")
        if env_path and Path(env_path).is_file():
            fixture_path = Path(env_path)
        else:
            candidate = Path(__file__).resolve().parents[4] / "scene_v11.mtkscene"
            if candidate.is_file():
                fixture_path = candidate
            elif os.environ.get("MTK_REQUIRE_REAL_ASSETS", "").strip().lower() in {"1", "true", "yes"}:
                self.fail("Missing v11 golden fixture: set MTK_TEST_SCENE_V11 or place ../scene_v11.mtkscene")
            else:
                self.skipTest(
                    "no v11 golden .mtkscene fixture available (set MTK_TEST_SCENE_V11 or place ../scene_v11.mtkscene)"
                )

        reader = libmtk_py.ScenePackageReader.open(str(fixture_path))
        self.assertEqual(reader.metadata.format_version, 11)
        self.assertEqual(reader.metadata.voxel_count, 2)
        bundle = reader.unpack()
        self.assertEqual(bundle["metadata"]["format_version"], 11)
        self.assertEqual(len(bundle["point_cloud"]), 2)
        self.assertIsNotNone(bundle["models"].get_mesh("minecraft:stone"))

    def test_buffer_soundness_bool_endianness_empty_and_alignment(self):
        import array
        import sys
        import numpy as np

        mesh = quad_mesh()

        # 1. 1-byte bool buffer (np.bool_ / format '?') must succeed without itemsize mismatch.
        bool_arr = np.array([True, False, True, False], dtype=np.bool_)
        mesh.add_attribute_from_buffer("mtk_flag", "point", "bool", bool_arr)
        flag_mv = mesh.attribute_memoryview("mtk_flag")
        self.assertIsNotNone(flag_mv)
        self.assertEqual(list(flag_mv), [1, 0, 1, 0])
        flag_mv.release()

        # 2. Native endianness prefix (`<f` on little-endian) must be accepted; foreign (`>f`) rejected.
        native_f32 = np.array([2.5], dtype="<f4" if sys.byteorder == "little" else ">f4")
        mesh.add_attribute_from_buffer("mtk_native_f", "face", "float", native_f32)
        native_mv = mesh.attribute_memoryview("mtk_native_f")
        self.assertAlmostEqual(np.frombuffer(native_mv, dtype=np.float32)[0], 2.5)
        native_mv.release()

        foreign_f32 = np.array([2.5], dtype=">f4" if sys.byteorder == "little" else "<f4")
        with self.assertRaises(ValueError):
            mesh.add_attribute_from_buffer("mtk_foreign_f", "face", "float", foreign_f32)

        # 3. Empty writable UV buffer must return 0 cleanly (no null-pointer UB).
        empty_uvs = np.array([], dtype=np.float32)
        self.assertEqual(
            libmtk_py.scale_mesh_uvs_inplace(
                empty_uvs, np.array([], dtype=np.uint32), np.array([], dtype=np.uint32), 0.5
            ),
            0,
        )

        # 4. Misaligned writable float32 view must raise BufferError/ValueError instead of UB.
        unaligned_uvs = memoryview(bytearray(20))[1:17].cast("f")
        with self.assertRaises((ValueError, BufferError)):
            libmtk_py.scale_mesh_uvs_inplace(
                unaligned_uvs, np.array([0], dtype=np.uint32), np.array([2], dtype=np.uint32), 0.5
            )


if __name__ == "__main__":
    unittest.main()
