import unittest
from pathlib import Path
from tempfile import TemporaryDirectory

from unittest.mock import patch

from tasks.stall_watch import counters, episodes, frame_activity, memory_sample


def sample(second, gpu="0", fps="18"):
    return dict(time=f"12:00:{second:02d}", fps=fps, ms="55.5", draws="5328",
                gpu_pct=gpu, delta={"major_faults": 2})


class StallWatch(unittest.TestCase):
    def test_frame_progress_does_not_require_a_window_title(self):
        with TemporaryDirectory() as tmp, patch("tasks.stall_watch.time.sleep"), \
                patch("tasks.stall_watch.time.monotonic", side_effect=range(20)):
            proc = Path(tmp)
            gpu = proc / "gpu"
            gpu.write_text("3")
            frames = proc / "frames.csv"
            thread = proc / "task" / "1"
            thread.mkdir(parents=True)
            (thread / "wchan").write_text("futex_wait")
            (thread / "comm").write_text("dstorage 2\n")
            (thread / "stat").write_text("1 (worker ) 2) S " + "0 " * 10 + "17 3")
            rows = frame_activity(proc, gpu, frames)
            self.assertIsNone(next(rows)["csv_bytes"])
            frames.write_text("header")
            self.assertEqual(next(rows)["unchanged_s"], 0)
            self.assertNotIn("waits", next(rows))
            stalled = next(rows)
            self.assertEqual(stalled["waits"], {"futex_wait": 1})
            self.assertEqual(stalled["threads"]["1"], dict(
                name="dstorage 2", wait="futex_wait", state="S", cpu_ticks=20))
            self.assertNotIn("threads", next(rows))
            frames.write_text("header\nfirst frame")
            self.assertEqual(next(rows)["unchanged_s"], 0)

    def test_streaming_memory_samples_and_swap_deltas(self):
        with TemporaryDirectory() as tmp, patch("tasks.stall_watch.time.sleep"):
            root = Path(tmp)
            proc = root / "42"
            proc.mkdir()
            gpu = root / "gpu_busy_percent"
            self.assertEqual(memory_sample(proc, gpu), {})
            (proc / "status").write_text("VmRSS: 123 kB\nVmSwap:\t0 kB\nRssFile: 51 kB\n")
            (root / "meminfo").write_text("MemAvailable: 97 kB\nSwapFree: 10 kB\n")
            (root / "mem_info_vram_used").write_text("512\n")
            (root / "mem_info_gtt_used").write_text("unavailable")
            vm = root / "vmstat"
            vm.write_text("pswpin 42\npswpout 90\n")
            rows = frame_activity(proc, gpu, root / "frames")
            self.assertEqual(next(rows)["memory"], dict(
                rss_kib=123, swap_kib=0, file_rss_kib=51, available_kib=97,
                swap_free_kib=10, vram_bytes=512))
            vm.write_text("pswpin 45\npswpout 90\n")
            delta = next(rows)["delta"]
            self.assertEqual(delta["system_pswpin_pages"], 3)
            self.assertEqual(delta["system_pswpout_pages"], 0)

    def test_freeze_and_recovery(self):
        rows = [sample(0, "98"), *(sample(i) for i in range(1, 20)), sample(20, "99")]
        start, end = episodes(rows)
        self.assertEqual(start["detected"], "12:00:04")
        self.assertEqual(end["title_since"], "12:00:00")
        self.assertEqual(end["ended"], "12:00:20")
        self.assertEqual(end["totals"]["major_faults"], 38)

    def test_busy_menu_and_gaps(self):
        self.assertFalse(list(episodes(dict(sample(i), draws="8") for i in range(10))))
        self.assertFalse(list(episodes(sample(i, "61") for i in range(40))))
        for middle in (sample(3, ""), sample(3, fps=""), sample(3, "80")):
            rows = [sample(1), sample(2), middle, sample(4), sample(5), sample(10)]
            self.assertFalse(list(episodes(rows)))

    def test_midnight_and_incomplete_event(self):
        rows = [dict(sample(0), time=t) for t in
                ("23:59:58", "23:59:59", "00:00:00", "00:00:01")]
        start, end = episodes(rows)
        self.assertEqual(start["detected"], "00:00:01")
        self.assertIsNone(end["ended"])

    def test_proc_name_with_spaces(self):
        with TemporaryDirectory() as tmp:
            proc = Path(tmp)
            (proc / "stat").write_text("1 (foo ) bar) R 4 5 6 7 8 9 10 11 42 13")
            self.assertEqual(counters(proc)["major_faults"], 42)
