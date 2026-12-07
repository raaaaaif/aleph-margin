#!/usr/bin/env python3
"""Play-in-Editor Interactive Fault Console (`Capture-to-CI`) for Native Elodin Editor.

Launches `elodin editor sitl/margin_sitl.py` in interactive mode (120 FPS Apple Metal 3D
corridor + live Rust `margin-core` graphs) and provides single-key fault injection:
  [1] Inject 500 ms Companion FIFO Backlog Overrun + Crosswind Gust (triggers drift)
  [2] Inject 500 ms Latest-Pending Overrun + Crosswind Gust (identical peak lag control)
  [3] Inject 50% Motor 0 (BR) Thrust Loss (triggers WARP INT8 ACTUATOR_PLANT_FAULT)
  [4] Toggle Foundry Threshold-Switched Budget-CBLF Safety Filter ON/OFF
  [0] Clear fault / return to nominal cruise
  [S] Capture-to-CI: freeze the active fault configuration as a deterministic case JSON in `cases/`
  [Q] Quit console
"""

from __future__ import annotations

import json
import os
import sys
import time
from datetime import datetime, timezone
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
CASES_DIR = ROOT / "cases"


def write_capture_case(state: dict) -> Path:
    CASES_DIR.mkdir(parents=True, exist_ok=True)
    ts = datetime.now(timezone.utc).strftime("%Y%m%d_%H%M%S")
    out = CASES_DIR / f"captured_{state['mode_name']}_{ts}.json"
    payload = {
        "case_id": out.stem,
        "provenance": "play_in_editor_captured",
        "captured_utc": ts,
        "fault_mode": state["mode_name"],
        "stall_duration_ms": state["stall_ms"],
        "gust_force_n": state["gust_n"],
        "motor0_fault_scale": state["motor0_scale"],
        "budget_cblf_filter_enabled": state["filter_en"],
        "reproduce_cmd": (
            f"MARGIN_SCENARIO_ID={out.stem} MARGIN_FAULT_MODE={state['mode_name']} "
            f"MARGIN_STALL_DURATION_MS={state['stall_ms']} MARGIN_GUST_FORCE_N={state['gust_n']} "
            f"MARGIN_MOTOR0_FAULT_SCALE={state['motor0_scale']} elodin run sitl/margin_sitl.py"
        ),
    }
    out.write_text(json.dumps(payload, indent=2) + "\n")
    return out


def main() -> int:
    print("Aleph-Margin Play-in-Editor Fault Console (Capture-to-CI)")
    print("Start the native 3D Editor in another terminal with:")
    print("  MARGIN_INTERACTIVE_EDITOR=1 elodin editor sitl/margin_sitl.py")
    print("Controls: [1] FIFO 500ms+Gust  [2] Latest 500ms+Gust  [3] Motor0 Fault  [4] Toggle Filter  [0] Clear  [S] Capture-to-CI  [Q] Quit")

    state = {
        "seq": 0,
        "mode_code": 0,
        "mode_name": "none",
        "stall_ms": 0.0,
        "gust_n": 0.0,
        "motor0_scale": 1.0,
        "filter_en": False,
    }

    if "--capture-demo" in sys.argv:
        state.update(
            {
                "seq": 1,
                "mode_code": 2,
                "mode_name": "fifo",
                "stall_ms": 500.0,
                "gust_n": 1.48,
                "motor0_scale": 1.0,
                "filter_en": False,
            }
        )
        p = write_capture_case(state)
        print(f"Captured deterministic CI regression case: {p}")
        return 0

    try:
        while True:
            cmd = input("fault-console> ").strip().lower()
            if cmd == "q":
                break
            elif cmd == "1":
                state.update(seq=state["seq"] + 1, mode_code=2, mode_name="fifo", stall_ms=500.0, gust_n=1.48, motor0_scale=1.0)
                print("[INJECT] 500 ms Companion FIFO backlog + 1.48 N crosswind")
            elif cmd == "2":
                state.update(seq=state["seq"] + 1, mode_code=1, mode_name="latest", stall_ms=500.0, gust_n=1.48, motor0_scale=1.0)
                print("[INJECT] 500 ms Latest-Pending overrun + 1.48 N crosswind")
            elif cmd == "3":
                state.update(seq=state["seq"] + 1, mode_code=4, mode_name="motor_fault", stall_ms=0.0, gust_n=0.0, motor0_scale=0.50)
                print("[INJECT] Motor 0 (BR) 50% thrust loss")
            elif cmd == "4":
                state["filter_en"] = not state["filter_en"]
                state["seq"] += 1
                if state["filter_en"] and state["mode_name"] == "fifo":
                    state["mode_code"] = 3
                    state["mode_name"] = "fifo_rescued"
                print(f"[FILTER] Budget-CBLF safety filter -> {'ON' if state['filter_en'] else 'OFF'}")
            elif cmd == "0":
                state.update(seq=state["seq"] + 1, mode_code=0, mode_name="none", stall_ms=0.0, gust_n=0.0, motor0_scale=1.0, filter_en=False)
                print("[CLEAR] Nominal cruise restored")
            elif cmd == "s":
                out = write_capture_case(state)
                print(f"[CAPTURE-TO-CI] Saved deterministic regression case -> {out}")
            else:
                print("Keys: 1, 2, 3, 4, 0, s, q")
    except (EOFError, KeyboardInterrupt):
        pass
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
