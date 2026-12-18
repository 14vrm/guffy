import unittest

from tasks.frame_stats import summarize


def frames():
    for index in range(1001):
        yield dict(elapsed_us=index * 10000, window=1,
                   frame_us=100000 if index in (0, 1000) else 10000,
                   generated_present_ok_total=0, native_present_ok_total=index,
                   present_nonzero_total=0, local_used_bytes=2**30 if index == 1 else "")


class FrameStats(unittest.TestCase):
    def test_lows_and_sparse_memory(self):
        result = summarize(frames(), 0, 10)
        self.assertEqual(result["frames"], 1000)
        self.assertAlmostEqual(result["fps"], 1000000 / 10090, places=3)
        self.assertAlmostEqual(result["low_1_fps"], 1000 / 19, places=3)
        self.assertEqual(result["low_01_fps"], 10)
        self.assertEqual(result["p99_ms"], 10)
        self.assertEqual(result["local_used_peak_gib"], 1)

    def test_bounds(self):
        self.assertEqual(summarize(frames(), 1, 2)["frames"], 100)
        with self.assertRaises(ValueError):
            summarize(frames(), 20, 30)

    def test_mixed_present_or_window(self):
        for key in ("window", "generated_present_ok_total",
                    "native_present_ok_total", "present_nonzero_total"):
            rows = list(frames())
            rows[4][key] += 1
            with self.assertRaises(ValueError):
                summarize(rows, 0, 10)
