#!/usr/bin/env python3
"""Bundle verified evidence JSONs and real sample blackbox files for the self-contained web/ WASM auditor."""

from __future__ import annotations

import json
import shutil
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
EVIDENCE = ROOT / "evidence"
WEB = ROOT / "web"


def main() -> None:
    (WEB / "data").mkdir(parents=True, exist_ok=True)
    (WEB / "samples").mkdir(parents=True, exist_ok=True)
    (WEB / "assets").mkdir(parents=True, exist_ok=True)

    sitl = json.loads((EVIDENCE / "sitl_campaigns.json").read_text())
    bbl = json.loads((EVIDENCE / "blackbox_pareto.json").read_text())
    edb = json.loads((EVIDENCE / "elodin_db_tcp_audit.json").read_text())
    m7 = json.loads((EVIDENCE / "cortex_m7_footprint.json").read_text())
    wcet = json.loads((EVIDENCE / "wcet_uma_bench.json").read_text())
    foundry = json.loads((EVIDENCE / "foundry_ablation_synthesis.json").read_text())
    formal = json.loads((EVIDENCE / "formal_safety_proof.json").read_text())
    rust_imp = json.loads((EVIDENCE / "rust_impeller_live_audit.json").read_text())

    # Build compact flight list (keeps trace points + metrics, drops redundant fields)
    compact_flights = []
    for f in bbl["flights"]:
        r = f["report"]
        compact_flights.append(
            {
                "id": f["id"],
                "filename": f["filename"],
                "category": f["category"],
                "source_ref": f["source_ref"],
                "description": f["description"],
                "sha256": r["sha256"],
                "bytes": r["bytes"],
                "header": r["header"],
                "frames_decoded": r["frames_decoded"],
                "duration_s": r["duration_s"],
                "max_gyro_dps": r["max_gyro_dps"],
                "dt_us_p50": r["dt_us_p50"],
                "dt_us_p99": r["dt_us_p99"],
                "max_dt_ratio": r["max_dt_ratio"],
                "overrun_frame_count": r["overrun_frame_count"],
                "frame_gap_events": r["frame_gap_events"],
                "margin_alarmed": r["margin_alarmed"],
                "margin_first_alarm_s": r["margin_first_alarm_s"],
                "margin_alarm_frame_pct": r["margin_alarm_frame_pct"],
                "margin_dominant_cause": r["margin_dominant_cause"],
                "max_sr_wealth": r["max_sr_wealth"],
                "min_dsnr_inner": r["min_dsnr_inner"],
                "max_est_lag_ms": r["max_est_lag_ms"],
                "max_plant_score": r["max_plant_score"],
                "max_aoi_ms": r["max_aoi_ms"],
                "trace_hash_hex": r["trace_hash_hex"],
                "baselines": r["baselines"],
                "trace": r["trace"],
            }
        )

    bundle = {
        "schema_version": 1,
        "cross_silicon_self_test": {
            "arl_threshold_b": 250.0,
            "ticks": 2000,
            "sample_hz": 800.0,
            "expected_native_arm64_hash_hex": "0xd93f768963de98e8",
        },
        "sitl": sitl,
        "elodin_db_tcp": edb,
        "blackbox": {
            "provenance": bbl["provenance"],
            "corpus_flights_evaluated": bbl["corpus_flights_evaluated"],
            "synthetic_logs_included": bbl["synthetic_logs_included"],
            "default_arl_threshold_b": bbl["default_arl_threshold_b"],
            "pareto_frontier": bbl["pareto_frontier"],
            "sitl_blackbox_parity": bbl["sitl_blackbox_parity"],
            "flights": compact_flights,
        },
        "cortex_m7": m7,
        "wcet_uma": wcet,
        "foundry": foundry,
        "formal_safety": formal,
        "rust_impeller_live": rust_imp,
        "samples": [
            {
                "id": "sitl_emitted_blackbox",
                "label": "Betaflight 2026.6.1 SITL stress (758 KB)",
                "path": "samples/sitl_emitted_blackbox.bfl",
                "expected_native_hash_hex": bbl["sitl_blackbox_parity"]["trace_hash_hex"],
                "kind": "sitl_lockstep_measured",
            },
            {
                "id": "decoder_run2",
                "label": "Real F7X2 freestyle 650 dps (3.3 MB)",
                "path": "samples/decoder_run2.bbl",
                "expected_native_hash_hex": next(
                    f["trace_hash_hex"] for f in compact_flights if f["id"] == "bf_decoder_run2"
                ),
                "kind": "real_blackbox_measured",
            },
            {
                "id": "issue15672_autopilot",
                "label": "Real F722 2026.12 autopilot (3.0 MB)",
                "path": "samples/issue15672_autopilot.bbl",
                "expected_native_hash_hex": next(
                    f["trace_hash_hex"]
                    for f in compact_flights
                    if f["id"] == "bf_issue15672_autopilot_heading"
                ),
                "kind": "real_blackbox_measured",
            },
            {
                "id": "nicks_martian2",
                "label": "Real KakuteF4 1463 dps + 2.0s SD gap (6.1 MB)",
                "path": "samples/nicks_martian2.bbl",
                "expected_native_hash_hex": next(
                    f["trace_hash_hex"] for f in compact_flights if f["id"] == "bf_martian2_sd_gap"
                ),
                "kind": "real_blackbox_measured",
            },
        ],
    }

    # Copy real binary sample logs and Foundry comparison plot into web/
    sample_copies = [
        (EVIDENCE / "sitl_emitted_blackbox.bfl", WEB / "samples" / "sitl_emitted_blackbox.bfl"),
        (ROOT / "blackbox_corpus" / "decoder_run2.bbl", WEB / "samples" / "decoder_run2.bbl"),
        (ROOT / "blackbox_corpus" / "issue15672_autopilot.bbl", WEB / "samples" / "issue15672_autopilot.bbl"),
        (ROOT / "blackbox_corpus" / "nicks_martian2.bbl", WEB / "samples" / "nicks_martian2.bbl"),
    ]
    for src, dst in sample_copies:
        shutil.copy2(src, dst)

    plot_src = ROOT / "foundry_campaign" / "foundry_corridor_comparison.png"
    if plot_src.exists():
        shutil.copy2(plot_src, WEB / "assets" / "foundry_corridor_comparison.png")

    out_path = WEB / "data" / "evidence_bundle.json"
    out_path.write_text(json.dumps(bundle, separators=(",", ":")) + "\n")
    size_kb = out_path.stat().st_size / 1024.0
    print(f"Wrote {out_path} ({size_kb:.1f} KB) + {len(sample_copies)} sample logs + assets.")


if __name__ == "__main__":
    main()
