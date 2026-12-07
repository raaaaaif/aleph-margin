#!/usr/bin/env python3
"""Studio-grade 1080p 30fps launch film director for aleph-margin.

Run:
  uv run --with pillow --with numpy --with scipy scripts/render_demo_film.py
"""

from __future__ import annotations

import http.server
import os
import socketserver
import sys
import threading
import time
from pathlib import Path

from PIL import Image

SKILL_SCRIPTS = Path.home() / ".gemini/config/skills/product-demo-film/scripts"
sys.path.insert(0, str(SKILL_SCRIPTS))

from cinema_engine import (
    C_AMBER,
    C_CORAL,
    C_EMERALD,
    C_INDIGO,
    FPS,
    CameraState,
    CaptionState,
    CDPBrowserSession,
    FFmpegVideoWriter,
    StudioCompositor,
    TimelineDirector,
    clamp,
    ease_screen_studio,
    lerp,
)

REPO_ROOT = Path(__file__).resolve().parent.parent
WEB_DIR = REPO_ROOT / "web"
FOUNDRY_ASSETS = Path(os.environ.get("FOUNDRY_ASSETS_DIR", str(REPO_ROOT / "foundry_campaign")))
OUT_DIR = REPO_ROOT / "media"
OUT_MP4 = OUT_DIR / "aleph_margin_demo_1080p.mp4"

CHAPTERS = [
    "BETAFLIGHT SITL",
    "CORRIDOR & RESCUE",
    "ELODIN-DB TCP",
    "REAL BLACKBOX",
    "SILICON & FOUNDRY",
    "REPRODUCE",
]


def _set_sitl_frame(browser: CDPBrowserSession, frame_idx: int) -> None:
    browser.eval_js(
        f"""(() => {{
            const sc = document.getElementById('sitl-scrubber');
            if (sc) {{
                sc.value = String({int(frame_idx)});
                sc.dispatchEvent(new Event('input', {{ bubbles: true }}));
            }}
        }})()"""
    )


