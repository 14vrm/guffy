import unittest

from tasks.frame_stats import summarize, summarize_phases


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

    def test_concurrent_pipeline_waits_and_missing_samples(self):
        rows = list(frames())
        rows[0]["pso_wait_us"] = "9000000"  # excluded startup interval
        rows[1].update(pso_wait_us="1988015", frame_us=1064788)
        rows[2]["pso_wait_us"] = 0
        rows[3].update(pso_wait_us="", frame_us=2000000)
        rows[4]["pso_wait_us"] = "0"
        result = summarize(rows, 0, 10)
        self.assertEqual(result["pso_samples"], 3)
        self.assertEqual(result["pso_wait_frames"], 1)
        self.assertEqual(result["pso_wait_peak_aggregate_ms"], 1988.015)
        self.assertEqual(result["worst_frame_with_pso_wait_ms"], 1064.788)
        self.assertEqual(result["worst_frame_without_pso_wait_ms"], 10)
        self.assertEqual(result["worst_ms"], 2000)
        self.assertNotIn("pso_samples", summarize(frames(), 0, 10))

    def test_worst_frame_uses_corresponding_waits(self):
        rows = list(frames())
        rows[0].update(frame_us=500000, submission_wait_us=400000)
        rows[1].update(frame_us=100000, submission_wait_us=90000, thin_wait_us=3000)
        rows[2].update(frame_us=100001, submission_wait_us=42000, thin_wait_us="", pso_wait_us=0)
        result = summarize(rows, 0, 10)
        self.assertEqual(result["frames_over_100ms"], 1)
        self.assertEqual(result["worst_frame_elapsed_us"], 20000)
        self.assertEqual(result["worst_frame_submission_wait_ms"], 42)
        self.assertEqual(result["worst_frame_pso_wait_ms"], 0)
        self.assertEqual(result["thin_wait_mean_ms"], 3)
        self.assertNotIn("worst_frame_thin_wait_ms", result)

    def test_sparse_heapfeed_timings(self):
        rows = list(frames())
        rows[0]["heapfeed_us"] = 50000
        rows[1]["heapfeed_us"] = 300
        rows[2]["heapfeed_us"] = ""
        rows[3]["heapfeed_us"] = 700
        self.assertEqual(summarize(rows, 0, 10)["heapfeed_mean_ms"], 0.5)
        self.assertNotIn("heapfeed_mean_ms", summarize(frames(), 0, 10))

    def test_scene_workload_and_frame_budget(self):
        rows = list(frames())
        for i, row in enumerate(rows):
            row.update(mesh_batches_total=1000 + 2 * i,
                       mesh_batch_items_total=10000 + 32 * i,
                       mesh_scoped_barriers_total=0)
        rows[101]["frame_us"] = 33333
        rows[102]["frame_us"] = 33334
        rows[102]["mesh_batch_items_total"] += 4
        result = summarize(rows, 1, 1.02)
        self.assertEqual(result["over_30fps_budget_pct"], 50)
        self.assertEqual(result["mesh_batches_per_frame"], 2)
        self.assertEqual(result["mesh_items_per_batch"], 17)
        self.assertEqual(result["mesh_scoped_barriers_per_frame"], 0)
        self.assertNotIn("dropped_draws_per_frame", result)

    def test_incomplete_or_reset_mesh_totals(self):
        rows = list(frames())
        for row in rows:
            row.update(mesh_batches_total=1, mesh_batch_items_total=10)
        self.assertNotIn("mesh_items_per_batch", summarize(rows, 0, 10))
        rows[2]["mesh_batch_items_total"] = ""
        self.assertNotIn("mesh_batch_items_per_frame", summarize(rows, 0, 10))
        rows[3]["mesh_batches_total"] = 0
        with self.assertRaisesRegex(ValueError, "mesh_batches_total"):
            summarize(rows, 0, 10)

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


class PhaseStats(unittest.TestCase):
    @staticmethod
    def row(second, n, ms, phase="copy"):
        return dict(elapsed_us=second * 1000000, frames=n, phase=phase, ms_per_frame=ms)

    def test_only_full_reports_weighted_by_frames(self):
        rows = [self.row(1, 100, 99), self.row(3, 100, 99),
                self.row(4, 10, 2), self.row(4, 10, 7, "mesh"),
                self.row(5, 30, 4), self.row(6, 100, 99)]
        result = summarize_phases(rows, 2, 5)
        self.assertEqual(result["reports"], 2)
        self.assertEqual(result["frames"], 40)
        self.assertEqual(result["phases"]["copy"], dict(mean_ms=3.5, frames=40))
        self.assertEqual(result["phases"]["mesh"], dict(mean_ms=7, frames=10))

    def test_rejects_incomplete_or_inconsistent_reports(self):
        first = self.row(1, 10, 2)
        second = self.row(2, 10, 3)
        for rows in ([first], [first, second, second], [second, first],
                     [first, second, self.row(2, 3, 1, "mesh")],
                     [first, self.row(2, 0, 1)], [first, self.row(2, 1, "nan")]):
            with self.assertRaises(ValueError):
                summarize_phases(rows, 0, 3)
