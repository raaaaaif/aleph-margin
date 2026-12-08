# aleph-margin

**Reference-free stale-data drift detection, root-cause separation, and switched safety recovery across real Betaflight 2026.6.1 8 kHz lockstep SITL, live `elodin-db` TCP-FIFO streams, 13 real physical quadcopter blackbox logs, bare-metal ARM Cortex-M7, and an Aleph NixOS flake.**

**Live interactive 3D Rust WASM sandbox & `.bbl` auditor:** https://aleph-margin.pages.dev/

After my first Elodin work (`raaaaaif/margin` and `raaaaaif/ElodinFoundry`), Dan Driscoll asked two concrete follow-up questions:

1. In real flight software running Elodin's `betaflight-sitl` example, do real task overruns cause the same stale-data drift, and does the ~610 ms pre-impact warning hold?
2. Does the detector work on real physical quadcopter `.bbl` blackbox logs, and does the stack package cleanly onto Aleph via the Aleph Template?

This repository is my end-to-end engineering answer, built from a single `#![no_std]` zero-heap Rust core (`crates/margin-core`) compiled bit-identically across `thumbv7em-none-eabihf` (STM32H747 Cortex-M7), `aarch64-unknown-linux-gnu` (Aleph Orin NX with a zero-dependency native Rust Impeller2 `v0.22.0` TCP daemon), native `arm64`, and `wasm32-unknown-unknown` (powering both a live 100 Hz 3D Rust WASM Red-Team Flight Sandbox and an in-browser `.bbl` auditor).

---

## Direct Answer to the Follow-Up Questions

| Question / Experiment | Result | Provenance |
|---|---|---|
| Do **internal Betaflight C** task overruns (`scheduler.c`) cause FIFO corridor drift? | **No.** Under 2 kHz `VIRTUAL` blackbox logging + `SCHEDULER_DETERMINISM` + 4 OS CPU aggressors, lockstep RTT spikes (`p99 = 216.5 us`, `max = 934.8 us`), but Betaflight's `TASK_GYRO` overwrites the latest IMU register rather than queuing a FIFO backlog (`max|y| = 1.009 m < 1.25 m`, `0` false alarms). | `sitl_lockstep_measured` |
| Do **companion-to-FC** and **`elodin-db -> fsw/mekf`** boundaries queue FIFO stale drift? | **Yes.** On real Betaflight `2026.6.1` 8 kHz lockstep, an identical `500 ms` companion overrun clears the 2.5 m corridor under latest-pending (`1.075 m`) and breaches the wall under FIFO backlog (`1.392 m >= 1.25 m`, `3.04x` excess AoI integral). Live against unmodified `elodin-db v0.22.0` at 770 Hz, a `500 ms` `fsw/mekf` stall queues `1,351` stale IMU frames draining over `1,297.0 ms` while `Timestamp::now()` masks `501.3 ms` of real sensor age. The native Rust Impeller2 daemon reproduces the same stall live (`max_aoi_ms = 299.93 ms` FIFO -> `0.39 ms` with `--drain-latest`, skipping `236` stale frames) and writes `margin.*` rows back into `elodin-db`. | `sitl_lockstep_measured` + `elodin_db_replay_measured` |
| Does the **610 ms** warning hold on real Betaflight SITL? | **Yes, and reference-free beats it.** Margin v1's Twin-Reference Drift flags `623.0 ms` before impact. Reference-free `margin-core` (zero twin) flags `893.0 ms` before impact post-wake (`1,353.0 ms` raw stall onset) with `0` false alarms on nominal and `+30%` heavier OOD flights. | `sitl_lockstep_measured` |
| Can a Foundry-synthesized filter rescue FIFO without hurting nominal flight? | **Yes.** A 4-turn Elodin Foundry campaign (`strict_estimate_only=true`, `0` truth leaks) synthesized a threshold-switched `Budget-CBLF` filter (`verify_contract` SHA-256 verified) that keeps FIFO order intact, stays strictly off during nominal flight (`0.000 mm` regression), and pulls real Betaflight `500 ms` FIFO down from `1.392 m` to **`1.072 m < 1.25 m`**. | `elodin_foundry_verified` + `sitl_lockstep_measured` |
| Does it hold on **real physical quadcopter `.bbl` logs** (zero synthetic logs)? | **Yes.** Across 13 SHA-256-pinned real physical flights (up to `1,831 deg/s`, `3,185 Hz` BMI423, Betaflight `3.2` through `2026.12`), at default ARL `b = 250`, `margin-core` achieves **`1.751%`** mean nominal FPR across 7 aggressive flights (vs `20.72%` Gaussian CUSUM), detects `4/6` real fault logs, and separates `TIMING_STALE_DRIFT` (SD stalls `#14590`, Martian II) from `ACTUATOR_PLANT_FAULT` (FC freeze `#15816_02`, roll jump `#10792`). | `real_blackbox_measured` |
| Does `margin-core` fit on Aleph's **STM32H747 Cortex-M7** and **Orin NX** safely? | **Yes.** Bare-metal `thumbv7em-none-eabihf` ELF (`--gc-sections`, `opt-level=s`, LTO): **`13,028 B` Flash (`1.24%` of 1 MB)**, **`3,808 B` DTCM SRAM (`2.91%` of 128 KB)**, **`480 B`** hot-loop stack frame, **`1,055`** hardware FPv5-D16 VFP instructions, **`0` reachable panic or unwind symbols**, **`0` `unsafe` blocks** across all 6 detector/filter modules, and **`100,000` adversarial `proptest` fuzz cases** (`0` panics, `0` NaN/Inf, `0` heap allocs). On ARM64 under `4x64 MiB` UMA memory contention, `MarginGuard` (`3,816 B`, `60` cache lines = `5.82%` Orin A78AE L1d) runs at `p50 = 0.17 us`, `p99 = 1.50 us`, `max = 27.21 us` (`< 125 us` 8 kHz budget). | `cortex_m7_static_verified` + `host_formal_verified` + `host_arm64_uma_measured` |

