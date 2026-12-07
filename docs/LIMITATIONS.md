# Known Limitations & Honest Failure Boundaries

Every safety detector and control filter has real physical and architectural boundaries. I document every boundary observed during verification rather than hiding edge cases.

## 1. Companion Stall Physical Stability Boundary (`650 ms`)

- In real Betaflight `2026.6.1` 8 kHz lockstep SITL (`evidence/sitl_campaigns.json`), at a `500 ms` companion stall under crosswind gust, **latest-pending clears (`1.075 m < 1.25 m`)** while **FIFO breaches (`1.392 m`)**, and the Foundry-synthesized `Budget-CBLF` filter rescues FIFO to **`1.072 m`**.
- At a **`650 ms` stall**, open-loop crosswind drift during the dead window itself carries even latest-pending past the corridor wall (`1.338 m >= 1.25 m`, FIFO `1.738 m`). No post-wake queue policy or companion filter can undo physical momentum already accumulated during a 650 ms blind window without lowering cruise speed or raising tilt authority.

## 2. Real Physical Blackbox Hard-Lockup & Takeoff-Crash Boundaries (`4/6` Detected)

Across the 6 real physical fault logs in `blackbox_corpus/` (`evidence/blackbox_pareto.json`), `margin-core` detects `4/6` with accurate root-cause separation (`#14590` and `nicks_martian2` as `TIMING_STALE_DRIFT`; `#15816_02` and `#10792` as `ACTUATOR_PLANT_FAULT`). Two logs remain undetected by pure post-hoc single-file telemetry analysis for concrete physical reasons:

1. **`bf_issue15816_fc_freeze_01` (Betaflight `2026.6.2` STM32F722 hard MCU lockup):** The flight controller froze abruptly at `t = 80.7 s`, truncating the blackbox SD file at EOF with zero post-freeze or degraded frames written (`0` frame gaps prior to lockup). A purely in-stream frame detector cannot trigger after the stream stops writing; catching hard MCU lockup live on Aleph requires an independent external heartbeat watchdog (which `aleph-margin-guard` runs across the `elodin-db` stream on Orin).
2. **`bf_issue13819_f745_8k_overload` (`5.0 s` immediate takeoff crash):** The quad crashed within 5 seconds of arming before completing a clean airborne calibration baseline, so the WARP residual floor stays uncalibrated to avoid false alarms during spool-up.

## 3. Physical Aleph Hardware HITL Status (`aleph_aarch64_target_ready`)

- I do not currently have a physical Elodin Aleph board on my desk.
- What **is** verified directly: bare-metal `thumbv7em-none-eabihf` STM32H747 Cortex-M7 ELF footprint & zero-panic proof (`evidence/cortex_m7_footprint.json`), live 770 Hz TCP-FIFO measurements against unmodified `elodin-db v0.22.0` (`evidence/elodin_db_tcp_audit.json`), ARM64 `4x64 MiB` UMA memory-contention WCET (`evidence/wcet_uma_bench.json`), cross-compilation of `aleph-margin-guard` to `aarch64-unknown-linux-gnu --release`, and the root Aleph Template `flake.nix` + `modules/margin-guard.nix` (`SCHED_FIFO` priority 80).
- What requires a physical board: measuring real STM32H747 DWT cycle counts over SPI IMU + FatFS SD flush contention and real Orin NX `bpmp/emc` frequency transitions during concurrent TensorRT inference. [scripts/hitl_smoke_test.sh](../scripts/hitl_smoke_test.sh) automates that exact on-board validation sequence.

## 4. Scalar INT8 vs FP32 Small-Kernel Crossover

- The quantized `400`-parameter residual head (`margin-core/src/quant.rs`) compresses weights by `2.96x` (`1,600 B -> 540 B` struct) while matching FP32 to **`49.36 dB` SQNR** (`evidence/wcet_uma_bench.json`).
- On portable scalar Rust without target-specific SIMD (`SDOT` on Orin A78AE or `SMLAD` on Cortex-M7), dynamic per-call input quantization adds overhead (`54.1 ns` INT8 vs `39.9 ns` FP32). I keep FP32 as the default hot-loop execution path for this tiny 400-parameter head and expose INT8 where DTCM/L1d SRAM footprint dominates or when scaled up with hardware dot-product intrinsics.

## 5. Betaflight `blackbox-log` Header Compatibility Shim

- `blackbox-log 0.4.3` strictly validates Betaflight `4.2..=4.5` version headers and `debug_mode <= 65`.
- To parse genuine Betaflight `3.2`, `4.6`, and `2026.x` real-world logs without dropping frames, `crates/bbl-to-elodin/src/lib.rs` applies a lossless in-memory header compatibility normalization while computing SHA-256 over the original unmodified bytes and preserving verbatim firmware/board/debug strings in the output report.
