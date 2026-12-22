"""Exercise cache publication without network requests or game files."""
import runpy
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch


class InputCache(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        root = Path(tmp.name)
        self.dest = root / "vodka-inputs"
        self.dest.mkdir()
        self.old = self.dest / "old"
        self.old.write_bytes(b"stale")
        self.inputs = root / "stage" / "inputs"
        self.inputs.mkdir(parents=True)
        (self.inputs / "new").write_bytes(b"ready")
        script = Path(__file__).resolve().parents[1] / "tasks/vodka-deps.py"
        self.install = runpy.run_path(str(script))["install_inputs"]

    def test_partial_restore_is_replaced_after_verification(self):
        with patch.dict(self.install.__globals__, verify=lambda _: None):
            self.install(self.inputs, self.dest)
        self.assertFalse(self.old.exists())
        self.assertTrue((self.dest / self.install.__globals__["LEGACY"]).is_file())
        self.assertEqual((self.dest / "new").read_bytes(), b"ready")

    def test_invalid_download_leaves_cache_in_place(self):
        with self.assertRaises(ValueError):
            self.install(self.inputs, self.dest)
        self.assertEqual(self.old.read_bytes(), b"stale")

    def test_failed_publication_restores_previous_directory(self):
        rename = Path.rename

        def fail_publication(path, target):
            if path == self.inputs:
                raise OSError("publish failed")
            return rename(path, target)

        with patch.dict(self.install.__globals__, verify=lambda _: None), \
                patch.object(Path, "rename", fail_publication), \
                self.assertRaisesRegex(OSError, "publish failed"):
            self.install(self.inputs, self.dest)
        self.assertEqual(self.old.read_bytes(), b"stale")