---

## Architecture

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
  13.0 KB Flash, 0 panic  Native Impeller2 v0.22 TCP crates/bbl-to-elodin         web/margin_wasm.wasm (272 KB)
  480 B hot-loop stack    flake.nix + SCHED_FIFO 80  17 BF SITL + 13 .bbl logs    Live 3D Red-Team + .bbl auditor
```

### Cross-Silicon Bit-Exact Determinism

Every target runs the exact same Rust `margin-core` arithmetic and computes a 64-bit FNV-1a trace hash (`guard.trace_hash()`):

- 2,000-tick 800 Hz Aleph self-test vector: native `arm64` (`aleph-margin-guard --self-test`) == `wasm32` (`web/margin_wasm.wasm`) == **`0xd93f768963de98e8`**.
- Real Betaflight `2026.6.1` SITL stress log (`19,751` frames): native `bbl-to-elodin` == `wasm32` == **`0x1b11cabc0ea78661`**.
- Real physical KakuteF4 quad log (`nicks_martian2.bbl`, `237,015` frames): native `bbl-to-elodin` == `wasm32` == **`0xca59ce0ca4f22bb7`**.

---

## Upstream Aleph Findings (`docs/UPSTREAM_ALEPH_TIMING_RFC.md`)

Auditing Elodin's public `aleph` / `fsw` / `libs/db` source tree and running live 770 Hz IMU tests against unmodified `elodin-db v0.22.0` uncovered four concrete places where stale-data FIFO drift enters Aleph's flight path:

1. `fsw/sensor-fw/src/main.rs:484-840`: synchronous FatFS SD flush inside the 770 Hz IMU loop.
2. `fsw/serial-bridge/src/main.rs:155-158`: stamps `Timestamp::now()` on Orin receipt rather than preserving STM32 capture time.
3. `libs/db/src/vtable_stream.rs:174-180,331-360` + `fsw/mekf/src/main.rs:16-56`: sequential `sub.next()` drains TCP `SO_RCVBUF` FIFO after a stall and restamps `Timestamp::now()`, masking up to `501.3 ms` of real sensor age from `fsw/lqr`.
4. `fsw/tegrastats-bridge/src/main.rs:15-102`: polls at 1 Hz without Orin EMC memory-clock telemetry.

See [docs/UPSTREAM_ALEPH_TIMING_RFC.md](docs/UPSTREAM_ALEPH_TIMING_RFC.md) for the exact source citations, minimal diff proposal (`drain_to_latest` skipping `377` stale frames with `0` stale frames processed post-wake), and [scripts/hitl_smoke_test.sh](scripts/hitl_smoke_test.sh) for physical Aleph board bring-up.

---

## Quickstart & Reproduction

### 1. Run the Full Verification Gate & Signed Manifest

```bash
./scripts/reproduce_all.sh
```

This runs Rust unit + `proptest` suites, Clippy (`-D warnings`), Cortex-M7 bare-metal ELF footprint & zero-panic verification, `wasm32` build + Node.js cross-silicon hash verification, `bbl-to-elodin verify --cases-dir cases`, `aleph-margin-guard --self-test`, `scripts/deslop_lint.py --strict-solo`, and writes SHA-256 digests into `evidence/RELEASE_MANIFEST.json`.

### 2. Inspect in the Live 3D Red-Team Sandbox & WebAssembly Auditor (`web/`)

```bash
python3 -m http.server 8430 --directory web
# Open http://127.0.0.1:8430/
```

- **Tab 1 (`1 Live 3D Red-Team`):** Interactive 100 Hz closed-loop quadrotor corridor physics running the exact compiled `#![no_std]` `margin-core` + Foundry `Budget-CBLF` inside WebAssembly (`web/margin_wasm.wasm`), with a Ghost Latest-Pending twin, live 50-slot companion queue buffer, keyboard fault desk (`S`/`G`/`M`/`Q`/`B`/`R`/`E`), 3 structured Flight-Test Drills (`0/3 -> 3/3`), and one-click Capture-to-CI `cases/*.json` export.
- **Tab 2 (`2 Betaflight SITL & DB`):** All 17 real Betaflight `2026.6.1` lockstep flights and live `elodin-db v0.22.0` TCP-FIFO audits.
- **Tab 3 (`3 Real Blackbox & WASM`):** Drop any real Betaflight `.bbl`/`.bfl` file to run compiled Rust `margin-core` + `blackbox-log 0.4.3` directly in your browser with live ARL `b` and channel-ablation controls.
- **Tab 4 (`4 Silicon & Foundry`):** Cortex-M7 ELF disassembly, 100k fuzz proof, ARM64 UMA WCET, native Rust Impeller2 `elodin-db` round-trip, and the 4-turn Elodin Foundry campaign receipts.

