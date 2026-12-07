#!/usr/bin/env python3
"""Tests of the checkpoint benchmark driver (tk-41ac12).

    python3 -B -m unittest discover -s bench/checkpoint -p 'test_*.py'

The end-to-end case builds the five schemas at 1 KiB and runs them on a tmpfs and a real
filesystem; it needs a built compiler (AGENTLANG or compiler/target/{release,debug}/agentlang)
and runtime (`make -C runtime all`) and fails, not skips, without them unless
CHECKPOINT_BENCH_UNIT_ONLY=1 is set.
"""
import json
import os
import re
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import checkpoint_bench as cb  # noqa: E402

MOUNTINFO = """\
22 1 259:2 / / rw,relatime shared:1 - ext4 /dev/nvme0n1p2 rw,errors=remount-ro
25 22 0:22 / /dev/shm rw,nosuid,nodev shared:3 - tmpfs tmpfs rw,size=8G,inode64
30 22 0:40 / /run/user/1000 rw,nosuid,nodev,relatime shared:9 - tmpfs tmpfs rw,size=3G,mode=700,uid=1000
31 22 259:3 / /home rw,noatime shared:10 - btrfs /dev/nvme0n1p3 rw,ssd,space_cache=v2,subvol=/home
32 31 0:45 / /home/u/my\\040dir rw,relatime shared:11 - xfs /dev/sdb1 rw,attr2,inode64
"""


class Mounts(unittest.TestCase):
    def setUp(self):
        self.mounts = cb.parse_mountinfo(MOUNTINFO)

    def test_parses_type_source_and_options(self):
        shm = [m for m in self.mounts if m["mount_point"] == "/dev/shm"][0]
        self.assertEqual(shm["fs_type"], "tmpfs")
        self.assertEqual(shm["mount_options"], "rw,nosuid,nodev")
        self.assertEqual(shm["super_options"], "rw,size=8G,inode64")
        home = [m for m in self.mounts if m["mount_point"] == "/home"][0]
        self.assertEqual((home["fs_type"], home["source"]), ("btrfs", "/dev/nvme0n1p3"))

    def test_octal_escapes(self):
        self.assertIn("/home/u/my dir", [m["mount_point"] for m in self.mounts])

    def test_longest_prefix_wins(self):
        def fs(path):
            return cb.mount_of(path, self.mounts)["fs_type"]
        self.assertEqual(fs("/dev/shm/x"), "tmpfs")
        self.assertEqual(fs("/home/u/build"), "btrfs")
        self.assertEqual(fs("/home/u/my dir/a"), "xfs")
        self.assertEqual(fs("/home/u/my dirt"), "btrfs")
        self.assertEqual(fs("/var/tmp"), "ext4")

    def test_real_mountinfo_has_root(self):
        mounts = cb.read_mounts()
        self.assertTrue(mounts)
        self.assertIsNotNone(cb.mount_of("/", mounts))


class Sources(unittest.TestCase):
    def test_every_source_renders(self):
        for schema in cb.SCHEMAS:
            for label, nominal in cb.SIZES.items():
                src = cb.cell_source(schema, label, nominal)
                self.assertNotIn("{n}", src)
                self.assertIn("cell ckpt", src)
                self.assertIn("fn ckpt.step", src)
                n = cb.elements(schema, nominal)
                self.assertIn(f"{n}", src)

    def test_element_counts_scale_with_the_nominal_size(self):
        for schema in cb.SCHEMAS:
            small = cb.elements(schema, cb.SIZES["1MiB"])
            big = cb.elements(schema, cb.SIZES["100MiB"])
            self.assertAlmostEqual(big / small, 100, delta=1)
            approx = small * cb.WIRE[schema]
            self.assertLess(abs(approx - cb.MIB) / cb.MIB, 0.01)

    def test_string_chunk_is_multibyte_utf8(self):
        self.assertGreater(cb.CHUNK_BYTES, len(cb.CHUNK))


class MemoryGuard(unittest.TestCase):
    def test_payload_enum_pays_a_page_per_string(self):
        big = cb.estimated_peak_bytes("payload_enum", cb.SIZES["100MiB"], False, 3)
        self.assertGreater(big, 8 * 1024 * cb.MIB)  # measured: about 9.3 GiB
        self.assertLess(cb.estimated_peak_bytes("bytes", cb.SIZES["100MiB"], False, 3), 300 * cb.MIB)

    def test_tmpfs_counts_the_checkpoint_files(self):
        disk = cb.estimated_peak_bytes("seq", cb.SIZES["16MiB"], False, 3)
        tmpfs = cb.estimated_peak_bytes("seq", cb.SIZES["16MiB"], True, 3)
        self.assertGreaterEqual(tmpfs - disk, 7 * cb.SIZES["16MiB"])

    def test_mem_available_reads_meminfo(self):
        self.assertGreater(cb.mem_available(), 0)


