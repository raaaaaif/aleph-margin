//! `margin-core`: Zero-allocation `#![no_std]` real-time timing drift, phase-lag, WARP INT8
//! inverse-dynamics residual, and Ramdas Universal E-Detector core.
//!
//! Compiles bit-identically for:
//! - Tier-0 Simplex Guardian: bare-metal ARM Cortex-M7 (`thumbv7em-none-eabihf`, Aleph STM32H747)
//! - Tier-1 Onboard Service: Linux `aarch64` (Aleph Jetson Orin NX NixOS + `elodin-db`)
//! - Interactive Auditor: `wasm32-unknown-unknown` (zero-install browser `.bbl` & SITL workbench)

#![no_std]
#![deny(clippy::unwrap_used)]
#![deny(clippy::expect_used)]
#![deny(clippy::panic)]

#[cfg(test)]
extern crate std;

pub mod clock;
pub mod edetector;
pub mod phase;
pub mod safety;
pub mod timing;
pub mod warp_int8;

use edetector::{EDetectorState, UniversalEDetector};
use phase::{PhaseMetrics, PhaseMonitor, PidGains};
use safety::{RootCause, SwitchedFilterParams, classify_root_cause};
use timing::{TimingMetrics, TimingMonitor};
use warp_int8::{AirframeParams, WarpMetrics, WarpResidualMonitor};

/// Configuration for `MarginGuard` (all static stack values, zero heap allocations).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GuardConfig {
    pub sample_hz: f32,
    pub nominal_aoi_ms: f32,
    pub arl_threshold_b: f32,
    pub block_us: u64,
    pub calib_blocks: u32,
    pub pid_gains: PidGains,
    pub airframe: AirframeParams,
    pub switched_filter: SwitchedFilterParams,
    /// Enable/disable individual channels for causal ablations & interactive inspection.
    pub enable_ch1_timing: bool,
    pub enable_ch2_phase: bool,
    pub enable_ch3_warp: bool,
}

impl Default for GuardConfig {
    fn default() -> Self {
        Self {
            sample_hz: 1000.0,
            nominal_aoi_ms: 6.0,
            arl_threshold_b: 120.0,
            block_us: 25_000,
            calib_blocks: 20,
            pid_gains: PidGains::default(),
            airframe: AirframeParams::default(),
            switched_filter: SwitchedFilterParams::default(),
            enable_ch1_timing: true,
            enable_ch2_phase: true,
            enable_ch3_warp: true,
        }
    }
}

/// Single-tick causal telemetry input (works identically for SITL, `.bbl`, and Aleph `elodin-db`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SampleInput {
    /// Local / log monotonic timestamp in microseconds.
    pub time_us: u64,
    /// Optional source capture timestamp in microseconds (for dual-clock SITL / Aleph HITL).
    pub capture_time_us: Option<u64>,
    /// Body angular velocity [wx, wy, wz] in rad/s (FLU).
    pub gyro_rad_s: [f32; 3],
    /// Desired angular rate setpoint [rx, ry, rz] in rad/s (FLU).
    pub setpoint_rad_s: [f32; 3],
    /// Normalized motor commands [BR, FR, BL, FL] in [0.0, 1.0].
    pub motors_norm: [f32; 4],
    /// Optional explicit applied torque [tx, ty, tz] in N*m (if available directly from PID/LQR).
    pub applied_torque_nm: Option<[f32; 3]>,
    /// Optional signed inner-loop PID controller sum (e.g. Betaflight axisP+D+F) for Channel 2
    /// phase comparison without altering Channel 3 physical motor-mixer torque scaling.
    pub applied_pid_sum: Option<[f32; 3]>,
    /// Optional outer-loop guidance `(applied_accel_xy, ideal_accel_xy)` for SITL/Aleph autonomy.
    pub outer_guidance_xy: Option<([f32; 2], [f32; 2])>,
    /// Optional Jetson Orin EMC memory clock (MHz).
    pub emc_mhz: Option<f32>,
    /// Optional Jetson Orin GPU load (%).
    pub gpu_load_pct: Option<f32>,
}

/// Per-tick detector output suitable for direct zero-copy publishing to `elodin-db`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GuardOutput {
    pub time_us: u64,
    pub timing: TimingMetrics,
    pub phase: PhaseMetrics,
    pub warp: WarpMetrics,
    pub edet: EDetectorState,
    pub combined_score: f32,
    pub root_cause: RootCause,
    pub safety_filter_trigger: bool,
}

