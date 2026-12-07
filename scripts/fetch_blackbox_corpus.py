#!/usr/bin/env python3
"""Download and SHA-256-pin real physical quadcopter Betaflight .bbl/.bfl flight logs
from verified public GitHub repositories and official Betaflight issue reports.
Zero synthetic or simulated logs are included in this corpus.
"""

from __future__ import annotations

import hashlib
import io
import json
import os
import ssl
import urllib.request
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
CORPUS_DIR = ROOT / "blackbox_corpus"

SOURCES = [
    # --- Healthy / Aggressive Real Physical FPV Freestyle & Autopilot Flights ---
    {
        "id": "bf_2026_fpvpidlab_01",
        "filename": "fpvpidlab_2026_01.bbl",
        "category": "nominal_freestyle",
        "url": "https://raw.githubusercontent.com/eddycek/fpvpidlab/main/test-fixtures/bbl/blackbox_2026-03-29T11-09-44-682Z.bbl",
        "source_ref": "https://github.com/eddycek/fpvpidlab",
        "description": "Betaflight 4.5.2 real physical quadcopter aggressive freestyle flight 1 (up to 1098 deg/s).",
    },
    {
        "id": "bf_2026_fpvpidlab_02",
        "filename": "fpvpidlab_2026_02.bbl",
        "category": "nominal_freestyle",
        "url": "https://raw.githubusercontent.com/eddycek/fpvpidlab/main/test-fixtures/bbl/blackbox_2026-03-29T16-17-37-126Z.bbl",
        "source_ref": "https://github.com/eddycek/fpvpidlab",
        "description": "Betaflight 4.5.2 real physical quadcopter freestyle flight 2 (up to 754 deg/s).",
    },
    {
        "id": "bf_2026_fpvpidlab_03",
        "filename": "fpvpidlab_2026_03.bbl",
        "category": "nominal_freestyle",
        "url": "https://raw.githubusercontent.com/eddycek/fpvpidlab/main/test-fixtures/bbl/blackbox_2026-03-29T18-00-16-246Z.bbl",
        "source_ref": "https://github.com/eddycek/fpvpidlab",
        "description": "Betaflight 4.5.2 real physical quadcopter aggressive freestyle flight 3 (up to 1223 deg/s).",
    },
    {
        "id": "bf_2026_fpvpidlab_04",
        "filename": "fpvpidlab_2026_04.bbl",
        "category": "nominal_freestyle",
        "url": "https://raw.githubusercontent.com/eddycek/fpvpidlab/main/test-fixtures/bbl/blackbox_2026-03-29T18-23-46-100Z.bbl",
        "source_ref": "https://github.com/eddycek/fpvpidlab",
        "description": "Betaflight 4.5.2 real physical quadcopter high-rate freestyle flight 4 (up to 1831 deg/s).",
    },
    {
        "id": "bf_decoder_run2",
        "filename": "decoder_run2.bbl",
        "category": "nominal_freestyle",
        "url": "https://raw.githubusercontent.com/jrwrodgers/bbl_decoder/main/Run2.bbl",
        "source_ref": "https://github.com/jrwrodgers/bbl_decoder",
        "description": "Betaflight 4.5.2 real physical 2 kHz quadcopter flight log (jrwrodgers/bbl_decoder).",
    },
    {
        "id": "bf_issue15742_bmi423_freestyle",
        "filename": "issue15742_bmi423_freestyle.bfl",
        "category": "nominal_freestyle",
        "url": "https://github.com/user-attachments/files/32576305/Freestyle.BFL.zip",
        "source_ref": "https://github.com/betaflight/betaflight/issues/15742",
        "is_zip": True,
        "description": "Real 2026 Betaflight Bosch BMI423 IMU freestyle flight (betaflight/betaflight#15742).",
    },
    {
        "id": "bf_issue15672_autopilot_heading",
        "filename": "issue15672_autopilot.bbl",
        "category": "nominal_autopilot",
        "url": "https://github.com/user-attachments/files/31885361/50c2494d_AUTOPILOT_HEADING.bbl.zip",
        "source_ref": "https://github.com/betaflight/betaflight/issues/15672",
        "is_zip": True,
        "description": "Real 2026 Betaflight POS_HOLD_MODE autopilot flight (betaflight/betaflight#15672).",
    },
    # --- Real Physical Timing / FC Freeze / SD Stall / Scheduler Overload Logs ---
    {
        "id": "bf_issue15816_fc_freeze_01",
        "filename": "issue15816_fc_freeze_01.bbl",
        "category": "timing_or_frame_anomaly",
        "url": "https://github.com/user-attachments/files/33197702/drone.FIFTY5-1_BBL.zip",
        "source_ref": "https://github.com/betaflight/betaflight/issues/15816",
        "is_zip": True,
        "description": "Real Betaflight 2026.6.2 TMOTORVELOXF7SE in-flight FC freeze & gyro stall flight 1 (#15816).",
    },
    {
        "id": "bf_issue15816_fc_freeze_02",
        "filename": "issue15816_fc_freeze_02.bbl",
        "category": "timing_or_frame_anomaly",
        "url": "https://github.com/user-attachments/files/33197469/drone.FIFTY5-2_BBL.zip",
        "source_ref": "https://github.com/betaflight/betaflight/issues/15816",
        "is_zip": True,
        "description": "Real Betaflight 2026.6.2 TMOTORVELOXF7SE in-flight FC freeze & gyro stall flight 2 (#15816).",
    },
    {
        "id": "bf_issue14590_f405_sd_stall",
        "filename": "issue14590_f405_sd.bbl",
        "category": "timing_or_frame_anomaly",
        "url": "https://github.com/user-attachments/files/21764713/LOG00001.zip",
        "source_ref": "https://github.com/betaflight/betaflight/issues/14590",
        "is_zip": True,
        "description": "Real SpeedyBee F405 V4 blackbox SD logging stall / frame-gap flight (#14590).",
    },
    {
        "id": "bf_martian2_sd_gap",
        "filename": "nicks_martian2.bbl",
        "category": "timing_or_frame_anomaly",
        "url": "https://raw.githubusercontent.com/coelacant1/Betaflight-Blackbox-Viewer/master/BTFL_BLACKBOX_LOG_Nicks_Martian2_20190505_183050.BBL",
        "source_ref": "https://github.com/coelacant1/Betaflight-Blackbox-Viewer",
        "description": "Real Martian II 5-inch FPV quadcopter log containing a verified 2.0 s SD logging gap.",
    },
    # --- Real Physical Actuator / Loss-of-Control / Overload Fault Logs ---
    {
        "id": "bf_issue13819_f745_8k_overload",
        "filename": "issue13819_f745_8k.bbl",
        "category": "actuator_or_loc_fault",
        "url": "https://github.com/user-attachments/files/16611310/betaflight_logs.zip",
        "source_ref": "https://github.com/betaflight/betaflight/issues/13819",
        "is_zip": True,
        "description": "Real Betaflight 4.6.0 STM32F745 8 kHz out-of-control flight (#13819).",
    },
    {
        "id": "bf_issue10792_roll_sp_jump",
        "filename": "issue10792_roll_jump.bbl",
        "category": "actuator_or_loc_fault",
        "url": "https://github.com/betaflight/betaflight/files/6633855/v0002-first.gyro%2B6.594.bbl.zip",
        "source_ref": "https://github.com/betaflight/betaflight/issues/10792",
        "is_zip": True,
        "description": "Real Betaflight 4.2.5 sudden uncommanded roll setpoint/control fault (#10792).",
    },
]


