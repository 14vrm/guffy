import unittest
from pathlib import Path
from tempfile import TemporaryDirectory

from tasks.stall_watch import counters, episodes


def sample(second, gpu="0", fps="18"):
    return dict(time=f"12:00:{second:02d}", fps=fps, ms="55.5", draws="5328",
                gpu_pct=gpu, delta={"major_faults": 2})


class StallWatch(unittest.TestCase):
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
