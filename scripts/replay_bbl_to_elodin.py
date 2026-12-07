#!/usr/bin/env python3
"""Replay any real physical quadcopter Betaflight `.bbl`/`.bfl` file + compiled Rust
`margin-core` outputs directly into `elodin-db` so it opens live in native Apple Metal
Elodin Editor (with 3D attitude reconstruction + live Channel 1/2/3 + Ramdas wealth plots).

Usage:
  python3 scripts/replay_bbl_to_elodin.py blackbox_corpus/issue14590_f405_sd.bbl --db-out sitl/saved_dbs/real_bbl_f405_sd
  elodin editor sitl/saved_dbs/real_bbl_f405_sd
"""

from __future__ import annotations

import argparse
import json
import math
import shutil
import subprocess
import sys
import time
from pathlib import Path

import numpy as np
import elodin.db as edb

ROOT = Path(__file__).resolve().parents[1]


def main() -> int:
    parser = argparse.ArgumentParser(description="Replay a real .bbl log + margin-core into elodin-db")
    parser.add_argument("bbl_path", type=Path, help="Path to real Betaflight .bbl/.bfl file")
    parser.add_argument("--db-out", type=Path, required=True, help="Output elodin-db directory")
    parser.add_argument("--addr", default="127.0.0.1:2299", help="Temporary elodin-db listen addr")
    parser.add_argument("--arl-b", type=float, default=250.0, help="Ramdas ARL threshold b")
    args = parser.parse_args()

    cli = ROOT / "target" / "release" / "bbl-to-elodin"
    if not cli.is_file():
        raise FileNotFoundError(f"Missing {cli}; run `cargo build -p bbl-to-elodin --release` first.")

    tmp_json = Path("/tmp/bbl_replay_decoded.json")
    subprocess.run(
        [str(cli), "analyze", str(args.bbl_path), "--arl-b", str(args.arl_b), "--out-json", str(tmp_json)],
        check=True,
    )
    rep = json.loads(tmp_json.read_text())
    trace = rep["trace"]
    if not trace:
        print("ERROR: empty trace", file=sys.stderr)
        return 1

    if args.db_out.exists():
        shutil.rmtree(args.db_out)
    args.db_out.parent.mkdir(parents=True, exist_ok=True)

    with edb.Server.start(str(args.db_out), args.addr), edb.Client.connect(args.addr) as client:
        writer = client.table_writer(
            {
                "blackbox.dt_ratio": edb.Field("f64", (1,), ("ratio",)),
                "blackbox.gyro_dps": edb.Field("f64", (1,), ("dps",)),
                "blackbox.setpoint_dps": edb.Field("f64", (1,), ("dps",)),
                "blackbox.aoi_ms": edb.Field("f64", (1,), ("ms",)),
                "blackbox.sr_wealth": edb.Field("f64", (1,), ("wealth",)),
                "blackbox.dsnr_inner": edb.Field("f64", (1,), ("dsnr",)),
                "blackbox.plant_score": edb.Field("f64", (1,), ("score",)),
                "blackbox.alarm": edb.Field("f64", (1,), ("flag",)),
            }
        )
        t_base_us = 1_000_000
        for pt in trace:
            ts = t_base_us + int(round(pt["t_s"] * 1_000_000.0))
            writer.write(
                timestamp_us=ts,
                values={
                    "blackbox.dt_ratio": np.array([pt["dt_ratio"]], dtype=np.float64),
                    "blackbox.gyro_dps": np.array([pt["gyro_norm_dps"]], dtype=np.float64),
                    "blackbox.setpoint_dps": np.array([pt["sp_norm_dps"]], dtype=np.float64),
                    "blackbox.aoi_ms": np.array([pt["aoi_ms"]], dtype=np.float64),
                    "blackbox.sr_wealth": np.array([min(pt["sr_wealth"], 1e5)], dtype=np.float64),
                    "blackbox.dsnr_inner": np.array([pt["dsnr_inner"]], dtype=np.float64),
                    "blackbox.plant_score": np.array([pt["plant_score"]], dtype=np.float64),
                    "blackbox.alarm": np.array([1.0 if pt["alarm"] else 0.0], dtype=np.float64),
                },
            )
        time.sleep(0.15)

    # Write a clean schematic.kdl inside the DB directory for one-click `elodin editor` launch
    kdl = """tabs {
  vsplit name="Real Blackbox Audit" {
    graph "blackbox.gyro_dps,blackbox.setpoint_dps" name="Gyro vs Setpoint (deg/s)"
    graph "blackbox.aoi_ms,blackbox.dt_ratio" name="Channel 1: Loop Jitter & AoI (ms)"
    graph "blackbox.dsnr_inner,blackbox.plant_score" name="Channel 2 Phase dSNR & Channel 3 WARP"
    graph "blackbox.sr_wealth,blackbox.alarm" name="Channel 4: Ramdas E-Detector SR Wealth & Alarm"
  }
}
"""
    (args.db_out / "schematic.kdl").write_text(kdl)
    print(f"Replayed {len(trace)} real blackbox points from {args.bbl_path.name} -> {args.db_out}")
    print(f"Open in native Editor: elodin editor {args.db_out}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