/// Unified `#![no_std]` zero-allocation runtime guard.
#[derive(Debug, Clone, Copy)]
pub struct MarginGuard {
    cfg: GuardConfig,
    timing: TimingMonitor,
    phase: PhaseMonitor,
    warp: WarpResidualMonitor,
    edet: UniversalEDetector,
    ticks: u64,
    first_alarm_time_us: Option<u64>,
    first_alarm_cause: RootCause,
    last_active_fault_cause: RootCause,
    /// Deterministic 64-bit FNV-1a running trace digest for cross-target bit-exact verification.
    trace_hash: u64,
}

impl MarginGuard {
    pub fn new(cfg: GuardConfig) -> Self {
        let hz = if cfg.sample_hz > 10.0 { cfg.sample_hz } else { 1000.0 };
        let nom_dt_us = 1_000_000.0 / hz;
        Self {
            timing: TimingMonitor::new(nom_dt_us, cfg.nominal_aoi_ms),
            phase: PhaseMonitor::new(cfg.pid_gains, hz),
            warp: WarpResidualMonitor::new(cfg.airframe),
            edet: UniversalEDetector::new(cfg.arl_threshold_b, cfg.block_us, cfg.calib_blocks),
            cfg,
            ticks: 0,
            first_alarm_time_us: None,
            first_alarm_cause: RootCause::Nominal,
            last_active_fault_cause: RootCause::Nominal,
            trace_hash: 0xcbf2_9ce4_8422_2325,
        }
    }

    /// Initialize a `MarginGuard` directly in-place inside caller-owned `MaybeUninit` storage
    /// (e.g. STM32H747 DTCM `.bss`) without constructing a 3.7 KB temporary on the call stack.
    ///
    /// # Safety
    /// Uses zero-initialization followed by full field-by-field writes for every field.
    pub fn init_in_place(
        slot: &mut core::mem::MaybeUninit<Self>,
        cfg: GuardConfig,
    ) -> &mut Self {
        let hz = if cfg.sample_hz > 10.0 { cfg.sample_hz } else { 1000.0 };
        let nom_dt_us = 1_000_000.0 / hz;
        let ptr = slot.as_mut_ptr();
        unsafe {
            core::ptr::write_bytes(ptr, 0, 1);
            core::ptr::addr_of_mut!((*ptr).cfg).write(cfg);
            core::ptr::addr_of_mut!((*ptr).timing)
                .write(TimingMonitor::new(nom_dt_us, cfg.nominal_aoi_ms));
            (*core::ptr::addr_of_mut!((*ptr).phase)).reconfigure(cfg.pid_gains, hz);
            core::ptr::addr_of_mut!((*ptr).warp).write(WarpResidualMonitor::new(cfg.airframe));
            core::ptr::addr_of_mut!((*ptr).edet).write(UniversalEDetector::new(
                cfg.arl_threshold_b,
                cfg.block_us,
                cfg.calib_blocks,
            ));
            core::ptr::addr_of_mut!((*ptr).ticks).write(0);
            core::ptr::addr_of_mut!((*ptr).first_alarm_time_us).write(None);
            core::ptr::addr_of_mut!((*ptr).first_alarm_cause).write(RootCause::Nominal);
            core::ptr::addr_of_mut!((*ptr).last_active_fault_cause).write(RootCause::Nominal);
            core::ptr::addr_of_mut!((*ptr).trace_hash).write(0xcbf2_9ce4_8422_2325);
            slot.assume_init_mut()
        }
    }

    pub fn config(&self) -> &GuardConfig {
        &self.cfg
    }

    pub fn set_arl_threshold(&mut self, b: f32) {
        self.cfg.arl_threshold_b = b;
        self.edet.set_arl_threshold(b);
    }

    pub fn first_alarm(&self) -> Option<(u64, RootCause)> {
        self.first_alarm_time_us.map(|t| (t, self.first_alarm_cause))
    }

    pub fn trace_hash(&self) -> u64 {
        self.trace_hash
    }

    pub fn ticks(&self) -> u64 {
        self.ticks
    }

    pub fn reset(&mut self) {
        self.timing.reset();
        self.phase.reset();
        self.warp.reset();
        self.edet.reset();
        self.ticks = 0;
        self.first_alarm_time_us = None;
        self.first_alarm_cause = RootCause::Nominal;
        self.last_active_fault_cause = RootCause::Nominal;
        self.trace_hash = 0xcbf2_9ce4_8422_2325;
    }

