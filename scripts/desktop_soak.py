"""Report native UI callbacks and Windows process samples from the opt-in probe.

Intervals measure the app's own cadence. They cannot establish that the monitor
presented every frame. Memory deltas include the app's caches.
"""
import json
import sys
from pathlib import Path
from statistics import median
from typing import Sequence


def _ms(values: list[int], percentile: int) -> float | None:
    if not values:
        return None
    rank = (len(values) * percentile + 99) // 100
    return sorted(values)[rank - 1] / 1000


def frame_stats(samples: Sequence[Sequence[int | str]], view: str | None = None) -> dict[str, int | float | None]:
    frame = -1
    start = -1
    last = -1
    page = ""
    intervals: list[int] = []
    warm: list[int] = []
    draws: list[int] = []
    for row in samples:
        number, name, at, duration = row
        if not (isinstance(name, str) and isinstance(number, int)
                and isinstance(at, int) and isinstance(duration, int)):
            raise ValueError("Invalid UI sample")
        if at < last or number < frame or min(at, number, duration) < 0:
            raise ValueError("Non-monotonic UI sample")
        last = at
        if number == frame:
            if name != page:
                raise ValueError("Two screens in a single frame")
            if view is None or view == name:
                draws[-1] += duration
            continue
        if view is None or view == name:
            draws.append(duration)
            if frame >= 0 and (view is None or page == name):
                intervals.append(at - start)
                # Keep the first view cycle in the totals and report the steady loop separately.
                if start >= 30_000_000:
                    warm.append(at - start)
        frame, page, start = number, name, at
    total = sum(intervals)
    return {
        "frames": len(draws),
        "fps": round(len(intervals) * 1_000_000 / total, 2) if total else None,
        "interval_p95_ms": _ms(intervals, 95),
        "interval_max_ms": _ms(intervals, 100),
        "ui_p50_ms": _ms(draws, 50),
        "ui_p95_ms": _ms(draws, 95),
        "ui_max_ms": _ms(draws, 100),
        "warm_interval_max_ms": max(warm) / 1000 if warm else None,
        "warm_gaps_50ms": sum(gap >= 50_000 for gap in warm),
        "gaps_50ms": sum(gap >= 50_000 for gap in intervals),
        "gaps_250ms": sum(gap >= 250_000 for gap in intervals),
        "gaps_1s": sum(gap >= 1_000_000 for gap in intervals),
    }


def resource_stats(samples: Sequence[Sequence[int]], threads: int) -> dict[str, float]:
    if len(samples) < 2 or threads <= 0:
        raise ValueError("Missing process samples")
    for previous, current in zip(samples, samples[1:]):
        if current[0] <= previous[0] or current[2] < previous[2]:
            raise ValueError("Invalid process counters")
    us = samples[-1][0] - samples[0][0]
    ticks = samples[-1][2] - samples[0][2]
    memory = [row[1] for row in samples]
    result = {
        "seconds": round(us / 1e6, 2),
        "machine_cpu_percent": round(10 * ticks / (us * threads), 2),
        "start_private_mib": round(memory[0] / 2**20, 2),
        "end_private_mib": round(memory[-1] / 2**20, 2),
        "max_private_mib": round(max(memory) / 2**20, 2),
        "private_delta_mib": round((memory[-1] - memory[0]) / 2**20, 2),
    }
    if us >= 180_000_000:
        first = [m for t, m, _ in samples if 60_000_000 <= t - samples[0][0] < 120_000_000]
        last = [m for t, m, _ in samples if samples[-1][0] - t < 60_000_000]
        if len(first) >= 30 and len(last) >= 30:
            baseline, final = median(first), median(last)
            result.update({
                "warm_private_mib": round(baseline / 2**20, 2),
                "final_minute_private_mib": round(final / 2**20, 2),
                "warm_delta_mib": round((final - baseline) / 2**20, 2),
            })
    return result


def slow_draw_stats(
    frames: Sequence[Sequence[int | str]], samples: Sequence[Sequence[object]],
) -> dict[str, int]:
    """Count the longest measured phase per slow draw, including extra layout passes."""
    expected = [(n, duration) for n, _, _, duration in frames
                if isinstance(duration, int) and duration >= 33_000]
    phases = ("frame", "refresh", "settings", "services", "view", "dialogs")
    counts: dict[str, int] = {}
    for (number, duration), row in zip(expected, samples, strict=True):
        recorded, entries = row
        if recorded != number or not isinstance(entries, list):
            raise ValueError("Phase samples are out of sequence")
        times: dict[str, int] = {}
        for name, entry in zip(phases, entries, strict=True):
            if (not isinstance(entry, list) or len(entry) != 2 or entry[0] != name
                    or not isinstance(entry[1], int) or entry[1] < 0):
                raise ValueError("Invalid UI phase")
            times[name] = entry[1]
        if not 0 < sum(times.values()) <= duration:
            raise ValueError("Phase times do not match the draw")
        longest = max(times, key=times.__getitem__)
        counts[longest] = counts.get(longest, 0) + 1
    return counts


def main(path: Path) -> None:
    capture = json.loads(path.read_text(encoding="utf-8-sig"))
    frames = capture["frames"]
    if not capture["finished"] or not frames or capture["writes"] == 0:
        raise ValueError("Interrupted or idle native probe")
    print(json.dumps({
        "workload": capture["workload"],
        "writes": capture["writes"],
        "locks": capture["locks"],
        "ui": frame_stats(frames),
        "slow_draw_phases": slow_draw_stats(frames, capture["slow_draws"])
            if "slow_draws" in capture else None,
        "views": {name: frame_stats(frames, name) for name in sorted({row[1] for row in frames})},
        "process": resource_stats(capture["samples"], capture["threads"]),
    }, indent=2))


if __name__ == "__main__":
    main(Path(sys.argv[1]))
