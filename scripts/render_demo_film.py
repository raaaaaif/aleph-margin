#!/usr/bin/env python3
"""Studio-grade 1080p 30fps launch film director for aleph-margin (v2 with Live 3D WASM Red-Team).

Run:
  FOUNDRY_ASSETS_DIR=/path/to/film_assets uv run --with pillow --with numpy --with scipy scripts/render_demo_film.py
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
)

REPO_ROOT = Path(__file__).resolve().parent.parent
WEB_DIR = REPO_ROOT / "web"
FOUNDRY_ASSETS = Path(os.environ.get("FOUNDRY_ASSETS_DIR", str(REPO_ROOT / "foundry_campaign")))
OUT_DIR = REPO_ROOT / "media"
OUT_MP4 = OUT_DIR / "aleph_margin_demo_1080p.mp4"

CHAPTERS = [
    "LIVE 3D RED-TEAM",
    "RESCUE & FAULTS",
    "BETAFLIGHT & DB",
    "REAL BLACKBOX",
    "SILICON & FOUNDRY",
    "REPRODUCE",
]


def _pause_rt_raf(browser: CDPBrowserSession) -> None:
    """Pause browser requestAnimationFrame so every video frame steps WASM deterministically."""
    browser.eval_js(
        """(() => {
            const b = document.getElementById('btn-rt-pause');
            if (b && b.textContent.trim() === 'Pause') b.click();
        })()"""
    )


def _rt_preset_paused(browser: CDPBrowserSession, preset_id: int) -> None:
    browser.eval_js(
        f"""(() => {{
            window.__rtPreset({int(preset_id)});
            const b = document.getElementById('btn-rt-pause');
            if (b && b.textContent.trim() === 'Pause') b.click();
        }})()"""
    )


def _rt_step(browser: CDPBrowserSession, ticks: int) -> dict:
    return browser.eval_js(f"window.__rtStep({int(ticks)})") or {}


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
                "document.getElementById('parity-text') && document.getElementById('parity-text').textContent.includes('0xd93f768963de98e8') && typeof window.__rtPreset === 'function'",
                timeout_s=15.0,
            )
            # Set up a crisp mid-flight frame on Tab 1 (Live 3D Red-Team) for the MacBook cold open
            _rt_preset_paused(browser, 1)
            for _ in range(16):
                _rt_step(browser, 5)
            time.sleep(0.15)

            director = TimelineDirector(comp, writer, total_est_s=70.35)
            cam_laptop = CameraState(zoom=1.0, cx=0.5, cy=0.5, laptop_mix=1.0, laptop_scale=0.62)
            cam_full = CameraState(zoom=1.0, cx=0.5, cy=0.5, laptop_mix=0.0, laptop_scale=0.62)

            # ------------------------------------------------------------------
            # CHAPTER 1: LIVE 3D RUST WASM RED-TEAM (COLD OPEN + LIVE BREACH)
            # ------------------------------------------------------------------
            hero_intro_img = browser.capture_pil()
            intro_header = [
                ("aleph-margin", "h1", (247, 244, 236, 255)),
                ("Live 3D Rust WASM  ·  Betaflight 2026.6.1 SITL  ·  elodin-db  ·  Cortex-M7", "sub", (159, 154, 144, 255)),
            ]
            cap_1a = CaptionState(
                0,
                "LIVE 3D RED-TEAM",
                "aleph-margin: real firmware to silicon.",
                "I pushed stale-data detection onto real Betaflight SITL, live elodin-db, 13 real quad logs, and bare-metal Cortex-M7.",
                "WASM == ARM64 0xd93f",
                C_EMERALD,
            )
            director.hold(hero_intro_img, cam_laptop, cap_1a, 3.6, end_card_lines=intro_header)

            cap_1b = CaptionState(
                0,
                "LIVE 3D RED-TEAM",
                "Test the failure live in Rust WASM.",
                "The Red-Team console runs the exact no_std flight detector at 100 Hz against a 2.5 m corridor and a drop-stale ghost twin.",
                "100 Hz Rust · 0 heap",
                C_AMBER,
            )
            director.hold(hero_intro_img, cam_laptop, cap_1b, 3.6, end_card_lines=intro_header)
            director.push_in_from_laptop(hero_intro_img, cap_1b, intro_header, hero_scale=0.62, dur_s=2.0)

            # Start Drill 01 from clean approach and record silky 30fps live 3D FIFO queue buildup + wall breach
            _rt_preset_paused(browser, 1)
            img_rt_start = browser.capture_pil()
            sx, sy, sw, sh = browser.element_norm_box("#panel-redteam .stage-card")
            cam_rt_stage = CameraState(zoom=1.01, cx=0.50, cy=clamp(sy + sh * 0.48, 0.36, 0.62), full_bleed=1.0)

            cap_1c = CaptionState(
                0,
                "LIVE 3D RED-TEAM",
                "Watch the FIFO queue breach the wall.",
                "A 500 ms Orin stall fills 50 queued frames. The drop-stale ghost clears cleanly while FIFO hits the wall after a 1.1 s alert.",
                "1,140 ms lead · 1.31 m",
                C_CORAL,
            )
            director.move_camera(img_rt_start, cam_full, cam_rt_stage, cap_1c, 0.55, whoosh=True)

            # Step 320 ticks over 106 video frames (~3.53 s)
            thud_fired = False
            for _ in range(106):
                snap = _rt_step(browser, 3)
                if not thud_fired and snap.get("wall_breached"):
                    director.log_audio("thud")
                    thud_fired = True
                director.emit(browser.capture_pil(), cam_rt_stage, cap_1c, cursor_visible=False)

            img_d1_end = browser.capture_pil()
            director.hold(img_d1_end, cam_rt_stage, cap_1c, 1.8)
            director.move_camera(img_d1_end, cam_rt_stage, cam_full, cap_1c, 0.45, whoosh=False)

            # ------------------------------------------------------------------
            # CHAPTER 2: FOUNDRY BUDGET-CBLF RESCUE + OOD MOTOR 0 FAULT SEPARATION
            # ------------------------------------------------------------------
            cap_2a = CaptionState(
                1,
                "RESCUE & FAULTS",
                "Budget-CBLF rescues FIFO in flight.",
                "The Foundry safety filter stays dormant during clean flight, keeps FIFO order intact, and holds peak drift to 0.55 m.",
                "0.55 m CLEAR · FIFO",
                C_EMERALD,
            )
            img_p3_click = director.glide_and_click(
                browser, img_d1_end, "#btn-preset-3", cam_full, cap_2a, click_color=C_EMERALD, after_wait_s=0.08
            )
            _rt_preset_paused(browser, 3)
            director.move_camera(img_p3_click, cam_full, cam_rt_stage, cap_2a, 0.50, whoosh=True)

            chime_fired = False
            for _ in range(100):
                snap = _rt_step(browser, 3)
                if not chime_fired and snap.get("filter_engaged"):
                    director.log_audio("chime")
                    chime_fired = True
                director.emit(browser.capture_pil(), cam_rt_stage, cap_2a, cursor_visible=False)

            img_d3_end = browser.capture_pil()
            director.hold(img_d3_end, cam_rt_stage, cap_2a, 1.6)
            director.move_camera(img_d3_end, cam_rt_stage, cam_full, cap_2a, 0.45, whoosh=False)

            # Drill 02: OOD +30% mass + +50 ppm crystal skew -> 0 FA -> Motor 0 -50% cut
            cap_2b = CaptionState(
                1,
                "RESCUE & FAULTS",
                "Zero false alarms, then Motor 0 cut.",
                "With 30% extra mass and 50 ppm clock skew, nominal flight stays quiet until Motor 0 fails and triggers Ch3 rigid-body alerts.",
                "plant 6.05 · 3/3 drills",
                C_AMBER,
            )
            img_p2_click = director.glide_and_click(
                browser, img_d3_end, "#btn-preset-2", cam_full, cap_2b, click_color=C_AMBER, after_wait_s=0.08
            )
            _rt_preset_paused(browser, 2)
            director.move_camera(img_p2_click, cam_full, cam_rt_stage, cap_2b, 0.45, whoosh=True)

            motor_alarm_chime = False
            for _ in range(72):
                snap = _rt_step(browser, 5)
                if not motor_alarm_chime and snap.get("root_cause") == "ACTUATOR_PLANT_FAULT":
                    director.log_audio("chime")
                    motor_alarm_chime = True
                director.emit(browser.capture_pil(), cam_rt_stage, cap_2b, cursor_visible=False)

            img_d2_end = browser.capture_pil()
            director.hold(img_d2_end, cam_rt_stage, cap_2b, 1.8)
            director.move_camera(img_d2_end, cam_rt_stage, cam_full, cap_2b, 0.45, whoosh=False)

            # ------------------------------------------------------------------
            # CHAPTER 3: REAL BETAFLIGHT 2026.6.1 8 KHZ SITL & LIVE ELODIN-DB
            # ------------------------------------------------------------------
            cap_3a = CaptionState(
                2,
                "BETAFLIGHT & DB",
                "893 ms warning on real Betaflight SITL.",
                "Running real Betaflight 2026.6.1 in 8 kHz lockstep beats Margin v1's 623 ms twin alert without any reference flight.",
                "893 ms PW · 1.072 m fix",
                C_CORAL,
            )
            img_sitl = director.glide_and_click(browser, img_d2_end, "#tab-sitl", cam_full, cap_3a, after_wait_s=0.30)
            _set_sitl_frame(browser, 105)
            time.sleep(0.15)
            img_sitl = browser.capture_pil()
            director.hold(img_sitl, cam_full, cap_3a, 3.2)

            img_sitl_fix = director.glide_and_click(
                browser, img_sitl, '[data-id="type2_fifo_500ms_rescued"]', cam_full, cap_3a, click_color=C_EMERALD, after_wait_s=0.22
            )
            director.log_audio("chime")
            director.hold(img_sitl_fix, cam_full, cap_3a, 2.5)

            # Scroll to live elodin-db TCP-FIFO audit table
            y_edb = browser.element_scroll_y("#edb-audit-table", top_margin_px=130.0)
            cap_3b = CaptionState(
                2,
                "BETAFLIGHT & DB",
                "Live elodin-db queue fixed in Rust.",
                "Unmodified elodin-db queues 1,351 stale frames on a stall. Native Rust Impeller2 drain-latest drops age from 300 to 0.39 ms.",
                "299.9 -> 0.39 ms AoI",
                C_EMERALD,
            )
            img_edb = director.smooth_scroll(browser, 0.0, y_edb, cam_full, cap_3b, dur_s=0.70)
            ex, ey, ew, eh = browser.element_norm_box("#edb-audit-table")
            cam_edb = CameraState(zoom=1.01, cx=0.50, cy=clamp(ey + eh * 0.45, 0.36, 0.68), full_bleed=1.0)
            director.move_camera(img_edb, cam_full, cam_edb, cap_3b, 0.55, whoosh=True)
            director.hold(img_edb, cam_edb, cap_3b, 4.2)
            director.move_camera(img_edb, cam_edb, cam_full, cap_3b, 0.45, whoosh=False)
            browser.set_scroll(0.0)
            time.sleep(0.10)
            img_sitl_top = browser.capture_pil()

            # ------------------------------------------------------------------
            # CHAPTER 4: REAL PHYSICAL QUADCOPTER BLACKBOX + LIVE WASM PARITY
            # ------------------------------------------------------------------
            cap_4a = CaptionState(
                3,
                "REAL BLACKBOX",
                "Live Rust blackbox audit in WebAssembly.",
                "Drop any real Betaflight .bbl log in the browser. Compiled Rust decodes 237,015 real quad frames locally with bit-exact parity.",
                "237k frames · BIT-EXACT",
                C_EMERALD,
            )
            img_bbl_init = director.glide_and_click(browser, img_sitl_top, "#tab-blackbox", cam_full, cap_4a, after_wait_s=0.30)
            director.glide_and_click(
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
            time.sleep(0.20)
            img_bbl_done = browser.capture_pil()
            director.log_audio("chime")
            director.hold(img_bbl_done, cam_full, cap_4a, 3.6)

            y_pareto = browser.element_scroll_y("#canvas-pareto", top_margin_px=92.0)
            cap_4b = CaptionState(
                3,
                "REAL BLACKBOX",
                "1.75% false alarms across 13 real flights.",
                "Across 13 physical logs up to 1,831 deg/s with zero synthetic flights, margin-core cuts false alarms 12x versus Gaussian CUSUM.",
                "1.75% FPR · 4/6 faults",
                C_EMERALD,
            )
            img_pareto = director.smooth_scroll(browser, 0.0, y_pareto, cam_full, cap_4b, dur_s=0.70)
            px, py, pw, ph = browser.element_norm_box("#canvas-pareto")
            cam_pareto = CameraState(zoom=1.01, cx=0.50, cy=clamp(py + ph * 0.55, 0.36, 0.68), full_bleed=1.0)
            director.move_camera(img_pareto, cam_full, cam_pareto, cap_4b, 0.55, whoosh=True)
            director.hold(img_pareto, cam_pareto, cap_4b, 4.0)
            director.move_camera(img_pareto, cam_pareto, cam_full, cap_4b, 0.45, whoosh=False)
            browser.set_scroll(0.0)
            time.sleep(0.10)
            img_bbl_top = browser.capture_pil()

            # ------------------------------------------------------------------
            # CHAPTER 5: CORTEX-M7, 100K FUZZ, UMA WCET & LIVE ELODIN FOUNDRY
            # ------------------------------------------------------------------
            cap_5a = CaptionState(
                4,
                "SILICON & FOUNDRY",
                "Zero-panic Cortex-M7 and 100k fuzz proof.",
                "The core fits in 13 KB Flash with zero unsafe signal code, 100k fuzz cases, and stays under 28 microseconds under UMA load.",
                "13 KB · 0 panics · 100k",
                C_EMERALD,
            )
            img_sil = director.glide_and_click(browser, img_bbl_top, "#tab-silicon", cam_full, cap_5a, after_wait_s=0.30)
            img_sil_t4 = director.glide_and_click(
                browser,
                img_sil,
                '#foundry-turn-list button[data-turn="4"]',
                cam_full,
                cap_5a,
                click_color=C_INDIGO,
                after_wait_s=0.22,
            )
            wx, wy, ww, wh = browser.element_norm_box("#canvas-wcet")
            cam_wcet = CameraState(zoom=1.01, cx=0.50, cy=clamp(wy + wh * 0.48, 0.34, 0.62), full_bleed=1.0)
            director.move_camera(img_sil_t4, cam_full, cam_wcet, cap_5a, 0.60, whoosh=True)
            director.hold(img_sil_t4, cam_wcet, cap_5a, 3.8)
            director.move_camera(img_sil_t4, cam_wcet, cam_full, cap_5a, 0.45, whoosh=False)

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
                director.hold(f_vp_frame, cam_full, cap_5b, 3.4)

            if foundry_art.exists():
                f_art_frame = comp.wrap_desktop_capture(
                    Image.open(foundry_art).convert("RGB"),
                    "Elodin Foundry Verification Artifacts  ·  fifo_500ms_rescued_verif_b4228c",
                    "verify_contract -> SHA-256 e3bce294c19a / d3357005b23b",
                    "2/2 contracts PASS · 0.697 m",
                )
                director.log_audio("chime")
                director.hold(f_art_frame, cam_full, cap_5b, 3.4)

            # ------------------------------------------------------------------
            # CHAPTER 6: ONE-COMMAND REPRODUCTION & MACBOOK OUTRO PULL-BACK
            # ------------------------------------------------------------------
            browser.click("#tab-redteam")
            time.sleep(0.25)
            outro_screen = browser.capture_pil()

            outro_lines = [
                ("aleph-margin", "h1", (247, 244, 236, 255)),
                ("github.com/raaaaaif/aleph-margin   ·   ./scripts/reproduce_all.sh", "mono", (136, 222, 159, 255)),
            ]
            cap_6a = CaptionState(
                5,
                "REPRODUCE",
                "Try it live or deploy straight to Aleph.",
                "Run the 3D Red-Team sandbox or .bbl auditor in any browser, verify 8 local gates, or deploy directly via the NixOS flake.",
                "8/8 gates · 17 SHA-256",
                C_EMERALD,
            )
            director.pull_back_to_laptop(outro_screen, cap_6a, outro_lines, hero_scale=0.62, dur_s=2.2, hold_s=4.2)

        total_dur_s = director.finalize_audio(writer)
        size_mb = OUT_MP4.stat().st_size / (1024 * 1024)
        print(f"[DONE] {OUT_MP4} ({total_dur_s:.2f}s, {size_mb:.2f} MiB) in {time.time() - t_start:.1f}s")
    finally:
        httpd.shutdown()


if __name__ == "__main__":
    main()
