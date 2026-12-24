"""Summarize an explicitly selected scene from VICTORY_BENCH_CSV."""
import argparse
import csv
import itertools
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
        if not samples:
            baseline = before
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
                  worst_ms=times[-1],
                  frames_over_100ms=sum(t > 100 for t in times),
                  over_30fps_budget_pct=100 * sum(t > 1000 / 30 for t in times) / n)
    # Cumulative recording counters include startup and can predate the scene.
    # Use the same endpoints as the native-present check. Older CSVs may
    # lack columns, and absent readings are not measurements of zero.
    totals = {}
    for key in ("mesh_batches", "mesh_batch_items", "mesh_scoped_barriers",
                "mesh_slot_reused", "dropped_draws"):
        field = key + "_total"
        values = [int(r[field]) for r in itertools.chain((baseline,), samples)
                  if r.get(field) not in (None, "")]
        if len(values) != n + 1:
            continue
        if any(a > b for a, b in zip(values, values[1:])):
            raise ValueError(f"counter reset in {field}")
        totals[key] = values[-1] - values[0]
        result[key + "_per_frame"] = totals[key] / n
    if totals.get("mesh_batches") and "mesh_batch_items" in totals:
        result["mesh_items_per_batch"] = totals["mesh_batch_items"] / totals["mesh_batches"]
    # Keep all timings on the same slow frame. Worker waits can overlap.
    worst = max(samples, key=lambda row: int(row["frame_us"]))
    result["worst_frame_elapsed_us"] = int(worst["elapsed_us"])
    for key in ("submission_prepare_us", "submission_wait_us", "thin_wait_us", "pso_wait_us",
                "present_call_us", "pacer_wait_us", "heapfeed_us"):
        values = [int(r[key]) for r in samples if r.get(key) not in (None, "")]
        if values:
            result[key[:-3] + "_mean_ms"] = statistics.mean(values) / 1000
        if worst.get(key) not in (None, ""):
            result["worst_frame_" + key[:-3] + "_ms"] = int(worst[key]) / 1000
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


def summarize_phases(rows, start, end):
    """Weight per-frame GPU timings by the frames in each complete report."""
    if not 0 <= start < end:
        raise ValueError("expected 0 <= start < end in seconds")
    previous = None
    totals = {}
    reports = frames = 0
    for elapsed, group in itertools.groupby(rows, lambda r: int(r["elapsed_us"])):
        if elapsed > end * 1_000_000:
            break
        if previous is not None and elapsed <= previous:
            raise ValueError("expected increasing GPU report timestamps")
        begin, previous = previous, elapsed
        # The first interval has no known start. Exclude partial intervals.
        if begin is None or begin < start * 1_000_000:
            continue
        seen = set()
        count = None
        for row in group:
            name = row["phase"]
            n = int(row["frames"])
            ms = float(row["ms_per_frame"])
            if n <= 0 or count not in (None, n) or name in seen or not math.isfinite(ms) or ms < 0:
                raise ValueError(f"invalid GPU phase report at {elapsed} us")
            count = n
            seen.add(name)
            weighted, samples = totals.get(name, (0, 0))
            totals[name] = weighted + ms * n, samples + n
        reports += 1
        frames += count
    if not reports:
        raise ValueError("no complete GPU reporting intervals in scene")
    # Phases can be absent from a report. Never treat missing data as zero.
    timings = {name: dict(mean_ms=round(weighted / samples, 4), frames=samples)
               for name, (weighted, samples) in totals.items()}
    return dict(reports=reports, frames=frames, phases=timings)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("csv", type=argparse.FileType("r"))
    parser.add_argument("start", type=float, help="scene start in elapsed seconds")
    parser.add_argument("end", type=float, help="scene end in elapsed seconds")
    parser.add_argument("--phases", type=argparse.FileType("r"),
                        help="matching VICTORY_CARD_TIMES phases CSV")
    args = parser.parse_args()
    result = summarize(csv.DictReader(args.csv), args.start, args.end)
    if args.phases:
        result["gpu"] = summarize_phases(csv.DictReader(args.phases), args.start, args.end)
    print(json.dumps(result, indent=2))
