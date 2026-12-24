"""Detect likely stalls in one-second Vodka title and GPU samples."""

import argparse
import csv
import json
import re
import subprocess
import time
from collections import Counter
from pathlib import Path


def episodes(rows):
    """Require a frozen title and at least four consecutive idle samples."""
    last = start = previous = event = None
    totals = Counter()
    idle = 0
    for row in rows:
        stamp = time.strptime(row["time"], "%H:%M:%S")
        now = stamp.tm_hour * 3600 + stamp.tm_min * 60 + stamp.tm_sec
        key = row["fps"], row["ms"], row["draws"]
        gap = last is None or not 0 < (now - last) % 86400 <= 2
        # Low-draw loading screens can repeat identical stats at the frame cap.
        gameplay = all(key) and int(row["draws"]) >= 100
        changed = key != previous or not gameplay
        busy = not row["gpu_pct"] or float(row["gpu_pct"]) > 5
        if gap or changed or busy:
            if event:
                yield dict(event, ended=row["time"], samples=idle,
                           reason="gap" if gap else "activity", totals=dict(totals))
            event = None
            totals.clear()
            start, idle = row, 0
        last, previous = now, key
        if not gameplay or busy:
            continue
        idle += 1
        totals.update(row.get("delta", {}))
        if idle == 4:
            event = {"title_since": start["time"], "detected": row["time"],
                     "sample": row}
            yield event
    if event:
        yield dict(event, ended=None, samples=idle, reason="end", totals=dict(totals))


def read(path):
    try:
        return path.read_text(errors="replace")
    except OSError:
        return ""


def memory_sample(proc, gpu):
    """Keep instantaneous readings separate from cumulative fault and I/O deltas."""
    values = {}
    for path, fields in (
        (proc / "status", {"VmRSS": "rss_kib", "VmSwap": "swap_kib", "RssFile": "file_rss_kib"}),
        (proc.parent / "meminfo", {"MemAvailable": "available_kib", "SwapFree": "swap_free_kib"}),
    ):
        for name, value in re.findall(r"^(\w+):[ \t]+(\d+) kB$", read(path), re.M):
            if name in fields:
                values[fields[name]] = int(value)
    for pool in ("vram", "gtt"):
        value = read(gpu.parent / f"mem_info_{pool}_used").strip()
        if value.isdecimal():
            values[pool + "_bytes"] = int(value)
    return values


def counters(proc):
    result = {}
    fields = read(proc / "stat").rpartition(") ")[2].split()
    if len(fields) >= 10:
        result["major_faults"] = int(fields[9])
    for key, value in re.findall(r"^(pswpin|pswpout) (\d+)$", read(proc.parent / "vmstat"), re.M):
        result[f"system_{key}_pages"] = int(value)
    for resource in ("memory", "io"):
        pressure = read(Path("/proc/pressure") / resource)
        for kind, total in re.findall(r"^(some|full) .*total=(\d+)", pressure, re.M):
            result[f"system_{resource}_{kind}_us"] = int(total)
    for key, value in re.findall(r"^(read_bytes|write_bytes): (\d+)", read(proc / "io"), re.M):
        result[key] = int(value)
    return result


def monitor(proc, gpu):
    previous = {}
    while proc.exists():
        started = time.monotonic()
        try:
            title = subprocess.run(
                ["xdotool", "search", "--onlyvisible", "--pid", proc.name,
                 "--all", "--name", "^Americas.*vodka", "getwindowname"],
                capture_output=True, text=True, timeout=1, check=False,
            ).stdout
        except subprocess.TimeoutExpired:
            title = ""
        match = re.search(r"(\d+) fps ([\d.]+) ms/frame (\d+) draws", title)
        fps, ms, draws = match.groups() if match else ("", "", "")
        current = counters(proc)
        delta = {k: v - previous[k] for k, v in current.items() if k in previous}
        previous = current
        yield dict(time=time.strftime("%H:%M:%S"), fps=fps, ms=ms, draws=draws,
                   gpu_pct=read(gpu).strip(), delta=delta)
        time.sleep(max(0, 1 - (time.monotonic() - started)))


def frame_activity(proc, gpu, frames):
    """Track the benchmark writer independently of X11 or Wayland."""
    previous = {}
    last_size = last_change = None
    next_detail = 3
    while proc.exists():
        now = time.monotonic()
        try:
            size = frames.stat().st_size
        except FileNotFoundError:
            size = None
        if not size or size != last_size:
            last_change = now
            next_detail = 3
        last_size = size
        current = counters(proc)
        delta = {k: v - previous[k] for k, v in current.items() if k in previous}
        previous = current
        idle = round(now - last_change, 2)
        row = dict(epoch=time.time(), csv_bytes=size, unchanged_s=idle,
                   gpu_pct=read(gpu).strip(), delta=delta, memory=memory_sample(proc, gpu))
        # The runtime flushes once a second. Sample waits only on longer gaps.
        if idle >= 3:
            waits = {path.parent: read(path).strip() or "unknown"
                     for path in (proc / "task").glob("*/wchan")}
            row["waits"] = dict(Counter(waits.values()))
            if idle >= next_detail:
                # Linux TIDs differ from Wine thread IDs. Keep names and
                # cumulative CPU ticks to distinguish a spin from a sleep.
                threads = {}
                for task, wait in waits.items():
                    stat = read(task / "stat").rpartition(") ")[2].split()
                    entry = dict(name=read(task / "comm").rstrip(), wait=wait)
                    if len(stat) >= 13 and stat[11].isdigit() and stat[12].isdigit():
                        entry.update(state=stat[0], cpu_ticks=int(stat[11]) + int(stat[12]))
                    threads[task.name] = entry
                row["threads"] = threads
                next_detail = idle + 10
        yield row
        time.sleep(max(0, 1 - (time.monotonic() - now)))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    source = parser.add_mutually_exclusive_group(required=True)
    source.add_argument("--csv", type=Path)
    source.add_argument("--pid", type=int)
    parser.add_argument("--gpu", type=Path, help="Path to gpu_busy_percent")
    parser.add_argument("--frames", type=Path,
                        help="with --pid, sample benchmark CSV progress instead of the X11 title")
    args = parser.parse_args()
    if args.frames and not args.pid:
        parser.error("--frames requires --pid")
    if args.csv:
        with args.csv.open(newline="") as stream:
            for event in episodes(csv.DictReader(stream)):
                print(json.dumps(event))
        return
    if not args.gpu or not args.gpu.is_file():
        parser.error("live monitoring requires --gpu pointing to gpu_busy_percent")
    proc = Path("/proc") / str(args.pid)
    if not proc.exists():
        parser.error("process missing")
    if args.frames:
        for row in frame_activity(proc, args.gpu, args.frames):
            print(json.dumps(row), flush=True)
        return
    for event in episodes(monitor(proc, args.gpu)):
        if "ended" in event:
            print(json.dumps(event), flush=True)
            continue
        waits = Counter(read(path).strip() or "unknown"
                        for path in (proc / "task").glob("*/wchan"))
        print(json.dumps(dict(event, waits=waits)), flush=True)


if __name__ == "__main__":
    main()
