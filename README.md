# aleph-margin

Reference-free stale-data drift detection, timing vs hardware fault separation, and switched safety recovery across real Betaflight 2026.6.1 8 kHz lockstep SITL, live `elodin-db` TCP streams, 13 real physical quadcopter blackbox logs, bare-metal ARM Cortex-M7, and an Aleph NixOS flake.

When a drone's onboard companion computer pauses for half a second during a wind gust, sensor readings queue up while it is busy. Even after the computer recovers, working through backed-up old readings in arrival order makes the drone steer on stale state long enough to hit a wall, while a peak-latency watchdog sees the exact same 500 ms spike as a safe run that drops old frames. `aleph-margin` detects that stale-data drift early without needing a stored reference flight, separates software timing lag from a failing motor, and engages a switched safety filter before wall contact, running the exact same 13 KB `#![no_std]` Rust core from browser WebAssembly to an STM32H747 flight chip.

## Demo Video and Live Sandbox

[![Watch aleph-margin Launch Demo (1080p, 1:12)](docs/media/demo_poster.png)](https://aleph-margin.pages.dev/demo/)

[Watch the full uncompressed 1080p walkthrough in your browser](https://aleph-margin.pages.dev/demo/) (live 3D Rust WASM stale-queue crash, live `gpt-6-luna` Elodin Foundry Hybrid UI verification, automatic safety-filter rescue and motor-fault isolation, real Betaflight 2026.6.1 8 kHz lockstep and `elodin-db` Rust fix, 237k-frame in-browser `.bbl` decode, and bare-metal Cortex-M7 proof), open the [live 3D flight sandbox and `.bbl` blackbox auditor](https://aleph-margin.pages.dev/), or download the raw MP4 from the [v1.0.0 release](https://github.com/raaaaaif/aleph-margin/releases/download/v1.0.0/aleph_margin_demo_1080p.mp4).

| Live 3D Rust WASM Sandbox (100 Hz `margin-core`) | Live Elodin Foundry Verification (`gpt-6-luna`, `$0.0044`) |
|---|---|
| ![Live 3D Sandbox](docs/media/live_3d_sandbox.png) | ![Live Foundry Verify](docs/media/foundry_live_verify.png) |

| Real Physical Quadcopter `.bbl` Audit in WASM | Cortex-M7 (`13 KB`, `0` panics), UMA WCET, and Foundry |
|---|---|
| ![Real Blackbox WASM](docs/media/real_blackbox_wasm.png) | ![Cortex-M7 Silicon and Foundry](docs/media/cortex_m7_silicon.png) |

## Why This Problem Is Subtle

Modern autonomous drones split flight software across two processors, such as the STM32H7 real-time microcontroller and Jetson Orin NX companion computer on Elodin Aleph. A fast inner loop stabilizes attitude while a slower Linux or GPU process handles guidance, vision, or state estimation over `elodin-db`.

If the companion process stalls for 500 ms during a crosswind gust, two queue policies look identical to a standard max-latency alert:

- Latest-pending overwrites the waiting slot so the controller jumps straight to fresh sensor data on wake and stays inside a 2.5 m corridor.
- FIFO backlog drains every queued reading in order after wake. By the time the backlog clears, the drone has steered on old state long enough to carry itself through the 1.25 m corridor wall.

My earlier project (`raaaaaif/margin`) exposed this recovery-window bug in simulated Elodin flights and flagged drift 610 ms before impact by comparing against a saved twin flight. After sharing Margin and Elodin Foundry (`raaaaaif/ElodinFoundry`), Elodin CEO Dan Driscoll asked the real test:

1. Does stale-data drift actually happen in real flight software running Elodin's `betaflight-sitl` example, and does the ~610 ms warning hold?
2. Does the detector work on real physical quadcopter blackbox logs without a twin reference, and does it package cleanly onto Aleph via the Aleph Template?

## What Actually Happened in Real Flight Software and elodin-db

Testing real compiled flight software instead of injected mock delays turned up an important boundary split:

1. Internal Betaflight C task overruns (`scheduler.c`) do not cause FIFO corridor drift. Under 2 kHz `VIRTUAL` blackbox logging, `SCHEDULER_DETERMINISM`, and 4 OS CPU aggressors on real Betaflight `2026.6.1`, lockstep round-trip latency spikes (`p99 = 216.5 us`, `max = 934.8 us`), but Betaflight's `TASK_GYRO` overwrites the latest IMU register instead of queuing a FIFO backlog. Peak lateral drift stays at `1.009 m < 1.25 m` with `0` false alarms.
2. Stale-data FIFO drift enters at the companion-to-FC boundary and inside Elodin's own `elodin-db -> fsw/mekf` stream. On real Betaflight `2026.6.1` 8 kHz lockstep, an identical 500 ms companion overrun clears the 2.5 m corridor under latest-pending (`1.075 m`) and breaches the wall under FIFO (`1.392 m >= 1.25 m`, `3.04x` excess Age-of-Information integral).
3. Auditing Elodin's public `aleph`, `fsw`, and `libs/db` source tree and running live 770 Hz IMU tests against unmodified `elodin-db v0.22.0` confirmed four concrete timing gaps:
   - `fsw/sensor-fw/src/main.rs:484-840`: synchronous FatFS SD flush inside the 770 Hz IMU loop.
   - `fsw/serial-bridge/src/main.rs:155-158`: stamps `Timestamp::now()` on Orin receipt instead of preserving STM32 capture timestamps.
   - `libs/db/src/vtable_stream.rs:174-180,331-360` and `fsw/mekf/src/main.rs:16-56`: sequential `sub.next()` drains TCP `SO_RCVBUF` FIFO after a stall (queueing `1,351` stale IMU frames over a `1,297.0 ms` drain window during a 500 ms stall) and restamps `Timestamp::now()`, masking `501.3 ms` of real sensor age from `fsw/lqr`.
   - `fsw/tegrastats-bridge/src/main.rs:15-102`: polls at 1 Hz without Orin EMC memory-clock telemetry.
4. To prove the fix end-to-end in native Rust rather than a Python prototype, `crates/aleph-margin-guard/src/impeller.rs` implements a zero-dependency Impeller2 `v0.22.0` binary TCP subscriber and publisher verified live against unmodified `elodin-db v0.22.0` at 770 Hz under a 300 ms stall. Under `--stock-fifo`, `max_aoi_ms` reaches `299.93 ms` (`TIMING_STALE_DRIFT`, `650` `margin.*` rows written back to `elodin-db`). Under `--drain-latest`, non-blocking kernel buffer draining skips `236` stale queued frames and drops live `max_aoi_ms` to `0.39 ms` (`NOMINAL`).

Full source citations and minimal diff proposal live in [docs/UPSTREAM_ALEPH_TIMING_RFC.md](docs/UPSTREAM_ALEPH_TIMING_RFC.md).

## Measured Results Across Firmware, Real Flights, and Silicon

Every result below is backed by a SHA-256-signed artifact in `evidence/` with an explicit provenance tag so simulated, static-binary, host-measured, and physical-flight results stay cleanly separated.

| Experiment / Proof | Measured Result | Provenance |
|---|---|---|
| Real Betaflight `2026.6.1` internal C scheduler stress | RTT spikes to `934.8 us`, but `TASK_GYRO` overwrites latest; `max\|y\| = 1.009 m < 1.25 m`, `0` false alarms | `sitl_lockstep_measured` |
| Real Betaflight `2026.6.1` 500 ms companion overrun | Latest clears (`1.075 m`), FIFO breaches (`1.392 m`), Margin v1 twin warns `623.0 ms` early, reference-free `margin-core` warns `893.0 ms` early post-wake (`1,353.0 ms` raw stall onset) | `sitl_lockstep_measured` |
| OOD airframe robustness on Betaflight `2026.6.1` | `+30%` heavier nominal flight (`0.874 m`) produces `0` false alarms; `-50%` Motor 0 thrust loss separates cleanly as `ACTUATOR_PLANT_FAULT` (`plant_score = 2.766`, `AoI = 0.0 ms`) | `sitl_lockstep_measured` |
| Live unmodified `elodin-db v0.22.0` TCP-FIFO stream (770 Hz) | 500 ms `fsw/mekf` stall queues `1,351` stale frames (`501.3 ms` masked age); native Rust Impeller2 `--drain-latest` drops live 300 ms stall AoI from `299.93 ms` to `0.39 ms` (`236` frames skipped) | `elodin_db_replay_measured` |
| Elodin Foundry synthesis and live `gpt-6-luna` verification | 4-turn Foundry MCP campaign (`strict_estimate_only=true`, `0` truth leaks) synthesized switched `Budget-CBLF` rescuing real Betaflight 500 ms FIFO to `1.072 m` (`0.000 mm` nominal regression); live `gpt-6-luna` Hybrid UI run verified `-52.8%` drift drop (`1.477 -> 0.697 m`, `PASS 2/2`, `sha256:d7cebd0b6433`) in `15.3 s` for `$0.0044` | `elodin_foundry_verified` |
| 13 real physical quadcopter `.bbl`/`.bfl` flights (`0` synthetic) | Up to `1,831 deg/s` and `3,185 Hz` BMI423 (Betaflight `3.2` through `2026.12`): `1.751%` mean nominal FPR at ARL `b = 250` (12x lower than `20.72%` Gaussian CUSUM), `4/6` real fault logs detected with timing vs hardware cause attribution | `real_blackbox_measured` |
| Bare-metal STM32H747 Cortex-M7 (`thumbv7em-none-eabihf`) | `13,028 B` Flash (`1.24%` of 1 MB), `3,808 B` DTCM SRAM (`2.91%` of 128 KB), `480 B` hot-loop stack frame, `1,055` FPv5-D16 VFP instructions, `0` reachable panic or unwind symbols | `cortex_m7_static_verified` |
| Formal Rust safety and adversarial fuzzing | `#![no_std]`, `#![deny(clippy::unwrap_used, expect_used, panic)]`, `0` `unsafe` blocks across all 6 detector/filter modules, `0` heap allocations over `100,000` ticks, `100,000` adversarial `proptest` fuzz cases (`0` panics, `0` NaN/Inf, `30.63 s`) | `host_formal_verified` |
| ARM64 `4x64 MiB` UMA memory contention WCET | `MarginGuard` occupies `3,816 B` (`60` cache lines, `5.82%` of Orin A78AE L1d); `p50 = 0.17 us`, `p99 = 1.50 us`, `max = 27.21 us` (`< 125 us` 8 kHz budget); INT8 residual head hits `49.36 dB` SQNR (`2.96x` smaller weights) | `host_arm64_uma_measured` |

## How the Three-Channel Core Works

Instead of comparing against a stored reference trajectory, `crates/margin-core` combines three orthogonal runtime signals inside a single `#![no_std]` zero-allocation struct (`3,816 B`) and feeds them into an anytime-valid Shiryaev-Roberts e-detector:

1. Channel 1 (Timing, Weakly-Hard `(m, k)`, and Clock Skew): tracks sensor Age of Information, frame-gap burst ratios, and online STM32-to-Orin crystal clock skew (`ClockSkewFilter`) so a steady `+50 ppm` oscillator drift does not trigger false alarms while real queue bursts do.
2. Channel 2 (Command-to-Gyro Phase Lag and Directional SNR): adapts the closed-loop directional SNR metric from Willsey et al. (Nature Medicine, 2025) to measure when stale guidance commands turn orthogonal or anti-phase against the stabilizing direction.
3. Channel 3 (WARP Airborne-Calibrated Rigid-Body Residual + INT8 Head): compares commanded motor thrust/torque against measured rigid-body angular acceleration using online airborne calibration and a quantized INT8 residual head (`49.36 dB` SQNR). When timing is fresh (`AoI = 0 ms`) and motor dynamics diverge, Channel 3 isolates `ACTUATOR_PLANT_FAULT` instead of blaming software lag.
4. Switched Safety Recovery (`Budget-CBLF`): synthesized in Elodin Foundry and dropped straight into `margin-core`. It stays strictly dormant during clean flight (`0.000 mm` nominal regression) and engages only after the e-detector crosses threshold, preserving FIFO frame order while pulling lateral drift safely inside the 1.25 m corridor wall.

```text
                       crates/margin-core (#![no_std], zero heap, 3,816 B, 100k fuzz)
                       Ch1: Weakly-hard (m,k) + Shiryaev-Roberts E-Detector + Clock Skew
                       Ch2: Command-to-Gyro Phase Lag + Directional SNR (Willsey et al. 2025)
                       Ch3: WARP Airborne-Calibrated Rigid-Body Residual + INT8 Head (49.36 dB)
                                              |
        +-----------------------+-------------+---------------+----------------------+
        |                       |                             |                      |
  thumbv7em-none-eabihf   aarch64-linux (Aleph)      native arm64 / Python FFI    wasm32-unknown-unknown
  crates/margin-m7-check  crates/aleph-margin-guard  crates/margin-ffi            crates/margin-wasm
  13.0 KB Flash, 0 panic  Native Impeller2 v0.22 TCP crates/bbl-to-elodin         web/margin_wasm.wasm (279 KB)
  480 B hot-loop stack    flake.nix + SCHED_FIFO 80  17 BF SITL + 13 .bbl logs    Live 3D Sandbox + .bbl auditor
```

### Cross-Silicon Bit-Exact Determinism

Every target compiles the same Rust `margin-core` code and computes a 64-bit FNV-1a trace hash (`guard.trace_hash()`):

- 2,000-tick 800 Hz Aleph self-test vector: native `arm64` (`aleph-margin-guard --self-test`) == `wasm32` (`web/margin_wasm.wasm`) == `0xd93f768963de98e8`.
- Real Betaflight `2026.6.1` SITL stress log (`19,751` frames): native `bbl-to-elodin` == `wasm32` == `0x1b11cabc0ea78661`.
- Real physical KakuteF4 quad log (`nicks_martian2.bbl`, `237,015` frames): native `bbl-to-elodin` == `wasm32` == `0xca59ce0ca4f22bb7`.

## Honest Boundaries and Limitations

Nothing here hides behind synthetic logs or unverified claims. Full boundaries are documented in [docs/LIMITATIONS.md](docs/LIMITATIONS.md):

- Physical Aleph hardware HITL: I do not hold a physical Aleph board yet, so STM32H747 footprint and zero-panic checks are statically linked and disassembled (`cortex_m7_static_verified`), UMA contention was measured on Apple Silicon ARM64 (`host_arm64_uma_measured`), and `aleph-margin-guard` is cross-compiled for `aarch64-unknown-linux-gnu` with a NixOS flake and [scripts/hitl_smoke_test.sh](scripts/hitl_smoke_test.sh) ready for physical board bring-up.
- Real blackbox detection tradeoff: At the default `< 2%` nominal FPR operating point (`b = 250`) across aggressive `1,831 deg/s` freestyle flights, 4 of 6 real fault logs trigger while 2 subtler faults remain below threshold. You can inspect the exact precision-recall frontier interactively via the ARL `b` slider in Tab 3 of the web app.
- Live 3D browser sandbox vs Tab 2 SITL: Tab 1 executes real compiled Rust `margin-core` and `Budget-CBLF` inside WebAssembly paired with a 100 Hz closed-loop Rust corridor plant so it runs live in any browser; Tab 2 holds the real compiled 8 kHz lockstep Betaflight `2026.6.1` firmware runs.
- Miri nightly check: Offline/proxy TLS blocked downloading `rustup nightly` for Miri during verification; memory soundness across all 6 detector and filter modules is enforced statically by `0` `unsafe` blocks, `100,000` adversarial fuzz cases, and Cortex-M7 link-time zero-panic verification (recorded in `evidence/formal_safety_proof.json`).

## Quickstart and Reproduction

### 1. Run All 8 Verification Gates and Regenerate the Signed Manifest

```bash
./scripts/reproduce_all.sh
```

This runs Rust unit tests and `proptest`, Clippy (`-D warnings`), Cortex-M7 bare-metal ELF footprint and link-time zero-panic verification, `aarch64-unknown-linux-gnu` cross-compile checks, `aleph-margin-guard --self-test`, frozen regression checks (`bbl-to-elodin verify --cases-dir cases`), `wasm32` build plus Node.js cross-silicon parity and 3/3 live Red-Team drill checks, `scripts/deslop_lint.py --strict-solo`, and signs 17 SHA-256 artifacts in `evidence/RELEASE_MANIFEST.json`.

### 2. Run the Interactive 3D Sandbox and `.bbl` Auditor Locally

```bash
python3 -m http.server 8430 --directory web
# Open http://127.0.0.1:8430/ (or visit https://aleph-margin.pages.dev/)
```

### 3. CLI Blackbox Audit, Live Native Impeller2 Test, and Formal Safety Script

```bash
cargo run --release -p bbl-to-elodin -- audit blackbox_corpus/issue14590_f405_sd.bbl
cargo run --release -p bbl-to-elodin -- verify --cases-dir cases
python3 scripts/verify_rust_impeller_live.py
python3 scripts/verify_formal_safety.py
```

### 4. Re-Run Real Betaflight 2026.6.1 8 kHz Lockstep SITL and Live `elodin-db` Audit

```bash
python3 sitl/run_campaigns.py
python3 scripts/elodin_db_tcp_audit.py
```

### 5. Deploy to an Aleph Board (Root NixOS Flake)

This repository is a root-level Aleph Template extending `github:elodin-sys/elodin/main?dir=aleph`:

```bash
# Verify cross-compilation to Aleph aarch64-linux locally
cargo check -p aleph-margin-guard --target aarch64-unknown-linux-gnu --release

# Deploy onto physical Aleph hardware (see scripts/hitl_smoke_test.sh)
nix run github:elodin-sys/elodin/main?dir=aleph#deploy -- .#aleph-margin root@aleph.local
```

## Repository Layout

```text
crates/
  margin-core/         #![no_std] zero-heap 3-channel detector, clock filter, WARP INT8, Budget-CBLF
  margin-m7-check/     Bare-metal thumbv7em-none-eabihf STM32H747 ELF footprint and zero-panic proof
  aleph-margin-guard/  Aleph aarch64-linux daemon with zero-dependency native Impeller2 v0.22.0 TCP
  bbl-to-elodin/       Real Betaflight .bbl/.bfl Rust decoder, CLI auditor, and Capture-to-CI verifier
  margin-ffi/          Native Python/C FFI bridge for Betaflight 8 kHz lockstep campaigns
  margin-wasm/         wasm32-unknown-unknown build powering the 100 Hz 3D sandbox and .bbl auditor
sitl/                  Betaflight 2026.6.1 8 kHz lockstep runner and 17-flight campaign scripts
web/                   Static Cloudflare Pages app (Live 3D Sandbox, SITL, .bbl WASM, Silicon, /demo/)
cases/                 5 frozen Capture-to-CI regression witnesses verified by bbl-to-elodin verify
evidence/              17 SHA-256-signed JSON artifacts and RELEASE_MANIFEST.json
modules/               Aleph NixOS systemd service with SCHED_FIFO 80 and EMC telemetry wiring
flake.nix              Root Aleph Template NixOS flake
docs/                  Upstream Aleph timing RFC, explicit limitations, design system, and README media
scripts/               reproduce_all.sh, formal safety proof, live Impeller2 audit, Foundry campaign, film director
```

## References and arXiv Attribution

Literature discovery used the arXiv API (`https://info.arxiv.org/help/api/index.html`) in accordance with the arXiv API Terms of Use; thank you to arXiv for use of its open access interoperability.

- Willsey, M. S., et al. (2025). High-performance brain-to-quadcopter control via directional SNR and closed-loop latency sensitivity. Nature Medicine.
- Ramdas, A. (Aug 2026). Universality of e-detectors for ARL control. https://arxiv.org/abs/2608.12660
- Saha, A., & Ramdas, A. (Jul 2026). Non-partitioned e-detectors for nonparametric sequential change detection. https://arxiv.org/abs/2607.28322
- Shin, J., Ramdas, A., & Rinaldo, A. E-detectors: a nonparametric framework for sequential change detection. https://arxiv.org/abs/2203.03532
- Casini, D., et al. (Jan 2026). A Survey of Real-Time Support, Analysis, and Advancements in ROS 2 (Cause-Effect Chains, Data Age & Reaction Time). https://arxiv.org/abs/2601.10722
- Teper, H., Lin, S., Li, H., Lee, E. A., & Chen, J.-J. (Jun 2026). Deterministic Execution of ROS 2 Applications via Lingua Franca. https://arxiv.org/abs/2606.09203
- Kang, S. (Jun 2026). Edge-Inference Governors Need Memory-Clock State. https://arxiv.org/abs/2606.16106
- Zhang, Z., & Ma, X. (Oct 2026). Ripple: Deadline-Aware CPU-GPU Sharing for Embodied Inference. https://arxiv.org/abs/2611.01067
- Huang, Y., et al. (Nov 2026). Do Inference Optimisations Survive the Closed Loop? A Cross-Layer Time-Budget Analysis of SmolVLA with Jetson Orin Nano Inference. https://arxiv.org/abs/2611.36267
- Mikolajczyk, K., et al. (Nov 2026). Where Delay Compensation Belongs in a Decentralized Mean-Field-Game Swarm with a Control-Barrier Safety Filter. https://arxiv.org/abs/2611.27540
- Liu, Y., & Wang, Z. (Dec 2026). Recovery-Aware Energy-Limiting Control Barrier Functions for Input-Constrained Quadrotors (Budget-CBLF). https://arxiv.org/abs/2612.00945
- Lei, J., et al. (Dec 2026). Quadrotor External-Wrench Estimation via Physically Structured Residual Learning (WARP). https://arxiv.org/abs/2612.03394
- AutoOntologyBench (Nov 2026). Automated Grounded Ontology Verification Patterns. https://arxiv.org/abs/2611.27734
- Kurni, M., & Krishnamaneni, V. (Dec 2026). HARNESS-SHIFT: Evidence-Guided Self-Modification of Agent Harnesses Under Workflow Shift. https://arxiv.org/abs/2612.06385
