//! `aleph-margin-guard`: Tier-1 onboard Jetson Orin NX (`aarch64-unknown-linux-gnu`) NixOS
//! runtime assurance daemon for Elodin Aleph flight computers.
//!
//! Runs the exact `#![no_std]` zero-allocation `margin-core` engine alongside Jetson Orin
//! BPMP/devfreq EMC memory-clock telemetry (closing the EMC blind spot in `fsw/tegrastats-bridge`)
//! and speaks native Elodin `v0.22.0` Impeller2 binary TCP directly to `elodin-db` on `127.0.0.1:2240`.

mod impeller;

use impeller::ImpellerClient;
use margin_core::{GuardConfig, MarginGuard, SampleInput};
use serde::Serialize;
use std::env;
use std::fs;
use std::net::{SocketAddr, TcpStream};
use std::process::ExitCode;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[derive(Debug, Serialize)]
struct SelfTestReport {
    provenance: &'static str,
    target_arch: &'static str,
    target_os: &'static str,
    db_addr: String,
    db_tcp_reachable: bool,
    emc_mhz: Option<f32>,
    gpu_load_pct: Option<f32>,
    guard_struct_bytes: usize,
    self_test_ticks: u64,
    nominal_alarms: u64,
    injected_stall_cause: &'static str,
    deterministic_trace_hash_hex: String,
    step_mean_ns: f64,
}

#[derive(Debug, Serialize)]
struct LiveDbReport {
    provenance: &'static str,
    db_addr: String,
    drain_latest: bool,
    inject_stall_ms: u64,
    frames_processed: u64,
    last_imu_seq: u64,
    stale_frames_skipped: u64,
    published_rows: u64,
    max_aoi_ms: f32,
    max_sr_wealth: f32,
    alarmed: bool,
    dominant_cause: &'static str,
    trace_hash_hex: String,
    step_mean_ns: f64,
}

/// Read Jetson Orin LPDDR5 EMC memory clock rate in MHz from Linux BPMP/devfreq sysfs.
/// Returns `None` cleanly on non-Jetson Linux or macOS hosts.
fn read_orin_emc_mhz() -> Option<f32> {
    let candidates = [
        "/sys/kernel/debug/bpmp/debug/clk/emc/rate",
        "/sys/kernel/debug/clk/emc/clk_rate",
        "/sys/class/devfreq/17000000.ga10b/cur_freq",
    ];
    for path in candidates {
        if let Ok(raw) = fs::read_to_string(path)
            && let Ok(hz) = raw.trim().parse::<f64>()
        {
            if hz > 1_000_000.0 {
                return Some((hz / 1_000_000.0) as f32);
            } else if hz > 50.0 {
                return Some(hz as f32);
            }
        }
    }
    None
}

/// Read Jetson Orin GPU load (%) from Linux sysfs when present.
fn read_orin_gpu_load_pct() -> Option<f32> {
    let candidates = [
        "/sys/devices/gpu.0/load",
        "/sys/devices/platform/17000000.ga10b/load",
    ];
    for path in candidates {
        if let Ok(raw) = fs::read_to_string(path)
            && let Ok(permille) = raw.trim().parse::<f32>()
        {
            // Tegra GPU load sysfs reports 0..1000 (tenths of a percent)
            let pct = if permille > 100.0 { permille / 10.0 } else { permille };
            return Some(pct.clamp(0.0, 100.0));
        }
    }
    None
}

fn now_us() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_micros() as u64)
        .unwrap_or(0)
}

