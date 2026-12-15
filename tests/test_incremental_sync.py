"""Unit tests for ATLAS Incremental Post-Execution Sync (server/api.py)."""
import json
import os
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

# Ensure repository root is importable
REPO_ROOT = Path(__file__).resolve().parent.parent
if str(REPO_ROOT) not in sys.path:
    sys.path.insert(0, str(REPO_ROOT))

from server import api


GB = 1024 ** 3
MB = 1024 ** 2


class TestIncrementalSync(unittest.TestCase):
    def setUp(self):
        self._tmpdir = tempfile.TemporaryDirectory()
        self.data_dir = Path(self._tmpdir.name)

    def tearDown(self):
        self._tmpdir.cleanup()

    def _write(self, name: str, payload: dict) -> Path:
        p = self.data_dir / name
        p.write_text(json.dumps(payload, indent=2), encoding="utf-8")
        return p

    def _read(self, name: str) -> dict:
        return json.loads((self.data_dir / name).read_text(encoding="utf-8"))

    def test_atomic_updates_and_kpi_decrements(self):
        file_a = r"D:\Downloads\BigArchive.zip"
        file_b = r"D:\Downloads\KeepMe.iso"
        size_a = 2 * GB  # 2.0 GB

        self._write(
            "storage.json",
            {
                "summary": {
                    "total_files_inspected": 1000,
                    "total_scanned_gb": 50.0,
                    "total_used_gb": 200.0,
                    "total_free_gb": 100.0,
                },
                "largest_files": [
                    {"path": file_a, "name": "BigArchive.zip", "bytes": size_a, "mb": 2048.0, "gb": 2.0},
                    {"path": file_b, "name": "KeepMe.iso", "bytes": GB, "mb": 1024.0, "gb": 1.0},
                ],
                "special_buckets": [
                    {
                        "bucket": "Downloads",
                        "count": 10,
                        "bytes": 5 * GB,
                        "gb": 5.0,
                        "examples": [{"path": file_a, "size_mb": 2048.0}],
                    }
                ],
            },
        )
        self._write(
            "summary.json",
            {
                "kpis": {
                    "files_inspected": 1000,
                    "total_used_gb": 200.0,
                    "total_free_gb": 100.0,
                    "estimated_recoverable_gb": 10.0,
                    "low_risk_recoverable_gb": 6.0,
                    "verified_duplicate_files": 0,
                    "verified_duplicate_groups": 0,
                }
            },
        )

        with mock.patch("server.api.os.replace", wraps=os.replace) as spy_replace:
            res = api.sync_after_recycle([file_a], data_dir=self.data_dir)
            self.assertGreaterEqual(spy_replace.call_count, 2)

        # Ensure no leftover temp files exist in data_dir
        tmp_files = [p.name for p in self.data_dir.iterdir() if p.name.endswith(".tmp")]
        self.assertEqual(tmp_files, [])

        self.assertIn("storage.json", res["updated_files"])
        self.assertIn("summary.json", res["updated_files"])
        self.assertEqual(res["removed_paths_count"], 1)
        self.assertEqual(res["freed_bytes_synced"], size_a)

        storage = self._read("storage.json")
        self.assertEqual(len(storage["largest_files"]), 1)
        self.assertEqual(storage["largest_files"][0]["path"], file_b)
        self.assertEqual(storage["summary"]["total_files_inspected"], 999)
        self.assertAlmostEqual(storage["summary"]["total_scanned_gb"], 48.0, places=3)
        self.assertAlmostEqual(storage["summary"]["total_used_gb"], 198.0, places=3)
        self.assertAlmostEqual(storage["summary"]["total_free_gb"], 102.0, places=3)
        self.assertEqual(storage["special_buckets"][0]["count"], 9)
        self.assertEqual(storage["special_buckets"][0]["examples"], [])

        summary = self._read("summary.json")
        self.assertEqual(summary["kpis"]["files_inspected"], 999)
        self.assertAlmostEqual(summary["kpis"]["total_used_gb"], 198.0, places=3)
        self.assertAlmostEqual(summary["kpis"]["total_free_gb"], 102.0, places=3)
        self.assertAlmostEqual(summary["kpis"]["estimated_recoverable_gb"], 8.0, places=2)
        self.assertAlmostEqual(summary["kpis"]["low_risk_recoverable_gb"], 4.0, places=2)

    def test_duplicate_group_pruning_and_retention(self):
        # Group 1: 2 copies -> deleting 1 copy must prune the entire group
        # Group 2: 3 copies -> deleting the recommended_keep copy must retain 2 copies and promote a new keep
        f_size_1 = 512 * MB
        f_size_2 = 256 * MB

        self._write(
            "duplicates.json",
            {
                "summary": {
                    "verified_groups_count": 2,
                    "verified_redundant_files": 3,
                    "total_recoverable_bytes": f_size_1 + (2 * f_size_2),
                    "total_recoverable_gb": 1.0,
                    "near_duplicate_groups_count": 1,
                },
                "verified_groups": [
                    {
                        "hash_sha256": "aaa111",
                        "file_size_bytes": f_size_1,
                        "file_size_mb": 512.0,
                        "copies": 2,
                        "recoverable_bytes": f_size_1,
                        "recoverable_mb": 512.0,
                        "recommended_keep": r"D:\Media\clip.mp4",
                        "files": [
                            {"name": "clip.mp4", "path": r"D:\Media\clip.mp4", "is_recommended_keep": True},
                            {"name": "clip_copy.mp4", "path": r"D:\Downloads\clip_copy.mp4", "is_recommended_keep": False},
                        ],
                    },
                    {
                        "hash_sha256": "bbb222",
                        "file_size_bytes": f_size_2,
                        "file_size_mb": 256.0,
                        "copies": 3,
                        "recoverable_bytes": 2 * f_size_2,
                        "recoverable_mb": 512.0,
                        "recommended_keep": r"D:\Docs\report.pdf",
                        "files": [
                            {"name": "report.pdf", "path": r"D:\Docs\report.pdf", "is_recommended_keep": True},
                            {"name": "report_1.pdf", "path": r"D:\Downloads\report_1.pdf", "is_recommended_keep": False},
                            {"name": "report_2.pdf", "path": r"D:\Temp\report_2.pdf", "is_recommended_keep": False},
                        ],
                    },
                ],
                "near_duplicates": [
                    {
                        "normalized_name": "draft.pdf",
                        "count": 2,
                        "total_mb": 40.0,
                        "files": [
                            {"path": r"D:\Docs\draft_v1.pdf", "size_mb": 20.0},
                            {"path": r"D:\Docs\draft_v2.pdf", "size_mb": 20.0},
                        ],
                    }
                ],
            },
        )
        self._write(
            "summary.json",
            {
                "kpis": {
                    "files_inspected": 500,
                    "verified_duplicate_files": 3,
                    "verified_duplicate_groups": 2,
                    "estimated_recoverable_gb": 5.0,
                    "low_risk_recoverable_gb": 3.0,
                }
            },
        )

        res = api.sync_after_recycle(
            [r"D:\Downloads\clip_copy.mp4", r"D:\Docs\report.pdf", r"D:\Docs\draft_v1.pdf"],
            data_dir=self.data_dir,
        )

        self.assertEqual(res["pruned_duplicate_groups"], 1)
        self.assertIn("duplicates.json", res["updated_files"])

        dups = self._read("duplicates.json")
        self.assertEqual(len(dups["verified_groups"]), 1)
        remaining_group = dups["verified_groups"][0]
        self.assertEqual(remaining_group["hash_sha256"], "bbb222")
        self.assertEqual(remaining_group["copies"], 2)
        self.assertEqual(remaining_group["recoverable_bytes"], f_size_2)
        self.assertEqual(remaining_group["recoverable_mb"], 256.0)
        self.assertEqual(remaining_group["recommended_keep"], r"D:\Downloads\report_1.pdf")
        self.assertTrue(remaining_group["files"][0]["is_recommended_keep"])

        # Near-duplicate group with < 2 remaining files is also pruned
        self.assertEqual(dups["near_duplicates"], [])
        self.assertEqual(dups["summary"]["near_duplicate_groups_count"], 0)

        self.assertEqual(dups["summary"]["verified_groups_count"], 1)
        self.assertEqual(dups["summary"]["verified_redundant_files"], 1)
        self.assertEqual(dups["summary"]["total_recoverable_bytes"], f_size_2)
        self.assertAlmostEqual(dups["summary"]["total_recoverable_gb"], 0.25, places=3)

        summary = self._read("summary.json")
        self.assertEqual(summary["kpis"]["verified_duplicate_groups"], 1)
        self.assertEqual(summary["kpis"]["verified_duplicate_files"], 1)

    def test_case_insensitive_windows_path_matching_and_directory_prefix(self):
        self._write(
            "storage.json",
            {
                "summary": {"total_files_inspected": 50, "total_scanned_gb": 10.0},
                "largest_files": [
                    {"path": r"C:\Users\Demo\Downloads\VIDEO.MP4", "bytes": GB, "mb": 1024.0},
                    {"path": r"D:\Cache\BuildOut\nested\blob.bin", "bytes": 512 * MB, "mb": 512.0},
                    {"path": r"D:\Cache\BuildOutOther\keep.bin", "bytes": 512 * MB, "mb": 512.0},
                ],
            },
        )
        self._write(
            "duplicates.json",
            {
                "summary": {
                    "verified_groups_count": 1,
                    "verified_redundant_files": 1,
                    "total_recoverable_bytes": GB,
                    "total_recoverable_gb": 1.0,
                },
                "verified_groups": [
                    {
                        "file_size_bytes": GB,
                        "copies": 2,
                        "recoverable_bytes": GB,
                        "files": [
                            {"path": r"D:\Library\video.mp4", "is_recommended_keep": True},
                            {"path": r"C:\Users\Demo\Downloads\VIDEO.MP4", "is_recommended_keep": False},
                        ],
                    }
                ],
            },
        )

        # Pass mixed-case, forward-slash, extended-length prefix, and a directory path
        res = api.sync_after_recycle(
            [
                r"\\?\c:/users/demo/downloads/video.mp4",
                "d:/cache/buildout/",
            ],
            data_dir=self.data_dir,
        )

        # Ensure VIDEO.MP4 is counted once (no double-counting across storage.json & duplicates.json)
        self.assertEqual(res["removed_paths_count"], 2)
        self.assertEqual(res["freed_bytes_synced"], GB + 512 * MB)

        storage = self._read("storage.json")
        remaining_paths = [f["path"] for f in storage["largest_files"]]
        # D:\Cache\BuildOutOther\keep.bin must NOT be matched by D:\Cache\BuildOut
        self.assertEqual(remaining_paths, [r"D:\Cache\BuildOutOther\keep.bin"])

        dups = self._read("duplicates.json")
        self.assertEqual(dups["verified_groups"], [])
        self.assertEqual(dups["summary"]["verified_groups_count"], 0)

    def test_missing_and_partial_json_files_do_not_crash(self):
        # 1. Completely empty data_dir
        res_empty = api.sync_after_recycle([r"D:\Downloads\gone.zip"], data_dir=self.data_dir)
        self.assertEqual(res_empty["updated_files"], [])
        self.assertEqual(res_empty["removed_paths_count"], 0)

        # 2. Corrupt storage.json + partial duplicates.json (missing summary key)
        (self.data_dir / "storage.json").write_text("{corrupt json", encoding="utf-8")
        self._write(
            "duplicates.json",
            {
                "verified_groups": [
                    {
                        "file_size_mb": 100.0,
                        "files": [
                            {"path": r"D:\A\x.bin", "is_recommended_keep": True},
                            {"path": r"D:\B\x.bin", "is_recommended_keep": False},
                        ],
                    }
                ]
            },
        )

        res_partial = api.sync_after_recycle([r"d:\b\x.bin"], data_dir=self.data_dir)
        self.assertEqual(res_partial["updated_files"], ["duplicates.json"])
        self.assertEqual(res_partial["pruned_duplicate_groups"], 1)

        dups = self._read("duplicates.json")
        self.assertEqual(dups["verified_groups"], [])
        self.assertEqual(dups["summary"]["verified_groups_count"], 0)
        self.assertEqual(dups["summary"]["total_recoverable_bytes"], 0)

        # 3. Empty recycled list is a safe no-op
        res_noop = api.sync_after_recycle([], data_dir=self.data_dir)
        self.assertEqual(res_noop["updated_files"], [])


if __name__ == "__main__":
    unittest.main()
