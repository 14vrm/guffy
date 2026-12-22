"""Exercise optional shader staging without game assets, a compiler or network."""
import runpy
import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch


class MatmulPack(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        script = Path(__file__).resolve().parents[1] / "tasks/vodka-deps.py"
        self.prepare = runpy.run_path(str(script))["matmul_pack"]
        self.base = self.root / "shader-replace"
        self.out = self.root / "lowspec-matmul"
        for variant in ("", "heap-2097152", "no-ray", "no-ray/heap-2097152"):
            folder = self.base / variant
            folder.mkdir(parents=True)
            (folder / "synthetic.dxil").write_bytes(b"base")

    def test_isolated_pack_and_compiler_failure(self):
        def compile_shader(command, check):
            self.assertTrue(check)
            Path(command[-1]).write_bytes(b"compiled")

        with patch.dict(self.prepare.__globals__, TARGET=self.root, fetch=lambda *_: None), \
                patch.object(subprocess, "run") as run:
            run.side_effect = subprocess.CalledProcessError(1, "dxc")
            with self.assertRaises(subprocess.CalledProcessError):
                self.prepare()
            self.assertFalse(self.out.exists())
            run.side_effect = compile_shader
            self.prepare()
            self.assertEqual(len(list(self.out.rglob("*.compute.dxil"))), 4)
            self.assertEqual(len(list(self.out.rglob("synthetic.dxil"))), 4)
            self.assertFalse(list(self.base.rglob("*.compute.dxil")))
            with self.assertRaises(FileExistsError):
                self.prepare()

    def test_incomplete_base_is_rejected_before_download(self):
        (self.base / "heap-2097152/synthetic.dxil").unlink()
        with patch.dict(self.prepare.__globals__, TARGET=self.root):
            with self.assertRaises(FileNotFoundError):
                self.prepare()
        self.assertFalse(self.out.exists())