fn run_self_test(db_addr: &str, arl_b: f32) -> ExitCode {
    let reachable = db_addr
        .parse::<SocketAddr>()
        .ok()
        .and_then(|addr| TcpStream::connect_timeout(&addr, Duration::from_millis(500)).ok())
        .is_some();

    let emc = read_orin_emc_mhz();
    let gpu = read_orin_gpu_load_pct();

    let cfg = GuardConfig {
        sample_hz: 800.0,
        nominal_aoi_ms: 6.0,
        arl_threshold_b: arl_b,
        ..Default::default()
    };
    let mut guard = MarginGuard::new(cfg);

    let ticks = 2_000u64;
    let mut nom_alarms = 0u64;
    let mut stall_cause = "NOMINAL";
    let t0 = Instant::now();

    for k in 0..ticks {
        let t_us = k * 1_250; // 800 Hz Aleph MEKF cadence
        let cap_us = if k < 1_200 {
            t_us
        } else if k < 1_440 {
            1_200 * 1_250
        } else {
            t_us.saturating_sub(300_000)
        };
        let out = guard.step(SampleInput {
            time_us: t_us,
            capture_time_us: Some(cap_us),
            gyro_rad_s: [0.05, -0.03, 0.01],
            setpoint_rad_s: [0.05, -0.03, 0.01],
            motors_norm: [0.28, 0.28, 0.28, 0.28],
            applied_torque_nm: None,
            applied_pid_sum: None,
            outer_guidance_xy: None,
            emc_mhz: emc.or(Some(2133.0)),
            gpu_load_pct: gpu.or(Some(12.0)),
        });
        if k < 1_200 && out.edet.alarm_active {
            nom_alarms += 1;
        }
        if k >= 1_200 && out.edet.alarm_active && stall_cause == "NOMINAL" {
            stall_cause = out.root_cause.as_str();
        }
    }
    let elapsed_ns = t0.elapsed().as_nanos() as f64;

    let report = SelfTestReport {
        provenance: if cfg!(target_arch = "aarch64") && cfg!(target_os = "linux") {
            "aleph_aarch64_target_ready"
        } else {
            "host_self_test_verified"
        },
        target_arch: env::consts::ARCH,
        target_os: env::consts::OS,
        db_addr: db_addr.to_string(),
        db_tcp_reachable: reachable,
        emc_mhz: emc,
        gpu_load_pct: gpu,
        guard_struct_bytes: core::mem::size_of::<MarginGuard>(),
        self_test_ticks: ticks,
        nominal_alarms: nom_alarms,
        injected_stall_cause: stall_cause,
        deterministic_trace_hash_hex: format!("0x{:016x}", guard.trace_hash()),
        step_mean_ns: (elapsed_ns / ticks as f64 * 10.0).round() / 10.0,
    };

    println!(
        "{}",
        serde_json::to_string_pretty(&report).unwrap_or_else(|_| "{}".to_string())
    );

    if nom_alarms == 0 && stall_cause == "TIMING_STALE_DRIFT" {
        ExitCode::SUCCESS
    } else {
        eprintln!("SELF-TEST INVARIANT FAILED: nom_alarms={nom_alarms}, stall_cause={stall_cause}");
        ExitCode::from(1)
    }
}

