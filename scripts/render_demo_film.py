#!/usr/bin/env python3
"""Studio-grade 1080p 30fps launch film director for aleph-margin (v3: Live 3D WASM + Live gpt-6-luna Elodin Foundry UI).

Run:
  FOUNDRY_LIVE_DIR=/path/to/foundry_live_capture uv run --with pillow --with numpy --with scipy scripts/render_demo_film.py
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
FOUNDRY_LIVE_DIR = Path(os.environ.get("FOUNDRY_LIVE_DIR", str(REPO_ROOT / "foundry_campaign")))
OUT_DIR = REPO_ROOT / "media"
OUT_MP4 = OUT_DIR / "aleph_margin_demo_1080p.mp4"

CHAPTERS = [
    "THE HIDDEN CRASH",
    "ELODIN FOUNDRY",
    "LIVE RESCUE",
    "REAL FIRMWARE",
    "REAL FLIGHTS",
    "CHIP TO REPRO",
]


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


def _load_rgb(path: Path) -> Image.Image:
    return Image.open(path).convert("RGB")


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

            # Cold-open frame: Tab 1 mid-freeze (45 orange queued frames + Hero SOTA KPI Strip visible)
            _rt_preset_paused(browser, 1)
            for _ in range(16):
                _rt_step(browser, 5)
            time.sleep(0.15)

            director = TimelineDirector(comp, writer, total_est_s=72.55)
            cam_laptop = CameraState(zoom=1.0, cx=0.5, cy=0.5, laptop_mix=1.0, laptop_scale=0.62)
            cam_full = CameraState(zoom=1.0, cx=0.5, cy=0.5, laptop_mix=0.0, laptop_scale=0.62)

            # ------------------------------------------------------------------
            # CHAPTER 1: THE HIDDEN CRASH (MACBOOK HERO + LIVE 3D FIFO BREACH)
            # ------------------------------------------------------------------
            hero_intro_img = browser.capture_pil()
            intro_header = [
                ("aleph-margin", "h1", (247, 244, 236, 255)),
                ("Live 3D Rust WASM  ·  Elodin Foundry  ·  Betaflight 2026.6.1  ·  Cortex-M7", "sub", (159, 154, 144, 255)),
            ]
            cap_1a = CaptionState(
                0,
                "THE HIDDEN CRASH",
                "Why a recovered drone still crashes.",
                "Freeze an onboard computer for 0.5 s in wind, and backed-up old readings steer it into the wall even after recovery.",
                "WASM == ARM64 0xd93f",
                C_EMERALD,
            )
            director.hold(hero_intro_img, cam_laptop, cap_1a, 3.6, end_card_lines=intro_header)

            cap_1b = CaptionState(
                0,
                "THE HIDDEN CRASH",
                "One 13 KB Rust core from browser to chip.",
                "This live 3D sandbox runs the exact same no_std flight guard verified on Betaflight SITL, live elodin-db, and Cortex-M7.",
                "13 KB · 0 panics",
                C_AMBER,
            )
            director.hold(hero_intro_img, cam_laptop, cap_1b, 3.5, end_card_lines=intro_header)
            director.push_in_from_laptop(hero_intro_img, cap_1b, intro_header, hero_scale=0.62, dur_s=1.9)

            # Live 30 fps Drill 01: FIFO queue buildup -> 1,140 ms early alert -> 1.31 m wall breach
            _rt_preset_paused(browser, 1)
            img_rt_start = browser.capture_pil()
            sx, sy, sw, sh = browser.element_norm_box("#panel-redteam .stage-card")
            cam_rt_stage = CameraState(zoom=1.01, cx=0.50, cy=clamp(sy + sh * 0.48, 0.36, 0.62), full_bleed=1.0)

            cap_1c = CaptionState(
                0,
                "THE HIDDEN CRASH",
                "Watch the stale queue breach the wall.",
                "The cyan ghost drops old frames and clears at 0.89 m. Steering on the orange FIFO backlog hits the wall after a 1.1 s alert.",
                "1,140 ms lead · 1.31 m",
                C_CORAL,
            )
            director.move_camera(img_rt_start, cam_full, cam_rt_stage, cap_1c, 0.55, whoosh=True)

            thud_fired = False
            for _ in range(104):
                snap = _rt_step(browser, 3)
                if not thud_fired and snap.get("wall_breached"):
                    director.log_audio("thud")
                    thud_fired = True
                director.emit(browser.capture_pil(), cam_rt_stage, cap_1c, cursor_visible=False)

            img_d1_end = browser.capture_pil()
            director.hold(img_d1_end, cam_rt_stage, cap_1c, 1.5)
            director.move_camera(img_d1_end, cam_rt_stage, cam_full, cap_1c, 0.40, whoosh=False)

            # ------------------------------------------------------------------
            # CHAPTER 2: LIVE ELODIN FOUNDRY HYBRID UI (REAL gpt-6-luna RUN!)
            # ------------------------------------------------------------------
            type_frames = sorted(FOUNDRY_LIVE_DIR.glob("01_type_*.png"))
            exec_frames = sorted(FOUNDRY_LIVE_DIR.glob("02_exec_*.png"))
            f_ready = FOUNDRY_LIVE_DIR / "00_ready.png"
            f_done_vp = FOUNDRY_LIVE_DIR / "03_done_viewport.png"
            f_done_ver = FOUNDRY_LIVE_DIR / "04_done_verify.png"

            if f_ready.exists() and type_frames and exec_frames:
                cap_2a = CaptionState(
                    1,
                    "ELODIN FOUNDRY",
                    "Testing a fix live in Elodin Foundry.",
                    "I typed a direct request into Elodin Foundry using its cheapest small model to verify estimate-only flight and test a filter.",
                    "gpt-6-luna · $0.26 cap",
                    C_INDIGO,
                )
                director.log_audio("whoosh")
                director.hold(_load_rgb(f_ready), cam_full, cap_2a, 0.55)

                # Smooth real typing sequence (24 live Retina frames x 3 ticks = 2.4 s)
                for idx, tf in enumerate(type_frames):
                    if idx % 6 == 0:
                        director.log_audio("click")
                    img_t = _load_rgb(tf)
                    for _ in range(3):
                        director.emit(img_t, cam_full, cap_2a, cursor_visible=False)
                director.log_audio("click")

                # Live streaming gpt-6-luna execution (workspace_inspect -> sim_validate -> sim_run x2 -> verify_contract)
                cap_2b = CaptionState(
                    1,
                    "ELODIN FOUNDRY",
                    "Even small gpt-6-luna verifies a 53% cut.",
                    "Foundry's compiler and verifier guided gpt-6-luna through zero-leak checks, both sims, and a 53% drift drop for half a cent.",
                    "$0.0044 · 0 truth leaks",
                    C_EMERALD,
                )
                for idx, ef in enumerate(exec_frames):
                    img_e = _load_rgb(ef)
                    reps = 4 if idx < len(exec_frames) - 1 else 6
                    for _ in range(reps):
                        director.emit(img_e, cam_full, cap_2b, cursor_visible=False)

                if f_done_vp.exists():
                    director.log_audio("chime")
                    director.hold(_load_rgb(f_done_vp), cam_full, cap_2b, 2.2)

                if f_done_ver.exists():
                    cap_2c = CaptionState(
                        1,
                        "ELODIN FOUNDRY",
                        "Signed contract proof before deployment.",
                        "Foundry checked finiteness and the 1.25 m wall bound independently with a SHA-256 hash before moving parameters into Rust.",
                        "PASS 2/2 · sha256",
                        C_EMERALD,
                    )
                    cam_ver_bleed = CameraState(zoom=1.01, cx=0.50, cy=0.48, full_bleed=1.0)
                    img_ver = _load_rgb(f_done_ver)
                    director.log_audio("whoosh")
                    director.move_camera(img_ver, cam_full, cam_ver_bleed, cap_2c, 0.45, whoosh=False)
                    director.hold(img_ver, cam_ver_bleed, cap_2c, 3.2)
                    director.move_camera(img_ver, cam_ver_bleed, cam_full, cap_2c, 0.35, whoosh=False)

            # ------------------------------------------------------------------
            # CHAPTER 3: LIVE RESCUE & MOTOR FAULT SEPARATION (BACK IN TAB 1)
            # ------------------------------------------------------------------
            cap_3a = CaptionState(
                2,
                "LIVE RESCUE",
                "Auto safety filter saves the stalled drone.",
                "Dropped into compiled Rust, the Foundry filter stays dormant in clean flight, keeps frame order intact, and holds drift to 0.55 m.",
                "0.55 m CLEAR · FIFO",
                C_EMERALD,
            )
            director.log_audio("whoosh")
            img_p3_click = director.glide_and_click(
                browser, img_d1_end, "#btn-preset-3", cam_full, cap_3a, click_color=C_EMERALD, after_wait_s=0.08
            )
            _rt_preset_paused(browser, 3)
            director.move_camera(img_p3_click, cam_full, cam_rt_stage, cap_3a, 0.45, whoosh=True)

            chime_fired = False
            for _ in range(96):
                snap = _rt_step(browser, 3)
                if not chime_fired and snap.get("filter_engaged"):
                    director.log_audio("chime")
                    chime_fired = True
                director.emit(browser.capture_pil(), cam_rt_stage, cap_3a, cursor_visible=False)

            img_d3_end = browser.capture_pil()
            director.hold(img_d3_end, cam_rt_stage, cap_3a, 1.4)
            director.move_camera(img_d3_end, cam_rt_stage, cam_full, cap_3a, 0.40, whoosh=False)

            cap_3b = CaptionState(
                2,
                "LIVE RESCUE",
                "Zero false alarms, then broken motor isolated.",
                "Add 30% extra weight and 50 ppm clock drift with zero false alarms, then cut Motor 0 to blame hardware instead of timing lag.",
                "plant 6.05 · 3/3 drills",
                C_AMBER,
            )
            img_p2_click = director.glide_and_click(
                browser, img_d3_end, "#btn-preset-2", cam_full, cap_3b, click_color=C_AMBER, after_wait_s=0.08
            )
            _rt_preset_paused(browser, 2)
            director.move_camera(img_p2_click, cam_full, cam_rt_stage, cap_3b, 0.40, whoosh=True)

            motor_alarm_chime = False
            for _ in range(70):
                snap = _rt_step(browser, 5)
                if not motor_alarm_chime and snap.get("root_cause") == "ACTUATOR_PLANT_FAULT":
                    director.log_audio("chime")
                    motor_alarm_chime = True
                director.emit(browser.capture_pil(), cam_rt_stage, cap_3b, cursor_visible=False)

            img_d2_end = browser.capture_pil()
            director.hold(img_d2_end, cam_rt_stage, cap_3b, 1.5)
            director.move_camera(img_d2_end, cam_rt_stage, cam_full, cap_3b, 0.40, whoosh=False)

            # ------------------------------------------------------------------
            # CHAPTER 4: REAL BETAFLIGHT 2026.6.1 8 KHZ SITL & LIVE ELODIN-DB
            # ------------------------------------------------------------------
            cap_4a = CaptionState(
                3,
                "REAL FIRMWARE",
                "893 ms early on real Betaflight firmware.",
                "Running real Betaflight 2026.6.1 in 8 kHz lockstep beats Margin v1's 623 ms twin alert without needing any reference flight.",
                "893 ms PW · 1.072 m fix",
                C_CORAL,
            )
            img_sitl = director.glide_and_click(browser, img_d2_end, "#tab-sitl", cam_full, cap_4a, after_wait_s=0.25)
            _set_sitl_frame(browser, 105)
            time.sleep(0.15)
            img_sitl = browser.capture_pil()
            director.hold(img_sitl, cam_full, cap_4a, 2.8)

            img_sitl_fix = director.glide_and_click(
                browser, img_sitl, '[data-id="type2_fifo_500ms_rescued"]', cam_full, cap_4a, click_color=C_EMERALD, after_wait_s=0.20
            )
            director.log_audio("chime")
            director.hold(img_sitl_fix, cam_full, cap_4a, 2.4)

            y_edb = browser.element_scroll_y("#edb-audit-table", top_margin_px=130.0)
            cap_4b = CaptionState(
                3,
                "REAL FIRMWARE",
                "Real bug found and fixed in elodin-db.",
                "Unmodified elodin-db queues 1,351 stale frames on a stall. My native Rust Impeller2 fix drops sensor age from 300 to 0.39 ms.",
                "300 -> 0.39 ms AoI",
                C_EMERALD,
            )
            img_edb = director.smooth_scroll(browser, 0.0, y_edb, cam_full, cap_4b, dur_s=0.65)
            ex, ey, ew, eh = browser.element_norm_box("#edb-audit-table")
            cam_edb = CameraState(zoom=1.01, cx=0.50, cy=clamp(ey + eh * 0.45, 0.36, 0.68), full_bleed=1.0)
            director.move_camera(img_edb, cam_full, cam_edb, cap_4b, 0.50, whoosh=True)
            director.hold(img_edb, cam_edb, cap_4b, 3.8)
            director.move_camera(img_edb, cam_edb, cam_full, cap_4b, 0.40, whoosh=False)
            browser.set_scroll(0.0)
            time.sleep(0.10)
            img_sitl_top = browser.capture_pil()

            # ------------------------------------------------------------------
            # CHAPTER 5: REAL PHYSICAL QUADCOPTER BLACKBOX + LIVE WASM PARITY
            # ------------------------------------------------------------------
            cap_5a = CaptionState(
                4,
                "REAL FLIGHTS",
                "Live blackbox audit on 237k real frames.",
                "Drop any real quadcopter .bbl log into the browser. Compiled Rust decodes 237,015 real frames locally with bit-exact parity.",
                "237k frames · BIT-EXACT",
                C_EMERALD,
            )
            img_bbl_init = director.glide_and_click(browser, img_sitl_top, "#tab-blackbox", cam_full, cap_5a, after_wait_s=0.25)
            director.glide_and_click(
                browser,
                img_bbl_init,
                "#sample-buttons button:nth-child(4)",
                cam_full,
                cap_5a,
                click_color=C_EMERALD,
                after_wait_s=0.85,
            )
            browser.wait_for(
                "document.getElementById('bf-parity') && document.getElementById('bf-parity').textContent.includes('BIT-EXACT')",
                timeout_s=12.0,
            )
            time.sleep(0.18)
            img_bbl_done = browser.capture_pil()
            director.log_audio("chime")
            director.hold(img_bbl_done, cam_full, cap_5a, 3.2)

            y_pareto = browser.element_scroll_y("#canvas-pareto", top_margin_px=92.0)
            cap_5b = CaptionState(
                4,
                "REAL FLIGHTS",
                "12x fewer false alarms across 13 real logs.",
                "Tested on 13 physical flights up to 1,831 deg/s with zero synthetic logs, margin-core beats Gaussian CUSUM by 12x.",
                "1.75% FPR · 4/6 faults",
                C_EMERALD,
            )
            img_pareto = director.smooth_scroll(browser, 0.0, y_pareto, cam_full, cap_5b, dur_s=0.65)
            px, py, pw, ph = browser.element_norm_box("#canvas-pareto")
            cam_pareto = CameraState(zoom=1.01, cx=0.50, cy=clamp(py + ph * 0.55, 0.36, 0.68), full_bleed=1.0)
            director.move_camera(img_pareto, cam_full, cam_pareto, cap_5b, 0.50, whoosh=True)
            director.hold(img_pareto, cam_pareto, cap_5b, 3.6)
            director.move_camera(img_pareto, cam_pareto, cam_full, cap_5b, 0.40, whoosh=False)
            browser.set_scroll(0.0)
            time.sleep(0.10)
            img_bbl_top = browser.capture_pil()

            # ------------------------------------------------------------------
            # CHAPTER 6: CORTEX-M7, 100K FUZZ, UMA WCET & MACBOOK OUTRO
            # ------------------------------------------------------------------
            cap_6a = CaptionState(
                5,
                "CHIP TO REPRO",
                "13 KB on Cortex-M7 with zero possible panics.",
                "The same core fits in 1.2% of Aleph's STM32H747 Flash, passes 100k fuzz tests, and runs under 28 microseconds under UMA load.",
                "13 KB · 0 panics · 100k",
                C_EMERALD,
            )
            img_sil = director.glide_and_click(browser, img_bbl_top, "#tab-silicon", cam_full, cap_6a, after_wait_s=0.25)
            img_sil_t4 = director.glide_and_click(
                browser,
                img_sil,
                '#foundry-turn-list button[data-turn="4"]',
                cam_full,
                cap_6a,
                click_color=C_INDIGO,
                after_wait_s=0.20,
            )
            wx, wy, ww, wh = browser.element_norm_box("#canvas-wcet")
            cam_wcet = CameraState(zoom=1.01, cx=0.50, cy=clamp(wy + wh * 0.48, 0.34, 0.62), full_bleed=1.0)
            director.move_camera(img_sil_t4, cam_full, cam_wcet, cap_6a, 0.50, whoosh=True)
            director.hold(img_sil_t4, cam_wcet, cap_6a, 3.8)
            director.move_camera(img_sil_t4, cam_wcet, cam_full, cap_6a, 0.40, whoosh=False)

            browser.click("#tab-redteam")
            time.sleep(0.25)
            outro_screen = browser.capture_pil()

            outro_lines = [
                ("aleph-margin", "h1", (247, 244, 236, 255)),
                ("github.com/raaaaaif/aleph-margin   ·   ./scripts/reproduce_all.sh", "mono", (136, 222, 159, 255)),
            ]
            cap_6b = CaptionState(
                5,
                "CHIP TO REPRO",
                "Try it live or deploy straight to Aleph.",
                "Test the 3D sandbox and .bbl auditor in any browser, run 8 local verification gates, or deploy straight to Aleph via NixOS.",
                "8/8 gates · 17 SHA-256",
                C_EMERALD,
            )
            director.pull_back_to_laptop(outro_screen, cap_6b, outro_lines, hero_scale=0.62, dur_s=2.2, hold_s=4.2)

        total_dur_s = director.finalize_audio(writer)
        size_mb = OUT_MP4.stat().st_size / (1024 * 1024)
        print(f"[DONE] {OUT_MP4} ({total_dur_s:.2f}s, {size_mb:.2f} MiB) in {time.time() - t_start:.1f}s")
    finally:
        httpd.shutdown()


if __name__ == "__main__":
    main()