    /// Process a single telemetry sample in O(1) time with zero heap allocations.
    /// Sanitizes NaN / Inf inputs so corrupted sensors never poison internal filter states.
    pub fn step(&mut self, input: SampleInput) -> GuardOutput {
        self.ticks = self.ticks.saturating_add(1);

        let gyro_ok = all_finite_bounded_3(input.gyro_rad_s, 200.0);
        let sp_ok = all_finite_bounded_3(input.setpoint_rad_s, 200.0);
        let mot_ok = all_finite_bounded_4(input.motors_norm, 2.0);
        let torque_ok = match input.applied_torque_nm {
            Some(t) => all_finite_bounded_3(t, 100.0),
            None => true,
        };
        let input_valid = gyro_ok && sp_ok && mot_ok && torque_ok;

        let gyro = if gyro_ok { input.gyro_rad_s } else { [0.0; 3] };
        let sp = if sp_ok { input.setpoint_rad_s } else { [0.0; 3] };
        let motors = if mot_ok { input.motors_norm } else { [0.0; 4] };
        let torque = match input.applied_torque_nm {
            Some(t) if torque_ok => Some(t),
            _ => None,
        };
        let outer = match input.outer_guidance_xy {
            Some((a, b))
                if a[0].is_finite()
                    && a[1].is_finite()
                    && b[0].is_finite()
                    && b[1].is_finite()
                    && a[0].abs() <= 500.0
                    && a[1].abs() <= 500.0
                    && b[0].abs() <= 500.0
                    && b[1].abs() <= 500.0 =>
            {
                Some((a, b))
            }
            _ => None,
        };

        let timing = self.timing.update(
            input.time_us,
            input.capture_time_us,
            input.emc_mhz,
            input.gpu_load_pct,
        );
        let dt_s = timing.dt_us * 1e-6;

        let applied_tau = torque.unwrap_or_else(|| {
            let mut thrust = [0.0_f32; 4];
            for i in 0..4 {
                thrust[i] = motors[i].clamp(0.0, 1.0) * self.cfg.airframe.motor_max_thrust_n;
            }
            WarpResidualMonitor::mix_quad_x_torque(&self.cfg.airframe, thrust)
        });

        let phase_applied = match input.applied_pid_sum {
            Some(p) if all_finite_bounded_3(p, 100.0) => p,
            _ => applied_tau,
        };

        let phase = self.phase.update(dt_s, gyro, sp, phase_applied, outer);
        let warp = self.warp.update(dt_s, gyro, motors, torque, self.edet.is_calibrating());

        let mut combined_score = 0.0_f32;
        if self.cfg.enable_ch1_timing {
            combined_score += timing.timing_score;
        }
        if self.cfg.enable_ch2_phase {
            combined_score += phase.phase_score;
        }
        if self.cfg.enable_ch3_warp {
            combined_score += warp.plant_score;
        }
        if !input_valid {
            combined_score += 2.0;
        }

        let edet = self.edet.update(
            combined_score,
            phase.excitation_rad_s,
            timing.dt_us.max(1.0) as u64,
        );

        let raw_cause = classify_root_cause(input_valid, &timing, &phase, &warp, &edet);
        let timing_hot = timing.timing_score >= 0.75 || timing.aoi_ms >= 25.0 || phase.phase_score >= 0.75;
        let plant_hot = warp.plant_score >= 0.90;
        let root_cause = if !edet.alarm_active {
            self.last_active_fault_cause = RootCause::Nominal;
            raw_cause
        } else if timing_hot || plant_hot || !input_valid {
            self.last_active_fault_cause = raw_cause;
            raw_cause
        } else if self.last_active_fault_cause != RootCause::Nominal {
            self.last_active_fault_cause
        } else {
            raw_cause
        };
        if edet.alarm_active && self.first_alarm_time_us.is_none() {
            self.first_alarm_time_us = Some(input.time_us);
            self.first_alarm_cause = root_cause;
        }

        let safety_filter_trigger = edet.alarm_active
            && matches!(
                root_cause,
                RootCause::TimingStaleDrift | RootCause::CompoundTimingDisturbance
            );

        // Update deterministic cross-target verification digest (quantized to 1e-3 to stay exact across FMA)
        let q_score = (combined_score.clamp(0.0, 1000.0) * 1000.0) as u32;
        let q_wealth = (edet.sr_wealth.clamp(0.0, 1e6) * 10.0) as u32;
        self.trace_hash = fnv1a_mix(self.trace_hash, root_cause as u32);
        self.trace_hash = fnv1a_mix(self.trace_hash, q_score);
        self.trace_hash = fnv1a_mix(self.trace_hash, q_wealth);

        GuardOutput {
            time_us: input.time_us,
            timing,
            phase,
            warp,
            edet,
            combined_score,
            root_cause,
            safety_filter_trigger,
        }
    }
}