### 3. CLI Blackbox Audit, Live Impeller2 Daemon, & Frozen Regression Checks

```bash
cargo run --release -p bbl-to-elodin -- audit blackbox_corpus/issue14590_f405_sd.bbl
cargo run --release -p bbl-to-elodin -- verify --cases-dir cases
python3 scripts/verify_rust_impeller_live.py
python3 scripts/verify_formal_safety.py
```

### 4. Re-Run Real Betaflight 2026.6.1 8 kHz Lockstep SITL & Live `elodin-db` Audit

```bash
python3 sitl/run_campaigns.py
python3 scripts/elodin_db_tcp_audit.py
```

Saved native Elodin Editor replay databases live under `sitl/saved_dbs/` (`hero_nominal`, `hero_fifo_500ms`, `hero_rescued_500ms`, `hero_motor_fault`, `real_bbl_f405_sd`).

### 5. Deploy to an Aleph Board (NixOS Flake)

This repository is a root-level Aleph Template extending `github:elodin-sys/elodin/main?dir=aleph`:

```bash
# Check cross-compilation to Aleph aarch64-linux locally:
cargo check -p aleph-margin-guard --target aarch64-unknown-linux-gnu --release

# Deploy to physical Aleph hardware (see scripts/hitl_smoke_test.sh):
nix run github:elodin-sys/elodin/main?dir=aleph#deploy -- .#aleph-margin root@aleph.local
```

---

## Provenance Legend

Every JSON evidence artifact under `evidence/` carries an explicit provenance field so simulated, static-binary, host-measured, and real-flight numbers are never conflated:

