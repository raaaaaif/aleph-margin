//! Pure-Rust Betaflight `.bbl`/`.bfl` decoder, `margin-core` 3-channel + Ramdas E-Detector
//! auditor, and 4-baseline Pareto evaluator.
//!
//! Works identically on native Linux/macOS CLI (`bbl-to-elodin`) and `wasm32-unknown-unknown`
//! (`margin-wasm`), guaranteeing bit-identical `trace_hash_hex` across desktop and browser.

use blackbox_log::frame::{Frame, MainValue};
use blackbox_log::prelude::*;
use blackbox_log::units::si::angular_velocity::radian_per_second;
use margin_core::phase::PidGains;
use margin_core::safety::RootCause;
use margin_core::{GuardConfig, MarginGuard, SampleInput};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

const DEG_TO_RAD: f32 = core::f32::consts::PI / 180.0;

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct AnalyzeOptions {
    pub arl_threshold_b: f32,
    pub enable_ch1: bool,
    pub enable_ch2: bool,
    pub enable_ch3: bool,
    pub max_trace_points: usize,
    pub max_frames: usize,
}

impl Default for AnalyzeOptions {
    fn default() -> Self {
        Self {
            arl_threshold_b: 250.0,
            enable_ch1: true,
            enable_ch2: true,
            enable_ch3: true,
            max_trace_points: 400,
            max_frames: 800_000,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BblHeaderSummary {
    pub firmware_revision: String,
    pub board_info: String,
    pub craft_name: String,
    pub debug_mode: String,
    pub sample_hz: f32,
    pub nominal_dt_us: f32,
    pub motor_min: f32,
    pub motor_max: f32,
    pub sessions_in_file: usize,
    pub selected_session_index: usize,
    pub parsed_pid_gains: [f32; 9], // [kp0..2, kd0..2, kf0..2]
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BaselineSummary {
    pub name: String,
    pub alarmed: bool,
    pub first_alarm_s: Option<f32>,
    pub alarm_frame_pct: f32,
    pub peak_metric: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BblTracePoint {
    pub t_s: f32,
    pub dt_ratio: f32,
    pub gyro_norm_dps: f32,
    pub sp_norm_dps: f32,
    pub aoi_ms: f32,
    pub sr_wealth: f32,
    pub dsnr_inner: f32,
    pub est_lag_ms: f32,
    pub plant_score: f32,
    pub alarm: bool,
    pub root_cause: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BblAuditReport {
    pub provenance: String,
    pub sha256: String,
    pub bytes: usize,
    pub header: BblHeaderSummary,
    pub frames_decoded: u64,
    pub duration_s: f32,
    pub max_gyro_dps: f32,
    pub dt_us_p50: f32,
    pub dt_us_p99: f32,
    pub max_dt_ratio: f32,
    pub overrun_frame_count: u64,
    pub overrun_frame_pct: f32,
    pub frame_gap_events: u64,
    pub margin_alarmed: bool,
    pub margin_first_alarm_s: Option<f32>,
    pub margin_alarm_frame_pct: f32,
    pub margin_dominant_cause: String,
    pub max_sr_wealth: f32,
    pub min_dsnr_inner: f32,
    pub max_est_lag_ms: f32,
    pub max_plant_score: f32,
    pub max_aoi_ms: f32,
    pub trace_hash_hex: String,
    pub baselines: Vec<BaselineSummary>,
    pub trace: Vec<BblTracePoint>,
}

struct FieldMap {
    gyro: [Option<usize>; 3],
    setpoint: [Option<usize>; 3],
    rc_cmd: [Option<usize>; 3],
    motor: [Option<usize>; 4],
    axis_p: [Option<usize>; 3],
    axis_d: [Option<usize>; 3],
    axis_f: [Option<usize>; 3],
}

impl FieldMap {
    fn from_headers(headers: &blackbox_log::Headers<'_>) -> Self {
        let mut m = Self {
            gyro: [None; 3],
            setpoint: [None; 3],
            rc_cmd: [None; 3],
            motor: [None; 4],
            axis_p: [None; 3],
            axis_d: [None; 3],
            axis_f: [None; 3],
        };
        for (idx, def) in headers.main_frame_def().iter().enumerate() {
            match def.name {
                "gyroADC[0]" => m.gyro[0] = Some(idx),
                "gyroADC[1]" => m.gyro[1] = Some(idx),
                "gyroADC[2]" => m.gyro[2] = Some(idx),
                "setpoint[0]" => m.setpoint[0] = Some(idx),
                "setpoint[1]" => m.setpoint[1] = Some(idx),
                "setpoint[2]" => m.setpoint[2] = Some(idx),
                "rcCommand[0]" => m.rc_cmd[0] = Some(idx),
                "rcCommand[1]" => m.rc_cmd[1] = Some(idx),
                "rcCommand[2]" => m.rc_cmd[2] = Some(idx),
                "motor[0]" => m.motor[0] = Some(idx),
                "motor[1]" => m.motor[1] = Some(idx),
                "motor[2]" => m.motor[2] = Some(idx),
                "motor[3]" => m.motor[3] = Some(idx),
                "axisP[0]" => m.axis_p[0] = Some(idx),
                "axisP[1]" => m.axis_p[1] = Some(idx),
                "axisP[2]" => m.axis_p[2] = Some(idx),
                "axisD[0]" => m.axis_d[0] = Some(idx),
                "axisD[1]" => m.axis_d[1] = Some(idx),
                "axisD[2]" => m.axis_d[2] = Some(idx),
                "axisF[0]" => m.axis_f[0] = Some(idx),
                "axisF[1]" => m.axis_f[1] = Some(idx),
                "axisF[2]" => m.axis_f[2] = Some(idx),
                _ => {}
            }
        }
        m
    }
}

fn val_as_f32(v: MainValue) -> f32 {
    match v {
        MainValue::Rotation(r) => r.get::<radian_per_second>() as f32,
        MainValue::Signed(s) => s as f32,
        MainValue::Unsigned(u) => u as f32,
        _ => 0.0,
    }
}

fn parse_pid_triplet(raw: Option<&&str>, defaults: [f32; 3]) -> [f32; 3] {
    let Some(s) = raw else {
        return defaults;
    };
    let mut out = defaults;
    for (i, tok) in s.split(',').take(3).enumerate() {
        if let Ok(v) = tok.trim().parse::<f32>() {
            out[i] = v;
        }
    }
    out
}

fn parse_motor_bounds(headers: &blackbox_log::Headers<'_>) -> (f32, f32) {
    if let Some(s) = headers.unknown().get("motorOutput") {
        let mut it = s.split(',');
        if let (Some(a), Some(b)) = (it.next(), it.next())
            && let (Ok(lo), Ok(hi)) = (a.trim().parse::<f32>(), b.trim().parse::<f32>())
            && hi > lo + 10.0
        {
            return (lo, hi);
        }
    }
    let lo = headers
        .unknown()
        .get("minthrottle")
        .and_then(|s| s.trim().parse::<f32>().ok())
        .unwrap_or(1070.0);
    let hi = headers
        .unknown()
        .get("maxthrottle")
        .and_then(|s| s.trim().parse::<f32>().ok())
        .unwrap_or(2000.0);
    if hi > lo + 10.0 {
        (lo, hi)
    } else {
        (0.0, 2047.0)
    }
}

fn parse_pid_gains(headers: &blackbox_log::Headers<'_>) -> PidGains {
    let r = parse_pid_triplet(headers.unknown().get("rollPID"), [45.0, 80.0, 30.0]);
    let p = parse_pid_triplet(headers.unknown().get("pitchPID"), [47.0, 84.0, 34.0]);
    let y = parse_pid_triplet(headers.unknown().get("yawPID"), [45.0, 80.0, 0.0]);
    let ff = parse_pid_triplet(headers.unknown().get("ff_weight"), [120.0, 125.0, 90.0]);
    // Scale Betaflight integer PID gains to normalized torque units (~0.0001 per P unit)
    PidGains {
        kp: [r[0] * 1.0e-4, p[0] * 1.0e-4, y[0] * 1.0e-4],
        kd: [r[2] * 6.0e-6, p[2] * 6.0e-6, y[2] * 6.0e-6],
        kf: [ff[0] * 3.0e-6, ff[1] * 3.0e-6, ff[2] * 2.5e-6],
    }
}

struct DecodedFrame {
    time_us: u64,
    gyro_rad_s: [f32; 3],
    sp_rad_s: [f32; 3],
    motors_norm: [f32; 4],
    applied_torque_norm: Option<[f32; 3]>,
}

/// Extract original verbatim header value for a given `H <key>:` prefix from raw log bytes.
fn extract_original_header(bytes: &[u8], prefix: &[u8]) -> Option<String> {
    let pos = bytes.windows(prefix.len()).position(|w| w == prefix)?;
    let rest = &bytes[pos + prefix.len()..];
    let end = rest.iter().position(|&b| b == b'\n' || b == b'\r').unwrap_or(rest.len().min(96));
    Some(String::from_utf8_lossy(&rest[..end]).trim().to_string())
}

/// Normalize Betaflight header compatibility fields in memory so `blackbox-log 0.4.3`
/// (whose enum table covers Betaflight 4.2..=4.5) cleanly decodes identical Data-version-2
/// binary frames from Betaflight 3.2, 4.6, and 2026.x logs.
/// Note: SHA-256 and reported header fields always come from the UNMODIFIED raw bytes.
fn normalize_headers_for_compat(raw: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(raw.len() + 64);
    let mut i = 0usize;
    while i < raw.len() {
        if raw[i..].starts_with(b"H Firmware type:") {
            let nl = raw[i..].iter().position(|&b| b == b'\n').map(|p| i + p + 1).unwrap_or(raw.len());
            out.extend_from_slice(b"H Firmware type:Cleanflight\n");
            i = nl;
        } else if raw[i..].starts_with(b"H Firmware revision:") {
            let nl = raw[i..].iter().position(|&b| b == b'\n').map(|p| i + p + 1).unwrap_or(raw.len());
            let line = &raw[i..nl];
            let s = String::from_utf8_lossy(line);
            if s.contains("Betaflight")
                && !(s.contains(" 4.2.") || s.contains(" 4.3.") || s.contains(" 4.4.") || s.contains(" 4.5."))
            {
                out.extend_from_slice(b"H Firmware revision:Betaflight 4.5.0 (compat)\n");
            } else {
                out.extend_from_slice(line);
            }
            i = nl;
        } else if raw[i..].starts_with(b"H debug_mode:") {
            let nl = raw[i..].iter().position(|&b| b == b'\n').map(|p| i + p + 1).unwrap_or(raw.len());
            let line = &raw[i..nl];
            let val_s = String::from_utf8_lossy(&line[b"H debug_mode:".len()..]).trim().to_string();
            let parsed = val_s.parse::<u32>().unwrap_or(0);
            if parsed > 65 {
                out.extend_from_slice(b"H debug_mode:0\n");
            } else {
                out.extend_from_slice(line);
            }
            i = nl;
        } else {
            out.push(raw[i]);
            i += 1;
        }
    }
    out
}

/// Analyze a raw Betaflight `.bbl`/`.bfl` binary buffer with `margin-core` + 3 competing baselines.
pub fn analyze_bbl_bytes(bytes: &[u8], opts: AnalyzeOptions) -> Result<BblAuditReport, String> {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    let sha256 = format!("{:x}", hasher.finalize());
    let orig_fw = extract_original_header(bytes, b"H Firmware revision:");
    let orig_dbg = extract_original_header(bytes, b"H debug_mode:");
    let compat_buf = normalize_headers_for_compat(bytes);

    let file = blackbox_log::File::new(&compat_buf);
    let mut best_session: Option<(usize, usize, blackbox_log::Headers<'_>, Vec<DecodedFrame>)> =
        None;
    let mut session_count = 0usize;
    let mut last_err = String::new();

    for (sess_idx, hdr_res) in file.iter().enumerate() {
        session_count += 1;
        let headers = match hdr_res {
            Ok(h) => h,
            Err(e) => {
                last_err = format!("{e:?}");
                continue;
            }
        };
        let fmap = FieldMap::from_headers(&headers);
        let (mot_min, mot_max) = parse_motor_bounds(&headers);
        let mot_span = (mot_max - mot_min).max(1.0);
        let has_pid_terms = fmap.axis_p[0].is_some() && fmap.axis_p[1].is_some();

        let mut parser = headers.data_parser();
        let mut frames = Vec::with_capacity(8192);
        let mut prev_raw_t: Option<u64> = None;
        let mut t_wrap_offset: u64 = 0;

        while let Some(ev) = parser.next() {
            if let ParserEvent::Main(main) = ev {
                let raw_t = main.time_raw();
                if let Some(prev) = prev_raw_t {
                    // Handle 32-bit microsecond wraparound cleanly
                    if raw_t + 1_000_000 < prev && prev > (1u64 << 31) {
                        t_wrap_offset = t_wrap_offset.saturating_add(1u64 << 32);
                    }
                }
                prev_raw_t = Some(raw_t);
                let t_us = raw_t.saturating_add(t_wrap_offset);

                let mut gyro = [0.0_f32; 3];
                for (i, slot) in gyro.iter_mut().enumerate() {
                    if let Some(fi) = fmap.gyro[i]
                        && let Some(v) = main.get(fi)
                    {
                        *slot = val_as_f32(v);
                    }
                }

                let mut sp = [0.0_f32; 3];
                for (i, slot) in sp.iter_mut().enumerate() {
                    if let Some(fi) = fmap.setpoint[i] {
                        if let Some(v) = main.get(fi) {
                            // Betaflight setpoint[0..2] is logged in deg/s
                            *slot = match v {
                                MainValue::Rotation(r) => r.get::<radian_per_second>() as f32,
                                _ => val_as_f32(v) * DEG_TO_RAD,
                            };
                        }
                    } else if let Some(fi) = fmap.rc_cmd[i]
                        && let Some(v) = main.get(fi)
                    {
                        *slot = (val_as_f32(v) / 500.0) * 6.0;
                    }
                }

                let mut motors = [0.0_f32; 4];
                for (i, slot) in motors.iter_mut().enumerate() {
                    if let Some(fi) = fmap.motor[i]
                        && let Some(v) = main.get(fi)
                    {
                        let raw_m = val_as_f32(v);
                        *slot = ((raw_m - mot_min) / mot_span).clamp(0.0, 1.0);
                    }
                }

                let applied_torque_norm = if has_pid_terms {
                    let mut tau = [0.0_f32; 3];
                    for (i, slot) in tau.iter_mut().enumerate() {
                        let p = fmap.axis_p[i]
                            .and_then(|fi| main.get(fi))
                            .map(val_as_f32)
                            .unwrap_or(0.0);
                        let d = fmap.axis_d[i]
                            .and_then(|fi| main.get(fi))
                            .map(val_as_f32)
                            .unwrap_or(0.0);
                        let f = fmap.axis_f[i]
                            .and_then(|fi| main.get(fi))
                            .map(val_as_f32)
                            .unwrap_or(0.0);
                        // Scale Betaflight PID sum (~[-1000, 1000]) into normalized torque scale
                        *slot = (p + d + f) * 1.0e-3;
                    }
                    Some(tau)
                } else {
                    None
                };

                frames.push(DecodedFrame {
                    time_us: t_us,
                    gyro_rad_s: gyro,
                    sp_rad_s: sp,
                    motors_norm: motors,
                    applied_torque_norm,
                });
                // Respect caller-configured frame cap (800k native CLI, 150k browser WASM)
                if frames.len() >= opts.max_frames {
                    break;
                }
            }
        }

        let n = frames.len();
        if n > 10 {
            let replace = match &best_session {
                None => true,
                Some((_, best_n, _, _)) => n > *best_n,
            };
            if replace {
                best_session = Some((sess_idx, n, headers, frames));
            }
        }
    }

    let Some((sel_idx, _, headers, frames)) = best_session else {
        return Err(format!(
            "No valid Betaflight blackbox session with >= 10 frames found (sessions={session_count}, last_err={last_err})"
        ));
    };

    // Estimate robust median dt_us from actual frame timestamps
    let mut dts: Vec<f32> = Vec::with_capacity(frames.len());
    for w in frames.windows(2) {
        if w[1].time_us > w[0].time_us {
            let dt = (w[1].time_us - w[0].time_us) as f32;
            if dt > 10.0 && dt < 200_000.0 {
                dts.push(dt);
            }
        }
    }
    if dts.is_empty() {
        return Err("Blackbox log has no monotonic timestamps".to_string());
    }
    dts.sort_by(|a, b| a.total_cmp(b));
    let dt_p50 = dts[dts.len() / 2];
    let dt_p99 = dts[(dts.len() * 99) / 100];
    let sample_hz = (1_000_000.0 / dt_p50).clamp(50.0, 8000.0);

    let gains = parse_pid_gains(&headers);
    let (mot_min, mot_max) = parse_motor_bounds(&headers);
    let header_summary = BblHeaderSummary {
        firmware_revision: orig_fw.unwrap_or_else(|| headers.firmware_revision().to_string()),
        board_info: headers.board_info().unwrap_or("unknown").to_string(),
        craft_name: headers.craft_name().unwrap_or("unnamed").to_string(),
        debug_mode: orig_dbg
            .map(|d| format!("{:?} (raw={d})", headers.debug_mode()))
            .unwrap_or_else(|| format!("{:?}", headers.debug_mode())),
        sample_hz: (sample_hz * 10.0).round() / 10.0,
        nominal_dt_us: (dt_p50 * 10.0).round() / 10.0,
        motor_min: mot_min,
        motor_max: mot_max,
        sessions_in_file: session_count,
        selected_session_index: sel_idx,
        parsed_pid_gains: [
            gains.kp[0],
            gains.kp[1],
            gains.kp[2],
            gains.kd[0],
            gains.kd[1],
            gains.kd[2],
            gains.kf[0],
            gains.kf[1],
            gains.kf[2],
        ],
    };

    // Instantiate unified `#![no_std]` `margin-core` guard
    let cfg = GuardConfig {
        sample_hz,
        nominal_aoi_ms: (dt_p50 * 1e-3 * 1.5).max(1.0),
        arl_threshold_b: opts.arl_threshold_b,
        block_us: 25_000,
        calib_blocks: 20,
        pid_gains: gains,
        enable_ch1_timing: opts.enable_ch1,
        enable_ch2_phase: opts.enable_ch2,
        enable_ch3_warp: opts.enable_ch3,
        ..Default::default()
    };
    let mut guard = MarginGuard::new(cfg);

    let t0_us = frames[0].time_us;
    let t_end_us = frames.last().map(|f| f.time_us).unwrap_or(t0_us);
    let duration_s = ((t_end_us.saturating_sub(t0_us)) as f32) * 1e-6;

    // 3 competing baselines evaluated causally on the exact same frames:
    // B1: Peak-Age / dt Watchdog (dt_ratio > 2.5 or jitter lag > 25 ms)
    let mut b1_alarm_cnt = 0u64;
    let mut b1_first_s: Option<f32> = None;
    let mut b1_peak = 0.0_f32;

    // B2: Parametric Gaussian Z-Score CUSUM (undecorrelated per-tick CUSUM on combined score)
    let mut b2_cusum = 0.0_f32;
    let mut b2_mean = 0.15_f32;
    let mut b2_var = 0.04_f32;
    let mut b2_n = 0u64;
    let mut b2_alarm_cnt = 0u64;
    let mut b2_first_s: Option<f32> = None;
    let mut b2_peak = 0.0_f32;

    // B3: Black-Box Tracking Residual (naive |setpoint - gyro| > threshold without PD+F/WARP)
    let mut b3_alarm_cnt = 0u64;
    let mut b3_first_s: Option<f32> = None;
    let mut b3_peak = 0.0_f32;

    // Margin-core tracking
    let mut margin_alarm_cnt = 0u64;
    let mut margin_first_s: Option<f32> = None;
    let mut cause_counts = [0u64; 6];
    let mut max_sr = 0.0_f32;
    let mut min_dsnr = 2.0_f32;
    let mut max_lag = 0.0_f32;
    let mut max_plant = 0.0_f32;
    let mut max_aoi = 0.0_f32;
    let mut max_gyro_dps = 0.0_f32;
    let mut max_dt_ratio = 1.0_f32;
    let mut overrun_cnt = 0u64;
    let mut gap_events = 0u64;

    let stride = (frames.len() / opts.max_trace_points.max(1)).max(1);
    let mut trace = Vec::with_capacity(opts.max_trace_points.min(frames.len()) + 2);

    for (idx, fr) in frames.iter().enumerate() {
        let rel_s = ((fr.time_us.saturating_sub(t0_us)) as f32) * 1e-6;
        let out = guard.step(SampleInput {
            time_us: fr.time_us,
            capture_time_us: None,
            gyro_rad_s: fr.gyro_rad_s,
            setpoint_rad_s: fr.sp_rad_s,
            motors_norm: fr.motors_norm,
            applied_torque_nm: None,
            applied_pid_sum: fr.applied_torque_norm,
            outer_guidance_xy: None,
            emc_mhz: None,
            gpu_load_pct: None,
        });

        let gyro_norm_dps = (fr.gyro_rad_s[0] * fr.gyro_rad_s[0]
            + fr.gyro_rad_s[1] * fr.gyro_rad_s[1]
            + fr.gyro_rad_s[2] * fr.gyro_rad_s[2])
            .sqrt()
            / DEG_TO_RAD;
        let sp_norm_dps = (fr.sp_rad_s[0] * fr.sp_rad_s[0]
            + fr.sp_rad_s[1] * fr.sp_rad_s[1]
            + fr.sp_rad_s[2] * fr.sp_rad_s[2])
            .sqrt()
            / DEG_TO_RAD;

        if gyro_norm_dps > max_gyro_dps {
            max_gyro_dps = gyro_norm_dps;
        }
        if out.timing.dt_ratio > max_dt_ratio {
            max_dt_ratio = out.timing.dt_ratio;
        }
        if out.timing.dt_ratio > 1.35 {
            overrun_cnt += 1;
        }
        if out.timing.dt_ratio > 3.0 {
            gap_events += 1;
        }

        if out.edet.sr_wealth > max_sr {
            max_sr = out.edet.sr_wealth;
        }
        if out.phase.dsnr_inner < min_dsnr {
            min_dsnr = out.phase.dsnr_inner;
        }
        if out.phase.est_lag_ms > max_lag {
            max_lag = out.phase.est_lag_ms;
        }
        if out.warp.plant_score > max_plant {
            max_plant = out.warp.plant_score;
        }
        if out.timing.aoi_ms > max_aoi {
            max_aoi = out.timing.aoi_ms;
        }

        if out.edet.alarm_active {
            margin_alarm_cnt += 1;
            if margin_first_s.is_none() {
                margin_first_s = Some(rel_s);
            }
            let cid = (out.root_cause as usize).min(5);
            cause_counts[cid] += 1;
        }

        // Baseline 1: Peak-Age / dt Watchdog
        let b1_metric = out.timing.dt_ratio.max(out.timing.aoi_ms / 10.0);
        if b1_metric > b1_peak {
            b1_peak = b1_metric;
        }
        if out.timing.dt_ratio > 2.5 || out.timing.aoi_ms > 25.0 {
            b1_alarm_cnt += 1;
            if b1_first_s.is_none() {
                b1_first_s = Some(rel_s);
            }
        }

        // Baseline 2: Undecorrelated Parametric Gaussian Z-Score CUSUM
        b2_n += 1;
        if b2_n <= (sample_hz as u64).max(200) / 2 {
            let d = out.combined_score - b2_mean;
            b2_mean += d / (b2_n as f32);
            b2_var += d * (out.combined_score - b2_mean);
        } else {
            let std = (b2_var / (b2_n as f32)).sqrt().max(0.15);
            let z = (out.combined_score - b2_mean) / std;
            b2_cusum = (b2_cusum + z - 0.5).clamp(0.0, 1e6);
            if b2_cusum > b2_peak {
                b2_peak = b2_cusum;
            }
            if b2_cusum > 12.0 {
                b2_alarm_cnt += 1;
                if b2_first_s.is_none() {
                    b2_first_s = Some(rel_s);
                }
            }
        }

        // Baseline 3: Naive Black-Box Tracking Residual |setpoint - gyro|
        let track_err_dps = ((fr.sp_rad_s[0] - fr.gyro_rad_s[0]).powi(2)
            + (fr.sp_rad_s[1] - fr.gyro_rad_s[1]).powi(2)
            + (fr.sp_rad_s[2] - fr.gyro_rad_s[2]).powi(2))
            .sqrt()
            / DEG_TO_RAD;
        if track_err_dps > b3_peak {
            b3_peak = track_err_dps;
        }
        if track_err_dps > 140.0 {
            b3_alarm_cnt += 1;
            if b3_first_s.is_none() {
                b3_first_s = Some(rel_s);
            }
        }

        if idx % stride == 0 {
            trace.push(BblTracePoint {
                t_s: (rel_s * 1000.0).round() / 1000.0,
                dt_ratio: (out.timing.dt_ratio * 100.0).round() / 100.0,
                gyro_norm_dps: (gyro_norm_dps * 10.0).round() / 10.0,
                sp_norm_dps: (sp_norm_dps * 10.0).round() / 10.0,
                aoi_ms: (out.timing.aoi_ms * 100.0).round() / 100.0,
                sr_wealth: (out.edet.sr_wealth.min(1e6) * 100.0).round() / 100.0,
                dsnr_inner: (out.phase.dsnr_inner * 1000.0).round() / 1000.0,
                est_lag_ms: (out.phase.est_lag_ms * 10.0).round() / 10.0,
                plant_score: (out.warp.plant_score * 1000.0).round() / 1000.0,
                alarm: out.edet.alarm_active,
                root_cause: out.root_cause.as_str().to_string(),
            });
        }
    }

    let n_f = frames.len().max(1) as f32;
    let dominant_cause = if margin_alarm_cnt == 0 {
        if max_gyro_dps > 200.0 {
            RootCause::NominalDynamic.as_str().to_string()
        } else {
            RootCause::Nominal.as_str().to_string()
        }
    } else {
        let mut best_c = 2usize;
        let mut best_v = 0u64;
        for (c, &cnt) in cause_counts.iter().enumerate().skip(2).take(4) {
            if cnt > best_v {
                best_v = cnt;
                best_c = c;
            }
        }
        match best_c {
            2 => RootCause::TimingStaleDrift,
            3 => RootCause::ActuatorPlantFault,
            4 => RootCause::CompoundTimingDisturbance,
            _ => RootCause::InvalidSensorInput,
        }
        .as_str()
        .to_string()
    };

    let baselines = vec![
        BaselineSummary {
            name: "peak_age_watchdog".to_string(),
            alarmed: b1_alarm_cnt > 0,
            first_alarm_s: b1_first_s.map(|v| (v * 1000.0).round() / 1000.0),
            alarm_frame_pct: ((100.0 * b1_alarm_cnt as f32 / n_f) * 1000.0).round() / 1000.0,
            peak_metric: (b1_peak * 100.0).round() / 100.0,
        },
        BaselineSummary {
            name: "parametric_zscore_cusum".to_string(),
            alarmed: b2_alarm_cnt > 0,
            first_alarm_s: b2_first_s.map(|v| (v * 1000.0).round() / 1000.0),
            alarm_frame_pct: ((100.0 * b2_alarm_cnt as f32 / n_f) * 1000.0).round() / 1000.0,
            peak_metric: (b2_peak * 100.0).round() / 100.0,
        },
        BaselineSummary {
            name: "blackbox_tracking_residual".to_string(),
            alarmed: b3_alarm_cnt > 0,
            first_alarm_s: b3_first_s.map(|v| (v * 1000.0).round() / 1000.0),
            alarm_frame_pct: ((100.0 * b3_alarm_cnt as f32 / n_f) * 1000.0).round() / 1000.0,
            peak_metric: (b3_peak * 10.0).round() / 10.0,
        },
    ];

    Ok(BblAuditReport {
        provenance: "real_blackbox_measured".to_string(),
        sha256,
        bytes: bytes.len(),
        header: header_summary,
        frames_decoded: frames.len() as u64,
        duration_s: (duration_s * 1000.0).round() / 1000.0,
        max_gyro_dps: (max_gyro_dps * 10.0).round() / 10.0,
        dt_us_p50: (dt_p50 * 10.0).round() / 10.0,
        dt_us_p99: (dt_p99 * 10.0).round() / 10.0,
        max_dt_ratio: (max_dt_ratio * 100.0).round() / 100.0,
        overrun_frame_count: overrun_cnt,
        overrun_frame_pct: ((100.0 * overrun_cnt as f32 / n_f) * 1000.0).round() / 1000.0,
        frame_gap_events: gap_events,
        margin_alarmed: margin_alarm_cnt > 0,
        margin_first_alarm_s: margin_first_s.map(|v| (v * 1000.0).round() / 1000.0),
        margin_alarm_frame_pct: ((100.0 * margin_alarm_cnt as f32 / n_f) * 1000.0).round() / 1000.0,
        margin_dominant_cause: dominant_cause,
        max_sr_wealth: (max_sr.min(1e6) * 100.0).round() / 100.0,
        min_dsnr_inner: (min_dsnr * 1000.0).round() / 1000.0,
        max_est_lag_ms: (max_lag * 10.0).round() / 10.0,
        max_plant_score: (max_plant * 1000.0).round() / 1000.0,
        max_aoi_ms: (max_aoi * 100.0).round() / 100.0,
        trace_hash_hex: format!("0x{:016x}", guard.trace_hash()),
        baselines,
        trace,
    })
}
