#!/usr/bin/env python3
"""Verify compiled Rust `aleph-margin-guard` native Impeller2 binary TCP round-trip against unmodified `elodin-db v0.22.0`."""

from __future__ import annotations

import json
import math
import shutil
import subprocess
import tempfile
import threading
import time
from pathlib import Path

import elodin.db as edb
import numpy as np

ROOT = Path(__file__).resolve().parents[1]
BIN = ROOT / "target" / "release" / "aleph-margin-guard"
OUT = ROOT / "evidence" / "rust_impeller_live_audit.json"


def run_mode(port: int, drain_latest: bool, stall_ms: int) -> dict:
    addr = f"127.0.0.1:{port}"
    db_dir = Path(tempfile.mkdtemp(prefix=f"rust_impeller_{port}_"))
    stop = threading.Event()
    ready = threading.Event()

    def pub() -> None:
        with edb.Client.connect(addr) as c:
            w = c.table_writer(
                {
                    "imu.gyro": edb.Field("f32", (3,), ("x", "y", "z")),
                    "imu.capture_us": edb.Field("u64", (1,), ("us",)),
                    "imu.seq": edb.Field("u64", (1,), ("n",)),
                }
            )
            t0 = time.perf_counter()
            seq = 0
            while not stop.is_set():
                t_rel = seq / 770.0
                now_us = time.time_ns() // 1_000
                w.write(
                    timestamp_us=now_us,
                    values={
                        "imu.gyro": np.array(
                            [0.5 * math.sin(9.0 * t_rel), 0.3 * math.cos(7.0 * t_rel), 0.1],
                            dtype=np.float32,
                        ),
                        "imu.capture_us": np.array([now_us], dtype=np.uint64),
                        "imu.seq": np.array([seq], dtype=np.uint64),
                    },
                )
                seq += 1
                if seq == 25:
                    ready.set()
                rem = t0 + seq / 770.0 - time.perf_counter()
                if rem > 0.0002:
                    time.sleep(rem)

    with edb.Server.start(str(db_dir / "db"), addr):
        th = threading.Thread(target=pub, daemon=True)
        th.start()
        ready.wait(timeout=5.0)
        args = [
            str(BIN),
            "--db-addr",
            addr,
            "--max-ticks",
            "650",
            "--inject-stall-ms",
            str(stall_ms),
            "--drain-latest" if drain_latest else "--stock-fifo",
        ]
        res = subprocess.run(args, capture_output=True, text=True, timeout=15, check=True)
        with edb.Client.connect(addr) as chk:
            comps = sorted(chk.components().keys())
            _, aoi_vals = chk.time_series("margin.aoi_ms", 0, (1 << 62))
        stop.set()
        th.join(timeout=2.0)

    shutil.rmtree(db_dir, ignore_errors=True)
    report = json.loads(res.stdout)
    report["db_components_verified"] = comps
    report["db_written_aoi_rows"] = int(len(aoi_vals))
    report["db_written_max_aoi_ms"] = round(float(aoi_vals.max()), 2) if len(aoi_vals) else 0.0
    return report


def main() -> None:
    fifo = run_mode(2610, drain_latest=False, stall_ms=300)
    fixed = run_mode(2620, drain_latest=True, stall_ms=300)
    assert fifo["frames_processed"] == 650 and fifo["alarmed"] and fifo["dominant_cause"] == "TIMING_STALE_DRIFT"
    assert fixed["stale_frames_skipped"] >= 100 and fixed["db_written_aoi_rows"] == 650
    assert fixed["max_aoi_ms"] < 15.0

    summary = {
        "provenance": "elodin_db_replay_measured",
        "daemon_binary": "crates/aleph-margin-guard (zero-dependency Impeller2 v0.22.0 TCP)",
        "imu_rate_hz": 770.0,
        "stall_injected_ms": 300,
        "stock_fifo_run": fifo,
        "drain_latest_run": fixed,
    }
    OUT.write_text(json.dumps(summary, indent=2) + "\n")
    print(
        f"Wrote {OUT}: stock_fifo max_aoi={fifo['max_aoi_ms']} ms ({fifo['dominant_cause']}) vs "
        f"drain_latest skipped={fixed['stale_frames_skipped']} max_aoi={fixed['max_aoi_ms']} ms ({fixed['dominant_cause']})"
    )


if __name__ == "__main__":
    main()