def main() -> None:
    t_start = time.time()
    OUT_DIR.mkdir(parents=True, exist_ok=True)

    class QuietHandler(http.server.SimpleHTTPRequestHandler):
        def __init__(self, *args, **kwargs):
            super().__init__(*args, directory=str(WEB_DIR), **kwargs)

        def log_message(self, format, *args):
            pass

    httpd = socketserver.TCPServer(("127.0.0.1", 0), QuietHandler)
    port = httpd.server_address[1]
    threading.Thread(target=httpd.serve_forever, daemon=True).start()
    url = f"http://127.0.0.1:{port}/"

    comp = StudioCompositor(CHAPTERS)

    try:
        with CDPBrowserSession(url) as browser, FFmpegVideoWriter(OUT_MP4, fps=FPS) as writer:
            browser.wait_for(
                "document.getElementById('parity-text') && document.getElementById('parity-text').textContent.includes('0xd93f768963de98e8')",
                timeout_s=12.0,
            )
            _set_sitl_frame(browser, 105)
            time.sleep(0.35)

            director = TimelineDirector(comp, writer, total_est_s=68.9)
            cam_laptop = CameraState(zoom=1.0, cx=0.5, cy=0.5, laptop_mix=1.0, laptop_scale=0.62)
            cam_full = CameraState(zoom=1.0, cx=0.5, cy=0.5, laptop_mix=0.0, laptop_scale=0.62)

            # ------------------------------------------------------------------
            # CHAPTER 1: BETAFLIGHT SITL (COLD OPEN & SEAMLESS PUSH-IN)
            # ------------------------------------------------------------------
            hero_intro_img = browser.capture_pil()
            intro_header = [
                ("aleph-margin", "h1", (247, 244, 236, 255)),
                ("Betaflight 2026.6.1 SITL  ·  Live elodin-db  ·  Real .bbl WASM  ·  Cortex-M7", "sub", (159, 154, 144, 255)),
            ]
            cap_1a = CaptionState(
                0,
                "BETAFLIGHT SITL",
                "aleph-margin: real firmware to silicon.",
                "I pushed stale-data detection onto real Betaflight 2026.6.1 lockstep SITL, live elodin-db, 13 real quad logs, and Cortex-M7.",
                "WASM == ARM64 0xd93f",
                C_EMERALD,
            )
            director.hold(hero_intro_img, cam_laptop, cap_1a, 3.8, end_card_lines=intro_header)

            cap_1b = CaptionState(
                0,
                "BETAFLIGHT SITL",
                "Where stale-data drift actually happens.",
                "Inside Betaflight C, TASK_GYRO overwrites latest IMU data cleanly. Across a companion FIFO queue, a 500 ms stall still hits the wall.",
                "FIFO 1.392 m · Lat 1.075",
                C_AMBER,
            )
            director.hold(hero_intro_img, cam_laptop, cap_1b, 4.2, end_card_lines=intro_header)
            director.push_in_from_laptop(hero_intro_img, cap_1b, intro_header, hero_scale=0.62, dur_s=2.1)

            # ------------------------------------------------------------------
            # CHAPTER 2: CORRIDOR & RESCUE (LIVE SCRUB + RESCUE + OOD MOTOR FAULT)
            # ------------------------------------------------------------------
            _set_sitl_frame(browser, 22)
            time.sleep(0.12)
            img_scrub_start = browser.capture_pil()

            sx, sy, sw, sh = browser.element_norm_box("#panel-sitl .stage-card")
            cam_stage = CameraState(zoom=1.01, cx=0.50, cy=clamp(sy + sh * 0.48, 0.36, 0.62), full_bleed=1.0)
            cap_2a = CaptionState(
                1,
                "CORRIDOR & RESCUE",
                "893 ms warning with zero reference twin.",
                "Margin v1 warned 623 ms early via a saved twin. Reference-free margin-core warns 893 ms early post-wake before wall impact.",
                "893 ms PW · 623 ms twin",
                C_CORAL,
            )
            director.move_camera(img_scrub_start, cam_full, cam_stage, cap_2a, 0.60, whoosh=True)

            # Deterministic silky scrub across stall (frame 45), alarm (frame 60), and wall breach (frame 105)
            n_scrub = int(round(5.4 * FPS))
            thud_fired = False
            for i in range(n_scrub):
                f_idx = int(round(lerp(22, 112, i / max(1, n_scrub - 1))))
                if not thud_fired and f_idx >= 98:
                    director.log_audio("thud")
                    thud_fired = True
                _set_sitl_frame(browser, f_idx)
                director.emit(browser.capture_pil(), cam_stage, cap_2a, cursor_visible=False)

            img_breach = browser.capture_pil()
            director.hold(img_breach, cam_stage, cap_2a, 1.8)
            director.move_camera(img_breach, cam_stage, cam_full, cap_2a, 0.45, whoosh=False)

            # Click Foundry Budget-CBLF Rescued scenario
            cap_2b = CaptionState(
                1,
                "CORRIDOR & RESCUE",
                "Switched safety filter rescues FIFO.",
                "A Foundry-synthesized filter stays off during clean flight, keeps FIFO order intact, and pulls lateral peak back to 1.072 m.",
                "1.072 m PASS · 0 mm reg",
                C_EMERALD,
            )
            img_rescued = director.glide_and_click(
                browser,
                img_breach,
                '[data-id="type2_fifo_500ms_rescued"]',
                cam_full,
                cap_2b,
                click_color=C_EMERALD,
                after_wait_s=0.25,
            )
            director.log_audio("chime")
            director.hold(img_rescued, cam_full, cap_2b, 3.8)

            # Click OOD motor 0 (-50%) scenario to show 3-way root-cause separation
            cap_2c = CaptionState(
                1,
                "CORRIDOR & RESCUE",
                "Separates timing lag from motor loss.",
                "A 50% motor loss triggers Ch3 rigid-body residuals cleanly while keeping zero false alarms on a 30% heavier airframe.",
                "plant 2.766 · 0 OOD FA",
                C_AMBER,
            )
            img_motor = director.glide_and_click(
                browser,
                img_rescued,
                '[data-id="ood_actuator_motor0_loss50"]',
                cam_full,
                cap_2c,
                click_color=C_AMBER,
                after_wait_s=0.25,
            )
            director.hold(img_motor, cam_full, cap_2c, 3.8)

            # ------------------------------------------------------------------
            # CHAPTER 3: LIVE ELODIN-DB TCP-FIFO AUDIT
            # ------------------------------------------------------------------
            y_edb = browser.element_scroll_y("#edb-audit-table", top_margin_px=130.0)
            cap_3a = CaptionState(
                2,
                "ELODIN-DB TCP",
                "1,351 stale frames inside elodin-db.",
                "Against unmodified elodin-db at 770 Hz, a 500 ms stall queues 1,351 stale frames while Timestamp::now masks 501 ms of age.",
                "1,351 stale · 501 ms age",
                C_CORAL,
            )
            img_edb = director.smooth_scroll(browser, 0.0, y_edb, cam_full, cap_3a, dur_s=0.75)
            ex, ey, ew, eh = browser.element_norm_box("#edb-audit-table")
            cam_edb = CameraState(zoom=1.01, cx=0.50, cy=clamp(ey + eh * 0.45, 0.36, 0.68), full_bleed=1.0)
            director.move_camera(img_edb, cam_full, cam_edb, cap_3a, 0.60, whoosh=True)
            director.hold(img_edb, cam_edb, cap_3a, 4.0)

            cap_3b = CaptionState(
                2,
                "ELODIN-DB TCP",
                "Drain-to-latest removes the backlog.",
                "Skipping queued stale frames on wake leaves zero stale frames processed post-wake, with zero false alarms at +50 ppm skew.",
                "0 stale post-wake · PASS",
                C_EMERALD,
            )
            director.hold(img_edb, cam_edb, cap_3b, 3.8)
            director.move_camera(img_edb, cam_edb, cam_full, cap_3b, 0.45, whoosh=False)
            browser.set_scroll(0.0)
            time.sleep(0.10)
            img_sitl_top = browser.capture_pil()

            # ------------------------------------------------------------------
            # CHAPTER 4: REAL PHYSICAL QUADCOPTER BLACKBOX + LIVE WASM
            # ------------------------------------------------------------------
            cap_4a = CaptionState(
                3,
                "REAL BLACKBOX",
                "Live Rust blackbox audit in WebAssembly.",
                "Drop any real Betaflight .bbl log in the browser. Compiled Rust decodes 237,015 real quad frames locally with bit-exact parity.",
                "237k frames · BIT-EXACT",
                C_EMERALD,
            )
            img_bbl_init = director.glide_and_click(browser, img_sitl_top, "#tab-blackbox", cam_full, cap_4a, after_wait_s=0.35)
            img_bbl_wasm = director.glide_and_click(
                browser,
                img_bbl_init,
                "#sample-buttons button:nth-child(4)",
                cam_full,
                cap_4a,
                click_color=C_EMERALD,
                after_wait_s=0.85,
            )
            browser.wait_for(
                "document.getElementById('bf-parity') && document.getElementById('bf-parity').textContent.includes('BIT-EXACT')",
                timeout_s=12.0,
            )
            time.sleep(0.25)
            img_bbl_done = browser.capture_pil()
            director.log_audio("chime")
            director.hold(img_bbl_done, cam_full, cap_4a, 4.2)

            # Scroll down to 4-baseline Pareto frontier + 13-flight real physical corpus
            y_pareto = browser.element_scroll_y("#canvas-pareto", top_margin_px=92.0)
            cap_4b = CaptionState(
                3,
                "REAL BLACKBOX",
                "1.75% false alarms across 13 real flights.",
                "Tested on 13 real physical logs up to 1,831 deg/s, margin-core beats Gaussian CUSUM by 12x while naming each fault cause.",
                "1.75% FPR · 4/6 faults",
                C_EMERALD,
            )
            img_pareto = director.smooth_scroll(browser, 0.0, y_pareto, cam_full, cap_4b, dur_s=0.75)
            px, py, pw, ph = browser.element_norm_box("#canvas-pareto")
            cam_pareto = CameraState(zoom=1.01, cx=0.50, cy=clamp(py + ph * 0.55, 0.36, 0.68), full_bleed=1.0)
            director.move_camera(img_pareto, cam_full, cam_pareto, cap_4b, 0.60, whoosh=True)
            director.hold(img_pareto, cam_pareto, cap_4b, 4.4)
            director.move_camera(img_pareto, cam_pareto, cam_full, cap_4b, 0.45, whoosh=False)
            browser.set_scroll(0.0)
            time.sleep(0.10)
            img_bbl_top = browser.capture_pil()

            # ------------------------------------------------------------------
            # CHAPTER 5: CORTEX-M7 SILICON, UMA WCET, & LIVE ELODIN FOUNDRY
            # ------------------------------------------------------------------
            cap_5a = CaptionState(
                4,
                "SILICON & FOUNDRY",
                "Zero-panic Cortex-M7 and Aleph NixOS.",
                "The same no_std core fits in 13 KB Flash and 3.8 KB DTCM with zero panic symbols, running under 28 microseconds under UMA load.",
                "13 KB Flash · 0 panics",
                C_EMERALD,
            )
            img_sil = director.glide_and_click(browser, img_bbl_top, "#tab-silicon", cam_full, cap_5a, after_wait_s=0.35)
            img_sil_t4 = director.glide_and_click(
                browser,
                img_sil,
                '#foundry-turn-list button[data-turn="4"]',
                cam_full,
                cap_5a,
                click_color=C_INDIGO,
                after_wait_s=0.25,
            )
            wx, wy, ww, wh = browser.element_norm_box("#canvas-wcet")
            cam_wcet = CameraState(zoom=1.36, cx=clamp(wx + ww * 0.38, 0.25, 0.72), cy=clamp(wy + wh * 0.48, 0.25, 0.70))
            director.move_camera(img_sil_t4, cam_full, cam_wcet, cap_5a, 0.65, whoosh=True)
            director.hold(img_sil_t4, cam_wcet, cap_5a, 4.0)
            director.move_camera(img_sil_t4, cam_wcet, cam_full, cap_5a, 0.45, whoosh=False)

            # Real 2x Retina live Elodin Foundry Hybrid UI frames for aleph_margin_campaign
            foundry_vp = FOUNDRY_ASSETS / "foundry_aleph_viewport.png"
            foundry_art = FOUNDRY_ASSETS / "foundry_aleph_artifacts.png"
            if foundry_vp.exists():
                f_vp_frame = comp.wrap_desktop_capture(
                    Image.open(foundry_vp).convert("RGB"),
                    "Elodin Foundry Hybrid UI  ·  workspace aleph_margin_campaign (73 runs)",
                    "python3 scripts/run_foundry_campaign.py",
                    "strict_estimate_only=true · 0 truth leaks",
                )
                cap_5b = CaptionState(
                    4,
                    "SILICON & FOUNDRY",
                    "Synthesized and verified in Elodin Foundry.",
                    "Four plain-English turns built the estimate-only sim, swept 10 failure cases, and signed SHA-256 verification contracts.",
                    "0 truth leaks · 6/6 PASS",
                    C_INDIGO,
                )
                director.log_audio("whoosh")
                director.hold(f_vp_frame, cam_full, cap_5b, 3.8)

            if foundry_art.exists():
                f_art_frame = comp.wrap_desktop_capture(
                    Image.open(foundry_art).convert("RGB"),
                    "Elodin Foundry Verification Artifacts  ·  fifo_500ms_rescued_verif_b4228c",
                    "verify_contract -> SHA-256 e3bce294c19a / d3357005b23b",
                    "2/2 contracts PASS · 0.697 m",
                )
                director.log_audio("chime")
                director.hold(f_art_frame, cam_full, cap_5b, 3.8)

            # ------------------------------------------------------------------
            # CHAPTER 6: ONE-COMMAND REPRODUCTION & MACBOOK OUTRO PULL-BACK
            # ------------------------------------------------------------------
            browser.click("#tab-sitl")
            time.sleep(0.18)
            browser.click('[data-id="type2_fifo_500ms"]')
            _set_sitl_frame(browser, 105)
            time.sleep(0.28)
            outro_screen = browser.capture_pil()

            outro_lines = [
                ("aleph-margin", "h1", (247, 244, 236, 255)),
                ("github.com/raaaaaif/aleph-margin   ·   ./scripts/reproduce_all.sh", "mono", (136, 222, 159, 255)),
            ]
            cap_6a = CaptionState(
                5,
                "REPRODUCE",
                "Reproducible from browser to Aleph board.",
                "Drop a real .bbl log in the browser, run ./scripts/reproduce_all.sh locally, or deploy straight onto Aleph with the NixOS flake.",
                "8/8 gates PASS · 15 SHA-256",
                C_EMERALD,
            )
            director.pull_back_to_laptop(outro_screen, cap_6a, outro_lines, hero_scale=0.62, dur_s=2.2, hold_s=4.4)

        total_dur_s = director.finalize_audio(writer)
        size_mb = OUT_MP4.stat().st_size / (1024 * 1024)
        print(f"[DONE] {OUT_MP4} ({total_dur_s:.2f}s, {size_mb:.2f} MiB) in {time.time() - t_start:.1f}s")
    finally:
        httpd.shutdown()


if __name__ == "__main__":
    main()