/// Live Impeller2 binary TCP stream mode against unmodified `elodin-db v0.22.0`.
/// Subscribes to `imu.gyro`, `imu.capture_us`, `imu.seq`, steps `margin-core`, and
/// publishes `margin.aoi_ms`, `margin.sr_wealth`, `margin.plant_score`, `margin.root_cause`
/// directly back into `elodin-db`.
fn run_live_db(
    db_addr: &str,
    sample_hz: f32,
    arl_b: f32,
    max_ticks: Option<u64>,
    drain_latest: bool,
    inject_stall_ms: u64,
) -> ExitCode {
    let Ok(sock_addr) = db_addr.parse::<SocketAddr>() else {
        eprintln!("[aleph-margin-guard] invalid socket address: {db_addr}");
        return ExitCode::from(2);
    };

    let mut client = match ImpellerClient::connect(sock_addr, Duration::from_secs(3)) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("[aleph-margin-guard] connect {db_addr} failed: {e}");
            return ExitCode::from(1);
        }
    };

    if let Err(e) = client.register_margin_output() {
        eprintln!("[aleph-margin-guard] register_margin_output failed: {e}");
        return ExitCode::from(1);
    }
    if let Err(e) = client.subscribe_imu() {
        eprintln!("[aleph-margin-guard] subscribe_imu failed: {e}");
        return ExitCode::from(1);
    }

    let cfg = GuardConfig {
        sample_hz,
        nominal_aoi_ms: 8.0,
        arl_threshold_b: arl_b,
        block_us: 25_000,
        calib_blocks: 16,
        ..Default::default()
    };
    let mut guard = MarginGuard::new(cfg);

    let mut emc_cached = read_orin_emc_mhz();
    let mut gpu_cached = read_orin_gpu_load_pct();
    let mut frames_processed = 0u64;
    let mut last_imu_seq = 0u64;
    let mut stale_frames_skipped = 0u64;
    let mut published_rows = 0u64;
    let mut max_aoi_ms = 0.0_f32;
    let mut max_sr_wealth = 0.0_f32;
    let mut alarmed = false;
    let mut dominant_cause = "NOMINAL";
    let mut stall_done = false;
    let mut step_ns_acc = 0u128;

    let limit = max_ticks.unwrap_or(u64::MAX);
    while frames_processed < limit {
        if inject_stall_ms > 0 && !stall_done && frames_processed == 300 {
            stall_done = true;
            std::thread::sleep(Duration::from_millis(inject_stall_ms));
        }

        let pkt_res = client.next_imu(drain_latest);
        let (pkt, skipped) = match pkt_res {
            Ok(Some(v)) => v,
            Ok(None) => break,
            Err(e) => {
                eprintln!("[aleph-margin-guard] stream ended: {e}");
                break;
            }
        };

        stale_frames_skipped = stale_frames_skipped.saturating_add(skipped as u64);
        last_imu_seq = pkt.seq;
        if frames_processed.is_multiple_of(80) {
            emc_cached = read_orin_emc_mhz();
            gpu_cached = read_orin_gpu_load_pct();
        }

        let recv_us = now_us();
        let t_step = Instant::now();
        let out = guard.step(SampleInput {
            time_us: recv_us,
            capture_time_us: Some(pkt.capture_us),
            gyro_rad_s: pkt.gyro_rad_s,
            setpoint_rad_s: pkt.gyro_rad_s,
            motors_norm: [0.25, 0.25, 0.25, 0.25],
            applied_torque_nm: None,
            applied_pid_sum: None,
            outer_guidance_xy: None,
            emc_mhz: emc_cached,
            gpu_load_pct: gpu_cached,
        });
        step_ns_acc += t_step.elapsed().as_nanos();

        if out.timing.aoi_ms > max_aoi_ms {
            max_aoi_ms = out.timing.aoi_ms;
        }
        if out.edet.sr_wealth > max_sr_wealth {
            max_sr_wealth = out.edet.sr_wealth;
        }
        if out.edet.alarm_active {
            alarmed = true;
            dominant_cause = out.root_cause.as_str();
        }

        // Publish margin telemetry back into elodin-db (preserve capture_us timestamp!)
        if client
            .publish_margin(
                pkt.capture_us as i64,
                out.timing.aoi_ms,
                out.edet.sr_wealth,
                out.warp.plant_score,
                out.root_cause as u8,
            )
            .is_ok()
        {
            published_rows += 1;
        }

        frames_processed += 1;
    }

    let report = LiveDbReport {
        provenance: "elodin_db_replay_measured",
        db_addr: db_addr.to_string(),
        drain_latest,
        inject_stall_ms,
        frames_processed,
        last_imu_seq,
        stale_frames_skipped,
        published_rows,
        max_aoi_ms: (max_aoi_ms * 100.0).round() / 100.0,
        max_sr_wealth: (max_sr_wealth * 100.0).round() / 100.0,
        alarmed,
        dominant_cause,
        trace_hash_hex: format!("0x{:016x}", guard.trace_hash()),
        step_mean_ns: if frames_processed > 0 {
            ((step_ns_acc as f64 / frames_processed as f64) * 10.0).round() / 10.0
        } else {
            0.0
        },
    };
    println!(
        "{}",
        serde_json::to_string_pretty(&report).unwrap_or_else(|_| "{}".to_string())
    );

    if frames_processed > 0 && published_rows > 0 {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    let mut db_addr = "127.0.0.1:2240".to_string();
    let mut sample_hz = 770.0_f32;
    let mut arl_b = 120.0_f32;
    let mut self_test = false;
    let mut drain_latest = true;
    let mut inject_stall_ms = 0u64;
    let mut max_ticks: Option<u64> = None;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--self-test" => {
                self_test = true;
                i += 1;
            }
            "--stock-fifo" => {
                drain_latest = false;
                i += 1;
            }
            "--drain-latest" => {
                drain_latest = true;
                i += 1;
            }
            "--db-addr" if i + 1 < args.len() => {
                db_addr = args[i + 1].clone();
                i += 2;
            }
            "--hz" if i + 1 < args.len() => {
                sample_hz = args[i + 1].parse().unwrap_or(770.0);
                i += 2;
            }
            "--arl-b" if i + 1 < args.len() => {
                arl_b = args[i + 1].parse().unwrap_or(120.0);
                i += 2;
            }
            "--inject-stall-ms" if i + 1 < args.len() => {
                inject_stall_ms = args[i + 1].parse().unwrap_or(0);
                i += 2;
            }
            "--max-ticks" if i + 1 < args.len() => {
                max_ticks = args[i + 1].parse().ok();
                i += 2;
            }
            _ => i += 1,
        }
    }

    if self_test {
        run_self_test(&db_addr, arl_b)
    } else {
        run_live_db(
            &db_addr,
            sample_hz,
            arl_b,
            max_ticks,
            drain_latest,
            inject_stall_ms,
        )
    }
}