class Summary(unittest.TestCase):
    def doc(self):
        child = {"store_open_ns": 2_000_000, "host_create_ns": 5_000_000, "attach_ns": 1, "total_ns": 7_000_001,
                 "vm_hwm_before_kib": 1000, "vm_hwm_after_kib": 5000, "decode_ns": 4_000_000}
        samples = {"median_ns": 3_000_000, "min_ns": 1, "max_ns": 9, "samples_ns": [1, 3_000_000, 9]}
        return {"create": {"vm_hwm_before_kib": 100, "vm_hwm_after_kib": 300, "live_domain_blocks": 4},
                "payload_bytes": 1000, "file_bytes": 1182, "digest_before": {"native_live_bytes": 1100},
                "amplification_disk_vs_native": 3.72, "amplification_file_vs_native": 1.07,
                "serialize_mib_s": 900.0, "write_mib_s": 500.0, "durable_write_mib_s": 50.0,
                "fsync": samples, "store_checkpoint": samples, "warm_read_mib_s": 800.0,
                "cold_read_mib_s": 200.0, "cold_restore_mib_s": 10.0, "restore": dict(child),
                "decode": dict(child, vm_hwm_before_kib=900), "restore_digest_match": True,
                "decode_digest_match": True, "reflect_json_compared": True, "reflect_json_match": True,
                "reencode_match": True}

    def test_summary_fields(self):
        s = cb.summarize(self.doc())
        self.assertEqual(s["journal_replay_ms"], 2.0)
        self.assertEqual(s["cold_restore_ms"], 7.000001)
        self.assertEqual(s["fsync_ms"], 3.0)
        self.assertEqual(s["restore_peak_rss_delta_kib"], 4000)
        self.assertEqual(s["decode_peak_rss_delta_kib"], 4100)
        self.assertEqual(s["live_peak_rss_delta_kib"], 200)
        self.assertEqual(s["live_domain_blocks"], 4)
        self.assertTrue(s["digest_verified"])

    def test_any_mismatch_fails_verification(self):
        for key in ("restore_digest_match", "decode_digest_match", "reflect_json_match", "reencode_match"):
            d = self.doc()
            d[key] = False
            self.assertFalse(cb.summarize(d)["digest_verified"], key)
            del d[key]
            self.assertFalse(cb.summarize(d)["digest_verified"], key)

    def test_table_marks_mismatch(self):
        d = self.doc()
        d["restore_digest_match"] = False
        report = {"cases": [{"schema": "seq", "size": "1KiB", "mount": {"fs_type": "tmpfs"},
                             "summary": cb.summarize(d)}]}
        self.assertIn("MISMATCH", cb.table(report))


class Arguments(unittest.TestCase):
    def test_unknown_size_and_schema(self):
        with self.assertRaises(cb.BenchError):
            cb.main(["--sizes", "2KiB"])
        with self.assertRaises(cb.BenchError):
            cb.main(["--schemas", "list"])

    def test_wrong_mount_kind_is_refused(self):
        mounts = cb.read_mounts()
        tmpfs = cb.default_tmpfs_dir(mounts)
        if tmpfs is None:
            self.fail("no tmpfs directory on this machine")
        with self.assertRaises(cb.BenchError) as e:
            cb.main(["--sizes", "1KiB", "--disk-dir", tmpfs, "--tmpfs-dir", tmpfs])
        self.assertIn("disk directory", str(e.exception))


@unittest.skipIf(os.environ.get("CHECKPOINT_BENCH_UNIT_ONLY") == "1", "CHECKPOINT_BENCH_UNIT_ONLY=1")
class EndToEnd(unittest.TestCase):
    def test_quick_run_on_both_mounts(self):
        with tempfile.TemporaryDirectory() as tmp:
            out = Path(tmp) / "report.json"
            p = subprocess.run([sys.executable, "-I", str(HERE / "checkpoint_bench.py"), "--sizes", "1KiB",
                                "--reps", "2", "--checkpoints", "2", "--out", str(out),
                                "--build-dir", str(Path(tmp) / "build")],
                               capture_output=True, text=True, timeout=1800)
            self.assertEqual(p.returncode, 0, p.stdout + p.stderr)
            report = json.loads(out.read_text())
        self.assertTrue(report["all_digests_verified"])
        self.assertEqual(len(report["cases"]), 2 * len(cb.SCHEMAS))
        self.assertEqual({c["mount_kind"] for c in report["cases"]}, {"tmpfs", "disk"})
        for c in report["cases"]:
            r, s = c["result"], c["summary"]
            self.assertTrue(c["mount"]["fs_type"])
            self.assertTrue(c["mount"]["mount_options"])
            self.assertEqual(c["mount"]["fs_type"] in cb.MEMORY_FS, c["mount_kind"] == "tmpfs")
            self.assertTrue(re.fullmatch(r"[0-9a-f]{64}", r["digest_before"]["sha256"]))
            self.assertEqual(r["restore"]["digest"]["sha256"], r["digest_before"]["sha256"])
            self.assertEqual(r["decode"]["digest"]["sha256"], r["digest_before"]["sha256"])
            self.assertIn("reflect_json_sha256", r)
            self.assertTrue(r["reflect_json_compared"] and r["reflect_json_match"])
            self.assertEqual(r["restore"]["reflect_json_sha256"], r["reflect_json_sha256"])
            self.assertEqual(r["decode"]["reflect_json_sha256"], r["reflect_json_sha256"])
            self.assertEqual(r["decode"]["reencode_sha256"], r["file_sha256"])
            self.assertTrue(r["decode"]["valid"])
            # ALSTATE1 framing: 8 magic + 2 + target + 24 + 128 + 8 + payload + 4 CRC.
            target = len("x86_64-unknown-linux-gnu")
            self.assertEqual(r["file_bytes"], r["payload_bytes"] + 8 + 2 + target + 24 + 128 + 8 + 4)
            self.assertEqual(r["store_checkpoint_bytes"], r["file_bytes"])
            self.assertGreaterEqual(r["journal_records"], 3)  # root commit + checkpoints
            self.assertGreater(s["serialize_mib_s"], 0)
            self.assertGreater(s["restore_peak_rss_kib"], 0)
            self.assertGreater(s["amplification_disk_vs_native"], 0)
            # The torn tail was repaired and reported by the restore.
            self.assertIn("report", r["restore"])


if __name__ == "__main__":
    unittest.main()