#[inline]
fn all_finite_bounded_3(v: [f32; 3], bound: f32) -> bool {
    v[0].is_finite()
        && v[1].is_finite()
        && v[2].is_finite()
        && v[0].abs() <= bound
        && v[1].abs() <= bound
        && v[2].abs() <= bound
}

#[inline]
fn all_finite_bounded_4(v: [f32; 4], bound: f32) -> bool {
    v[0].is_finite()
        && v[1].is_finite()
        && v[2].is_finite()
        && v[3].is_finite()
        && v[0].abs() <= bound
        && v[1].abs() <= bound
        && v[2].abs() <= bound
        && v[3].abs() <= bound
}

#[inline]
fn fnv1a_mix(mut h: u64, val: u32) -> u64 {
    for b in val.to_le_bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::alloc::{GlobalAlloc, Layout};
    use core::sync::atomic::{AtomicUsize, Ordering};
    use proptest::prelude::*;
    use std::alloc::System;

    struct CountingAlloc;
    std::thread_local! {
        static TRACK_THREAD: core::cell::Cell<bool> = const { core::cell::Cell::new(false) };
    }
    static ALLOC_COUNT: AtomicUsize = AtomicUsize::new(0);

    unsafe impl GlobalAlloc for CountingAlloc {
        unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
            let _ = TRACK_THREAD.try_with(|f| {
                if f.get() {
                    ALLOC_COUNT.fetch_add(1, Ordering::Relaxed);
                }
            });
            unsafe { System.alloc(layout) }
        }
        unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
            unsafe { System.dealloc(ptr, layout) }
        }
    }

    #[global_allocator]
    static GLOBAL: CountingAlloc = CountingAlloc;

    #[test]
    fn zero_heap_allocations_over_100k_ticks_and_l1_footprint() {
        let mut guard = MarginGuard::new(GuardConfig::default());
        assert!(
            core::mem::size_of::<MarginGuard>() < 4096,
            "MarginGuard size {} exceeds 4 KB DTCM budget",
            core::mem::size_of::<MarginGuard>()
        );
        assert_eq!(warp_int8::ResidualNetInt8::weight_bytes(), 400);

        TRACK_THREAD.with(|f| f.set(true));
        let before = ALLOC_COUNT.load(Ordering::SeqCst);
        for k in 0..100_000u64 {
            let t = k * 1000;
            let out = guard.step(SampleInput {
                time_us: t,
                capture_time_us: Some(t),
                gyro_rad_s: [0.05, -0.02, 0.01],
                setpoint_rad_s: [0.05, -0.02, 0.01],
                motors_norm: [0.25, 0.25, 0.25, 0.25],
                applied_torque_nm: None,
                applied_pid_sum: None,
                outer_guidance_xy: None,
                emc_mhz: Some(2133.0),
                gpu_load_pct: Some(20.0),
            });
            assert!(out.combined_score.is_finite());
            assert!(out.edet.sr_wealth.is_finite());
        }
        let after = ALLOC_COUNT.load(Ordering::SeqCst);
        TRACK_THREAD.with(|f| f.set(false));
        assert_eq!(before, after, "margin-core hot loop performed heap allocations!");
    }

    #[test]
    fn clock_skew_50ppm_does_not_false_alarm_but_queue_burst_does() {
        let mut f = clock::ClockSkewFilter::new(100);
        // Simulate 180 seconds of flight at 100 Hz with +50 ppm crystal skew (= 9.0 ms raw drift!)
        let mut max_err_clean = 0.0_f32;
        for k in 0..18_000u64 {
            let tx_us = k * 10_000;
            let skew_us = (tx_us as f64 * 50.0e-6) as u64;
            let rx_us = tx_us + 2_000 + skew_us; // 2 ms constant wire latency + 50 ppm skew
            let est = f.update(tx_us, rx_us);
            if k > 300 && est.true_aoi_ms > max_err_clean {
                max_err_clean = est.true_aoi_ms;
            }
        }
        assert!(
            max_err_clean < 0.8,
            "50 ppm crystal drift leaked into AoI: max={max_err_clean} ms"
        );
        // Now inject a real 120 ms FIFO backlog burst at t=180s
        let tx_us = 18_001 * 10_000;
        let skew_us = (tx_us as f64 * 50.0e-6) as u64;
        let est = f.update(tx_us, tx_us + 2_000 + skew_us + 120_000);
        assert!(
            est.true_aoi_ms > 115.0 && est.true_aoi_ms < 125.0,
            "failed to isolate 120 ms queue burst: got {} ms",
            est.true_aoi_ms
        );
    }

    #[test]
    fn dwt_32bit_wraparound_unwraps_cleanly() {
        let prev = u32::MAX - 200;
        let curr = 600u32; // wrapped across u32::MAX by 801 cycles
        let (total, us) = clock::ClockSkewFilter::unwrap_dwt_us(prev, curr, 1_000_000, 400_000_000);
        assert_eq!(total, 1_000_801);
        assert_eq!(us, 2_502);
    }

    #[test]
    fn fp32_vs_int8_residual_sqnr_above_35db() {
        let fp = warp_int8::ResidualNetFp32::default_aerodynamic();
        let q8 = warp_int8::ResidualNetInt8::from_fp32(&fp);
        let mut sig_p = 0.0_f64;
        let mut err_p = 0.0_f64;
        for i in 0..256 {
            let t = i as f32 * 0.07;
            let x = [
                libm::sinf(t),
                libm::cosf(t * 1.3),
                libm::sinf(t * 0.5),
                0.8 * libm::cosf(t * 0.9),
                -0.6 * libm::sinf(t * 1.1),
                0.3 * libm::cosf(t * 0.4),
            ];
            let y_fp = fp.forward(x);
            let y_q8 = q8.forward(x);
            for j in 0..3 {
                sig_p += (y_fp[j] as f64) * (y_fp[j] as f64);
                let d = (y_fp[j] - y_q8[j]) as f64;
                err_p += d * d;
            }
        }
        let sqnr_db = 10.0 * (sig_p / (err_p + 1e-18)).log10();
        assert!(sqnr_db > 35.0, "INT8 SQNR too low: {sqnr_db:.2} dB");
    }

    #[test]
    fn three_way_root_cause_separates_timing_vs_actuator_vs_aggressive() {
        let mut cfg = GuardConfig::default();
        cfg.sample_hz = 500.0;
        cfg.arl_threshold_b = 40.0;
        cfg.calib_blocks = 12;

        // 1. Nominal aggressive FPV maneuver + crisp stick stop (physically consistent closed-loop PD+F roll)
        let mut g_nom = MarginGuard::new(cfg);
        let mut w_roll = 0.0_f32;
        let mut sp_filt = 0.0_f32;
        let mut prev_sp = 0.0_f32;
        let mut prev_w = 0.0_f32;
        let mut dw_lpf = 0.0_f32;
        let mut dsp_lpf = 0.0_f32;
        let dt_s = 0.002_f32;
        let ixx = cfg.airframe.inertia_diag[0];
        let drag_x = cfg.airframe.angular_drag[0];
        for k in 0..1000u64 {
            let t = k * 2000;
            // Realistic smoothed RC stick command: 400 deg/s (~7 rad/s) FPV roll + abrupt stop
            let sp_raw = if (300..420).contains(&k) { 7.0 } else { 0.0 };
            sp_filt += 0.20 * (sp_raw - sp_filt);
            let dsp = (sp_filt - prev_sp) / dt_s;
            let dw = (w_roll - prev_w) / dt_s;
            let alpha_d = dt_s / (dt_s + 0.0035);
            dw_lpf += alpha_d * (dw - dw_lpf);
            dsp_lpf += alpha_d * (dsp - dsp_lpf);
            let tau_x = ((cfg.pid_gains.kp[0] * (sp_filt - w_roll)
                - cfg.pid_gains.kd[0] * dw_lpf
                + cfg.pid_gains.kf[0] * dsp_lpf)
                * 12.0)
                .clamp(-2.0, 2.0);
            let alpha_x = (tau_x - drag_x * w_roll) / ixx;
            prev_sp = sp_filt;
            prev_w = w_roll;
            w_roll += alpha_x * dt_s;

            let out = g_nom.step(SampleInput {
                time_us: t,
                capture_time_us: Some(t),
                gyro_rad_s: [w_roll, 0.0, 0.0],
                setpoint_rad_s: [sp_filt, 0.0, 0.0],
                motors_norm: [0.25, 0.25, 0.25, 0.25],
                applied_torque_nm: Some([tau_x, 0.0, 0.0]),
                applied_pid_sum: None,
                outer_guidance_xy: None,
                emc_mhz: Some(2133.0),
                gpu_load_pct: Some(15.0),
            });
            assert!(
                !out.edet.alarm_active,
                "false alarm during nominal aggressive stick-stop at tick {k} (score={}, phase={}, warp={}, sr={})",
                out.combined_score,
                out.phase.phase_score,
                out.warp.plant_score,
                out.edet.sr_wealth
            );
        }

        // 2. Stale-data timing backlog (clean airframe, realistic monotonic 180 ms stall-and-drain)
        let mut g_tim = MarginGuard::new(cfg);
        for k in 0..1000u64 {
            let t = k * 2000;
            // Freeze capture_t at t=600 ms during [600, 780) ms stall, then drain FIFO 180 ms behind
            let cap_t = if k < 300 {
                t
            } else if k < 390 {
                300 * 2000
            } else {
                t - 180_000
            };
            g_tim.step(SampleInput {
                time_us: t,
                capture_time_us: Some(cap_t),
                gyro_rad_s: [0.1, 0.0, 0.0],
                setpoint_rad_s: [0.1, 0.0, 0.0],
                motors_norm: [0.25, 0.25, 0.25, 0.25],
                applied_torque_nm: Some([0.0, 0.0, 0.0]),
                applied_pid_sum: None,
                outer_guidance_xy: None,
                emc_mhz: Some(800.0),
                gpu_load_pct: Some(95.0),
            });
        }
        let (_, cause_t) = g_tim.first_alarm().expect("timing overrun should trigger alarm");
        assert_eq!(cause_t, RootCause::TimingStaleDrift);

        // 3. Actuator fault / ESC desync (clean dt & timing, huge unmodeled roll torque vs gyro)
        let mut g_act = MarginGuard::new(cfg);
        for k in 0..1000u64 {
            let t = k * 2000;
            // Motor 0 dead -> command demands massive roll torque while gyro stays flat/divergent
            let m = if k >= 300 { [0.0, 0.95, 0.95, 0.95] } else { [0.25, 0.25, 0.25, 0.25] };
            g_act.step(SampleInput {
                time_us: t,
                capture_time_us: Some(t),
                gyro_rad_s: [0.0, 0.0, 0.0],
                setpoint_rad_s: [0.0, 0.0, 0.0],
                motors_norm: m,
                applied_torque_nm: None,
                applied_pid_sum: None,
                outer_guidance_xy: None,
                emc_mhz: Some(2133.0),
                gpu_load_pct: Some(15.0),
            });
        }
        let (_, cause_a) = g_act.first_alarm().expect("actuator desync should trigger alarm");
        assert_eq!(cause_a, RootCause::ActuatorPlantFault);
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(500))]
        #[test]
        fn adversarial_fuzz_never_panics_or_emits_nan(
            steps in prop::collection::vec(
                (
                    any::<u64>(),
                    prop::option::of(any::<u64>()),
                    [prop::num::f32::ANY; 3],
                    [prop::num::f32::ANY; 3],
                    [prop::num::f32::ANY; 4],
                ),
                1..220
            )
        ) {
            let mut guard = MarginGuard::new(GuardConfig::default());
            for (t, cap, gyro, sp, mot) in steps {
                let out = guard.step(SampleInput {
                    time_us: t,
                    capture_time_us: cap,
                    gyro_rad_s: gyro,
                    setpoint_rad_s: sp,
                    motors_norm: mot,
                    applied_torque_nm: None,
                    applied_pid_sum: None,
                    outer_guidance_xy: None,
                    emc_mhz: None,
                    gpu_load_pct: None,
                });
                prop_assert!(out.combined_score.is_finite());
                prop_assert!(out.edet.sr_wealth.is_finite());
                prop_assert!(out.edet.cusum_wealth.is_finite());
                prop_assert!(out.timing.aoi_ms.is_finite());
                prop_assert!(out.phase.dsnr_inner.is_finite());
                prop_assert!(out.warp.plant_resid_rad_s2.is_finite());
            }
        }
    }
}
