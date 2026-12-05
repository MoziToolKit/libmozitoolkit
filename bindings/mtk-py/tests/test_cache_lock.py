import tempfile
from pathlib import Path
import unittest

import libmtk_py


class TestCacheLock(unittest.TestCase):
    def test_reader_writer_lock_lifecycle_and_clear_guard(self):
        with tempfile.TemporaryDirectory() as tmp:
            cache_dir = Path(tmp)
            pkg = cache_dir / "sample.mtkcache"
            pkg.write_bytes(b"stub")

            st0 = libmtk_py.cache_lock_status(str(cache_dir))
            self.assertFalse(st0["is_locked"])
            self.assertEqual(st0["mode"], "UNLOCKED")

            with libmtk_py.acquire_cache_lock(
                str(cache_dir), exclusive=False, reason="Live Sync"
            ) as guard:
                self.assertTrue(guard.is_locked)
                self.assertEqual(guard.mode, "READING")
                self.assertEqual(guard.reason, "Live Sync")

                st1 = libmtk_py.cache_lock_status(str(cache_dir))
                self.assertTrue(st1["is_locked"])
                self.assertEqual(st1["mode"], "READING")
                self.assertEqual(st1["reader_count"], 1)

                with libmtk_py.acquire_cache_lock(
                    str(cache_dir), exclusive=False, reason="Mesh Build"
                ) as guard2:
                    self.assertTrue(guard2.is_locked)
                    st2 = libmtk_py.cache_lock_status(str(cache_dir))
                    self.assertEqual(st2["reader_count"], 2)

                    with self.assertRaises(RuntimeError):
                        libmtk_py.clear_cache_dir(str(cache_dir))

                    with self.assertRaises(RuntimeError):
                        libmtk_py.acquire_cache_lock(
                            str(cache_dir), exclusive=True, reason="Precompile"
                        )

            self.assertFalse(guard.is_locked)
            st_end = libmtk_py.cache_lock_status(str(cache_dir))
            self.assertFalse(st_end["is_locked"])

            removed = libmtk_py.clear_cache_dir(str(cache_dir))
            self.assertEqual(removed, 1)
            self.assertFalse(pkg.exists())

    def test_exclusive_lock_blocks_reader_until_release(self):
        with tempfile.TemporaryDirectory() as tmp:
            guard = libmtk_py.acquire_cache_lock(
                tmp, exclusive=True, reason="Precompiling"
            )
            self.assertEqual(guard.mode, "WRITING")
            with self.assertRaises(RuntimeError):
                libmtk_py.acquire_cache_lock(tmp, exclusive=False, reason="Live Sync")

            guard.release()
            self.assertFalse(guard.is_locked)
            st = libmtk_py.cache_lock_status(tmp)
            self.assertFalse(st["is_locked"])


if __name__ == "__main__":
    unittest.main()