- `sitl_lockstep_measured`: Real compiled Betaflight `2026.6.1` (`6dbc4218fd6b`) in 8 kHz lockstep with Elodin `v0.22.0` (`evidence/sitl_campaigns.json`).
- `elodin_db_replay_measured`: Unmodified `elodin-db v0.22.0` live 770 Hz TCP stream audit (`evidence/elodin_db_tcp_audit.json`) plus native Rust Impeller2 round-trip verification (`evidence/rust_impeller_live_audit.json`).
- `real_blackbox_measured`: 13 SHA-256-pinned real physical quadcopter `.bbl`/`.bfl` logs with `0` synthetic logs (`evidence/blackbox_pareto.json`, `blackbox_corpus/MANIFEST.json`).
- `cortex_m7_static_verified`: Linked `--gc-sections` `thumbv7em-none-eabihf` STM32H747 Cortex-M7 ELF disassembly & symbol audit (`evidence/cortex_m7_footprint.json`).
- `host_formal_verified`: Static `#![no_std]` / `#![deny(clippy::unwrap_used, expect_used, panic)]` audit (`0` unsafe blocks across all 6 signal modules), `CountingAlloc == 0` over 100k ticks, and `100,000`-case adversarial `proptest` fuzzing (`evidence/formal_safety_proof.json`).
- `host_arm64_uma_measured`: 50,000-iteration ARM64 idle vs `4x64 MiB` UMA memory-contention benchmark (`evidence/wcet_uma_bench.json`).
- `elodin_foundry_verified`: 4-turn Elodin Foundry MCP campaign with Auto-Ontology `strict_estimate_only=true` and SHA-256 `verify_contract` receipts (`evidence/foundry_ablation_synthesis.json`).
- `aleph_aarch64_target_ready`: Cross-compiled `aarch64-unknown-linux-gnu` NixOS service (`flake.nix`, `modules/margin-guard.nix`, `scripts/hitl_smoke_test.sh`); physical board HITL awaits board access.

See [docs/LIMITATIONS.md](docs/LIMITATIONS.md) for explicit failure boundaries and hardware assumptions.

---

## References & arXiv Attribution

Literature discovery used the arXiv API (`https://info.arxiv.org/help/api/index.html`) in accordance with the arXiv API Terms of Use; thank you to arXiv for use of its open access interoperability.

- Willsey, M. S., et al. (2025). *High-performance brain-to-quadcopter control via directional SNR and closed-loop latency sensitivity*. Nature Medicine.
- Ramdas, A. (Aug 2026). *Universality of e-detectors for ARL control*. https://arxiv.org/abs/2608.12660
- Saha, A., & Ramdas, A. (Jul 2026). *Non-partitioned e-detectors for nonparametric sequential change detection*. https://arxiv.org/abs/2607.28322
- Shin, J., Ramdas, A., & Rinaldo, A. *E-detectors: a nonparametric framework for sequential change detection*. https://arxiv.org/abs/2203.03532
- Casini, D., et al. (Jan 2026). *A Survey of Real-Time Support, Analysis, and Advancements in ROS 2 (Cause-Effect Chains, Data Age & Reaction Time)*. https://arxiv.org/abs/2601.10722
- Teper, H., Lin, S., Li, H., Lee, E. A., & Chen, J.-J. (Jun 2026). *Deterministic Execution of ROS 2 Applications via Lingua Franca*. https://arxiv.org/abs/2606.09203
- Kang, S. (Jun 2026). *Edge-Inference Governors Need Memory-Clock State*. https://arxiv.org/abs/2606.16106
- Zhang, Z., & Ma, X. (Oct 2026). *Ripple: Deadline-Aware CPU-GPU Sharing for Embodied Inference*. https://arxiv.org/abs/2611.01067
- Huang, Y., et al. (Nov 2026). *Do Inference Optimisations Survive the Closed Loop? A Cross-Layer Time-Budget Analysis of SmolVLA with Jetson Orin Nano Inference*. https://arxiv.org/abs/2611.36267
- Mikolajczyk, K., et al. (Nov 2026). *Where Delay Compensation Belongs in a Decentralized Mean-Field-Game Swarm with a Control-Barrier Safety Filter*. https://arxiv.org/abs/2611.27540
- Liu, Y., & Wang, Z. (Dec 2026). *Recovery-Aware Energy-Limiting Control Barrier Functions for Input-Constrained Quadrotors (Budget-CBLF)*. https://arxiv.org/abs/2612.00945
- Lei, J., et al. (Dec 2026). *Quadrotor External-Wrench Estimation via Physically Structured Residual Learning (WARP)*. https://arxiv.org/abs/2612.03394
- AutoOntologyBench (Nov 2026). *Automated Grounded Ontology Verification Patterns*. https://arxiv.org/abs/2611.27734
- Kurni, M., & Krishnamaneni, V. (Dec 2026). *HARNESS-SHIFT: Evidence-Guided Self-Modification of Agent Harnesses Under Workflow Shift*. https://arxiv.org/abs/2612.06385
