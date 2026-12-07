# Upstream Aleph Timing & Telemetry Integrity RFC

Author: Raaif Bokhari
Target repository: `elodin-sys/elodin` (audited at commit `43d870e`, `elodin-db` `v0.22.0`)
Provenance of measurements: live `elodin-db` `v0.22.0` TCP stream replay (`evidence/elodin_db_tcp_audit.json`, `elodin_db_replay_measured`), static source inspection of upstream Aleph flight software, and 8 kHz real Betaflight `2026.6.1` lockstep campaigns (`evidence/sitl_campaigns.json`, `sitl_lockstep_measured`). No physical Aleph carrier board was attached for this audit; every on-board hardware claim is explicitly deferred to `scripts/hitl_smoke_test.sh`.

## 1. Summary of Findings

While porting stale-data drift detection from synthetic simulation to real flight software (`examples/betaflight-sitl` and the Aleph `fsw/` stack), I traced how an IMU reading travels from the STM32H747 MCU through `serial-bridge`, `elodin-db`, `fsw/mekf`, and `fsw/lqr`. Four concrete timing boundaries in the current upstream codebase either introduce or mask post-recovery stale-data drift:

| # | Upstream Location | Mechanism | Observed / Audited Effect |
|---|---|---|---|
| 1 | `fsw/sensor-fw/src/main.rs:484-840`, `fsw/sensor-fw/src/blackbox.rs:66-96` | Synchronous blocking FatFS SD `file.write()` + `flush()` runs in the same single-threaded STM32H747 superloop as 770 Hz dual-BMI270 coning/sculling and 8 kHz ELRS/DSHOT; `ImuRecord` over 1 Mbaud UART COBS carries no STM32 hardware capture timestamp. | Existing warning threshold in `blackbox.rs` triggers on `> 5 ms` SD flushes; downstream Orin processes cannot distinguish MCU/UART jitter from Orin scheduling delay. |
| 2 | `fsw/serial-bridge/src/main.rs:155-158` | Incoming UART frames are stamped with Orin Linux wall time (`Timestamp::now()`) on receipt. | MCU superloop stalls and UART framing delays are absorbed into the ingest timestamp before entering `elodin-db`. |
| 3 | `libs/db/src/vtable_stream.rs:174-180,331-360` + `fsw/mekf/src/main.rs:16-56` + `fsw/lqr/src/main.rs:35-45` | `elodin-db` pushes table rows over TCP. When `fsw/mekf` stalls (GPU/UMA contention or preemption), TCP `SO_RCVBUF` queues incoming IMU frames in FIFO order. On wake, `mekf` drains via sequential `sub.next().await`, integrates with hardcoded `config.mekf.dt`, ignores source timestamps, and restamps `aleph.q_hat` with fresh `Timestamp::now().0`. | Reproduced live against unmodified `elodin-db` `v0.22.0` at 770 Hz: a `500 ms` consumer stall queued `377` frames during the stall and caused `1,351` consecutive stale IMU frames to drain over `1,297.0 ms` post-wake, while `Timestamp::now()` masked `501.3 ms` of real sensor age from `fsw/lqr`. |
| 4 | `fsw/tegrastats-bridge/src/main.rs:15-102` | Polls Jetson Orin CPU/GPU/thermal metrics at 1 Hz without reading Orin LPDDR5 EMC memory-clock frequency. | Memory-bandwidth throttling under GPU+DMA UMA load (the primary deadline-miss regime on Jetson Orin) is invisible to runtime health monitors. |

## 2. Live Reproduction on Unmodified `elodin-db` `v0.22.0`

Running `scripts/elodin_db_tcp_audit.py` spawns an unmodified `elodin-db` `v0.22.0` server, streams 770 Hz IMU samples (`imu.gyro`, `imu.capture_us`, `imu.seq`), and compares the upstream `fsw/mekf` sequential FIFO consumer against a drain-to-latest + dual-clock consumer:

