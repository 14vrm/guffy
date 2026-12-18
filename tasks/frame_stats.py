"""Summarize an explicitly selected scene from VICTORY_BENCH_CSV."""
import argparse
import csv
import json
import math
import statistics


def summarize(rows, start, end):
    if not 0 <= start < end:
        raise ValueError("expected 0 <= start < end in seconds")
    times = []
    samples = []
    previous = None
    for row in rows:
        elapsed = int(row["elapsed_us"])
        if elapsed > end * 1_000_000:
            break
        before, previous = previous, row
        # Both endpoints must be in the scene. The first sample includes startup.
        if before is None or int(before["elapsed_us"]) < start * 1_000_000:
            continue
        if elapsed <= int(before["elapsed_us"]) or row["window"] != before["window"]:
            raise ValueError("expected one window with increasing timestamps")
        for key, expected in (("native_present_ok_total", 1),
                              ("generated_present_ok_total", 0),
                              ("present_nonzero_total", 0)):
            if int(row[key]) - int(before[key]) != expected:
                raise ValueError(f"unexpected {key} change at {elapsed} us")
        duration = int(row["frame_us"])
        if duration <= 0:
            raise ValueError("invalid frame duration")
        times.append(duration / 1000)
        samples.append(row)
    if not times:
        raise ValueError("no complete frame intervals in scene")
    times.sort()
    n = len(times)

    def low(fraction):
        return 1000 / statistics.mean(times[-math.ceil(n * fraction):])

    result = dict(frames=n, seconds=sum(times) / 1000,
                  fps=1000 / statistics.mean(times),
                  low_1_fps=low(.01), low_01_fps=low(.001),
                  median_ms=statistics.median(times),
                  p95_ms=times[math.ceil(n * .95) - 1],
                  p99_ms=times[math.ceil(n * .99) - 1],
                  worst_ms=times[-1])
    for key in ("submission_prepare_us", "submission_wait_us", "pso_wait_us",
                "present_call_us", "pacer_wait_us"):
        values = [int(r[key]) for r in samples if r.get(key) not in (None, "")]
        if values:
            result[key[:-3] + "_mean_ms"] = statistics.mean(values) / 1000
    # Several recorders can wait for the same pipeline concurrently.
    # Count affected presents and measure their observed duration directly.
    waits = [(int(r["pso_wait_us"]), int(r["frame_us"])) for r in samples
             if r.get("pso_wait_us") not in (None, "")]
    if waits:
        result["pso_samples"] = len(waits)
        result["pso_wait_frames"] = sum(wait > 0 for wait, _ in waits)
        result["pso_wait_peak_aggregate_ms"] = max(wait for wait, _ in waits) / 1000
        for waiting, label in ((True, "with"), (False, "without")):
            durations = [frame for wait, frame in waits if (wait > 0) == waiting]
            if durations:
                result[f"worst_frame_{label}_pso_wait_ms"] = max(durations) / 1000
    for key in ("local_used_bytes", "shared_used_bytes"):
        values = [int(r[key]) for r in samples if r.get(key) not in (None, "")]
        if values:
            result[key[:-6] + "_peak_gib"] = max(values) / 2**30
    return {k: round(v, 4) for k, v in result.items()}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("csv", type=argparse.FileType("r"))
    parser.add_argument("start", type=float, help="scene start in elapsed seconds")
    parser.add_argument("end", type=float, help="scene end in elapsed seconds")
    args = parser.parse_args()
    print(json.dumps(summarize(csv.DictReader(args.csv), args.start, args.end), indent=2))
