#!/usr/bin/env python3
"""Sample CPU and RAM of every process whose command line contains PATTERN.

Sums the whole process tree (e.g. official Teams + all its WebView helpers),
so our client and the official one are measured the same way.

    scripts/procstats.py "Microsoft Teams.app" --seconds 60
    scripts/procstats.py target/release/msteams --seconds 60 --csv out.csv

CPU is % of one core, computed from cumulative CPU-time deltas (not ps's
decaying %cpu). RAM is resident set size, summed across processes.
"""
import argparse
import subprocess
import sys
import time


def cpu_seconds(t):
    # ps time formats: "MM:SS.ss", "HH:MM:SS", or "D-HH:MM:SS"
    days = 0
    if "-" in t:
        d, t = t.split("-", 1)
        days = int(d)
    secs = 0.0
    for part in t.split(":"):
        secs = secs * 60 + float(part)
    return days * 86400 + secs


def snapshot(pattern):
    out = subprocess.run(
        ["ps", "-axww", "-o", "pid=,rss=,time=,command="],
        capture_output=True, text=True, check=True,
    ).stdout
    procs = {}
    for line in out.splitlines():
        pid, rss, t, cmd = line.split(None, 3)
        if pattern in cmd and "procstats.py" not in cmd:
            procs[int(pid)] = (int(rss) * 1024, cpu_seconds(t))
    return procs


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("pattern")
    ap.add_argument("--seconds", type=float, default=30)
    ap.add_argument("--interval", type=float, default=1)
    ap.add_argument("--csv")
    a = ap.parse_args()

    prev, prev_t = snapshot(a.pattern), time.monotonic()
    if not prev:
        sys.exit(f"no process matches {a.pattern!r}")
    rows = []
    end = prev_t + a.seconds
    while time.monotonic() < end:
        time.sleep(a.interval)
        cur, now = snapshot(a.pattern), time.monotonic()
        # CPU time used since last sample by processes alive in both snapshots
        used = sum(max(0.0, cur[p][1] - prev[p][1]) for p in cur if p in prev)
        cpu = 100 * used / (now - prev_t)
        rss = sum(v[0] for v in cur.values())
        rows.append((round(now - (end - a.seconds), 1), cpu, rss, len(cur)))
        print(f"{rows[-1][0]:7.1f}s  cpu {cpu:6.1f}%  ram {rss / 2**20:8.1f} MB  procs {len(cur)}", flush=True)
        prev, prev_t = cur, now

    if not rows:
        return
    cpus = [r[1] for r in rows]
    rams = [r[2] / 2**20 for r in rows]
    print(f"\n{a.pattern}: {len(rows)} samples, {max(r[3] for r in rows)} processes")
    print(f"  CPU  avg {sum(cpus) / len(cpus):6.1f}%   max {max(cpus):6.1f}%")
    print(f"  RAM  avg {sum(rams) / len(rams):6.1f} MB  max {max(rams):6.1f} MB")
    if a.csv:
        with open(a.csv, "w") as f:
            f.write("t,cpu_pct,rss_bytes,procs\n")
            f.writelines(f"{t},{c:.2f},{r},{n}\n" for t, c, r, n in rows)


if __name__ == "__main__":
    main()