def main() -> int:
    CORPUS_DIR.mkdir(parents=True, exist_ok=True)
    ctx = ssl.create_default_context(cafile=os.environ.get("SSL_CERT_FILE"))
    manifest_entries = []

    for src in SOURCES:
        out_path = CORPUS_DIR / src["filename"]
        try:
            zip_member = None
            if not out_path.exists():
                req = urllib.request.Request(src["url"], headers={"User-Agent": "aleph-margin-curator"})
                with urllib.request.urlopen(req, context=ctx, timeout=30) as r:
                    raw = r.read()
                if src.get("is_zip"):
                    with zipfile.ZipFile(io.BytesIO(raw)) as zf:
                        members = [
                            m for m in zf.namelist()
                            if m.lower().endswith((".bbl", ".bfl", ".log")) and not m.startswith("__MACOSX")
                        ]
                        if not members:
                            print(f"SKIP {src['id']}: zip has no .bbl/.bfl ({zf.namelist()[:5]})")
                            continue
                        members.sort(key=lambda m: zf.getinfo(m).file_size, reverse=True)
                        raw = zf.read(members[0])
                        zip_member = members[0]
                if b"H Product:Blackbox" not in raw[:4096]:
                    print(f"SKIP {src['id']}: missing Betaflight Blackbox header magic")
                    continue
                if b"(simulation)" in raw[:1024]:
                    print(f"SKIP {src['id']}: simulation log excluded from real corpus")
                    continue
                out_path.write_bytes(raw)
            else:
                raw = out_path.read_bytes()

            sha = hashlib.sha256(raw).hexdigest()
            manifest_entries.append(
                {
                    "id": src["id"],
                    "filename": src["filename"],
                    "category": src["category"],
                    "provenance": "real_blackbox_measured",
                    "url": src["url"],
                    "source_ref": src["source_ref"],
                    "zip_member": zip_member,
                    "bytes": len(raw),
                    "sha256": sha,
                    "description": src["description"],
                }
            )
            print(f"OK   {src['id']:34s} {len(raw):10d} B  sha256={sha[:12]}")
        except Exception as e:
            print(f"ERR  {src['id']:34s} -> {e}")

    manifest = {
        "provenance": "real_blackbox_measured",
        "corpus_count": len(manifest_entries),
        "synthetic_logs_included": 0,
        "entries": manifest_entries,
    }
    (CORPUS_DIR / "MANIFEST.json").write_text(json.dumps(manifest, indent=2) + "\n")
    print(f"\nCurated {len(manifest_entries)} verified real physical quadcopter logs into blackbox_corpus/MANIFEST.json")
    return 0 if len(manifest_entries) >= 12 else 1


if __name__ == "__main__":
    raise SystemExit(main())