| Trial | Consumer Policy | Stall (ms) | Clock Skew | Stale Frames Processed Post-Wake | Stale Frames Skipped by Fix | Post-Wake Drain (ms) | Peak True AoI (ms) | `Timestamp::now()` Masked Age (ms) | `margin-core` Verdict |
|---|---|---:|---:|---:|---:|---:|---:|---:|---|
| 1 | Stock `mekf` FIFO | 0 | 0 ppm | 0 | 0 | 0.0 | 0.8 | 0.0 | `NOMINAL` |
| 2 | Stock `mekf` FIFO | 0 | +50 ppm | 0 | 0 | 0.0 | 0.6 | 0.0 | `NOMINAL` |
| 3 | Stock `mekf` FIFO | 100 | 0 ppm | 262 | 0 | 249.9 | 108.9 | 108.7 | `TIMING_STALE_DRIFT` |
| 4 | Stock `mekf` FIFO | 250 | 0 ppm | 711 | 0 | 683.4 | 258.9 | 258.7 | `TIMING_STALE_DRIFT` |
| 5 | Stock `mekf` FIFO | 500 | 0 ppm | 1,351 | 0 | 1,297.0 | 501.4 | 501.3 | `TIMING_STALE_DRIFT` |
| 6 | Fixed drain-to-latest | 500 | 0 ppm | 0 | 377 | 0.0 | 13.8 | 0.0 | `TIMING_STALE_DRIFT` (during stall only) |

## 3. Proposed Minimal Upstream Changes

All four changes preserve existing `elodin-db` wire compatibility and require no schema breaking changes for existing subscribers.

### 3.1 Carry STM32 DWT Capture Timestamp Over UART COBS (`fsw/sensor-fw` & `fsw/serial-bridge`)

Add a 32-bit hardware `DWT->CYCCNT` (or unwrapped `u64` microsecond) `capture_us` field to the `sensor-fw` telemetry packet before COBS framing. In `fsw/serial-bridge/src/main.rs`, publish both `imu.capture_us` (source MCU clock) and the database ingest timestamp (`Timestamp::now()`). A consumer that compares the two through a minimum-envelope skew filter (as in `margin-core::clock::ClockSkewFilter`) separates real queuing delay from `±50 ppm` STM32-vs-Orin crystal drift without requiring PTP/NTP lock.

### 3.2 Drain-to-Latest + True `dt` + Source Timestamp Propagation in `fsw/mekf/src/main.rs`

In `fsw/mekf/src/main.rs:48-56`:
1. Add `capture_us: u64` (or read table timestamp) into `Input`.
2. After `sub.next().await`, non-blockingly drain any additional frames already sitting in the TCP socket buffer (`try_next()`), integrating gyro increments across skipped samples (or jumping cleanly if age exceeds a safety threshold) so `aleph.q_hat` never lags by a multi-second FIFO tail.
3. Propagate source `capture_us` alongside `Timestamp::now().0` in `Output` so `fsw/lqr` and `aleph-margin-guard` can measure true end-to-end age-of-information.

```rust
// Sketch for fsw/mekf/src/main.rs (illustrative diff)
let mut latest = sub.next().await?;
let mut skipped = 0u32;
while let Some(newer) = sub.try_next_buffered()? {
    latest = newer;
    skipped += 1;
}
let (next, output) = step(mekf, latest, config, latest.capture_us, Timestamp::now().0, skipped);
```

### 3.3 Decouple FatFS SD Writes From the 770 Hz IMU Superloop (`fsw/sensor-fw`)

Move FatFS SD card flush calls (`fsw/sensor-fw/src/blackbox.rs`) off the primary IMU/coning-sculling loop (for example, to the STM32H747's second Cortex-M4 core over shared SRAM ring buffer, or to a DMA-backed lower-priority RTIC task) so a 5-20 ms SD card wear-leveling pause cannot stall BMI270 sampling or ELRS/DSHOT output.

### 3.4 Expose Jetson Orin EMC Clock Rate (`fsw/tegrastats-bridge/src/main.rs`)

Read `/sys/kernel/debug/bpmp/debug/clk/emc/rate` (with fallback to `/sys/kernel/debug/clk/emc/clk_rate` or devfreq `cur_freq`) inside `tegrastats-bridge` and publish `tegrastats.emc_mhz` alongside CPU/GPU load. Our standalone `aleph-margin-guard` daemon (`crates/aleph-margin-guard`) implements this reader directly and degrades cleanly to `None` on non-Jetson Linux/macOS hosts.

## 4. Hardware-in-the-Loop Validation Path

Once merged or deployed via this repository's Aleph Template (`flake.nix` + `modules/margin-guard.nix`), run `scripts/hitl_smoke_test.sh` on the target Jetson Orin NX board to verify systemd scheduling (`SCHED_FIFO`), live `elodin-db` TCP telemetry, and Orin BPMP EMC sysfs telemetry.
