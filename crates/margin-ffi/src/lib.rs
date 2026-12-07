//! C-ABI dynamic library bridge exposing the exact compiled Rust `margin-core`
//! detector and threshold-switched Budget-CBLF safety filter to the Betaflight SITL
//! Python harness (guaranteeing bit-identical results with Cortex-M7, Aleph aarch64, and WASM).

use margin_core::safety::{SwitchedFilterParams, apply_switched_safety_filter};
use margin_core::{GuardConfig, MarginGuard, SampleInput};

#[repr(C)]
pub struct FfiStepOutput {
    pub aoi_ms: f32,
    pub aoi_excess_ms_s: f32,
    pub dt_us: f32,
    pub dt_ratio: f32,
    pub window_overruns_m: u32,
    pub dsnr_inner: f32,
    pub dsnr_outer: f32,
    pub est_lag_ms: f32,
    pub plant_resid_rad_s2: f32,
    pub plant_score: f32,
    pub timing_score: f32,
    pub phase_score: f32,
    pub combined_score: f32,
    pub sr_wealth: f32,
    pub cusum_wealth: f32,
    pub last_e_value: f32,
    pub alarm_active: u32,
    pub root_cause: u32,
    pub safety_filter_trigger: u32,
    pub trace_hash: u64,
}

#[repr(C)]
pub struct FfiSafetyOut {
    pub engaged: u32,
    pub ax: f32,
    pub ay: f32,
    pub lift_margin: f32,
}

#[unsafe(no_mangle)]
pub extern "C" fn margin_guard_new(
    sample_hz: f32,
    nominal_aoi_ms: f32,
    arl_threshold_b: f32,
    block_us: u64,
    calib_blocks: u32,
    enable_ch1: u32,
    enable_ch2: u32,
    enable_ch3: u32,
) -> *mut MarginGuard {
    let mut cfg = GuardConfig::default();
    cfg.sample_hz = sample_hz;
    cfg.nominal_aoi_ms = nominal_aoi_ms;
    cfg.arl_threshold_b = arl_threshold_b;
    cfg.block_us = block_us;
    cfg.calib_blocks = calib_blocks;
    cfg.enable_ch1_timing = enable_ch1 != 0;
    cfg.enable_ch2_phase = enable_ch2 != 0;
    cfg.enable_ch3_warp = enable_ch3 != 0;
    Box::into_raw(Box::new(MarginGuard::new(cfg)))
}

#[unsafe(no_mangle)]
pub extern "C" fn margin_guard_free(ptr: *mut MarginGuard) {
    if !ptr.is_null() {
        unsafe {
            drop(Box::from_raw(ptr));
        }
    }
}

#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub extern "C" fn margin_guard_step(
    ptr: *mut MarginGuard,
    time_us: u64,
    has_capture_time: u32,
    capture_time_us: u64,
    gx: f32,
    gy: f32,
    gz: f32,
    sx: f32,
    sy: f32,
    sz: f32,
    m0: f32,
    m1: f32,
    m2: f32,
    m3: f32,
    has_outer: u32,
    outer_app_x: f32,
    outer_app_y: f32,
    outer_ideal_x: f32,
    outer_ideal_y: f32,
    out: *mut FfiStepOutput,
) {
    if ptr.is_null() || out.is_null() {
        return;
    }
    let guard = unsafe { &mut *ptr };
    let res = guard.step(SampleInput {
        time_us,
        capture_time_us: if has_capture_time != 0 {
            Some(capture_time_us)
        } else {
            None
        },
        gyro_rad_s: [gx, gy, gz],
        setpoint_rad_s: [sx, sy, sz],
        motors_norm: [m0, m1, m2, m3],
        applied_torque_nm: None,
        applied_pid_sum: None,
        outer_guidance_xy: if has_outer != 0 {
            Some(([outer_app_x, outer_app_y], [outer_ideal_x, outer_ideal_y]))
        } else {
            None
        },
        emc_mhz: None,
        gpu_load_pct: None,
    });
    unsafe {
        *out = FfiStepOutput {
            aoi_ms: res.timing.aoi_ms,
            aoi_excess_ms_s: res.timing.aoi_excess_ms_s,
            dt_us: res.timing.dt_us,
            dt_ratio: res.timing.dt_ratio,
            window_overruns_m: res.timing.window_overruns_m as u32,
            dsnr_inner: res.phase.dsnr_inner,
            dsnr_outer: res.phase.dsnr_outer,
            est_lag_ms: res.phase.est_lag_ms,
            plant_resid_rad_s2: res.warp.plant_resid_rad_s2,
            plant_score: res.warp.plant_score,
            timing_score: res.timing.timing_score,
            phase_score: res.phase.phase_score,
            combined_score: res.combined_score,
            sr_wealth: res.edet.sr_wealth,
            cusum_wealth: res.edet.cusum_wealth,
            last_e_value: res.edet.last_e_value,
            alarm_active: if res.edet.alarm_active { 1 } else { 0 },
            root_cause: res.root_cause as u32,
            safety_filter_trigger: if res.safety_filter_trigger { 1 } else { 0 },
            trace_hash: guard.trace_hash(),
        };
    }
}

#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub extern "C" fn margin_switched_filter(
    trigger: u32,
    aoi_ms: f32,
    nom_ax: f32,
    nom_ay: f32,
    vx: f32,
    vy: f32,
    beta_decay: f32,
    kd_scale: f32,
    alpha_lead: f32,
    max_tilt_rad: f32,
    out: *mut FfiSafetyOut,
) {
    if out.is_null() {
        return;
    }
    let params = SwitchedFilterParams {
        beta_decay,
        kd_scale,
        alpha_lead,
        max_tilt_rad,
    };
    let r = apply_switched_safety_filter(
        &params,
        trigger != 0,
        aoi_ms,
        [nom_ax, nom_ay],
        [vx, vy],
        9.81,
    );
    unsafe {
        *out = FfiSafetyOut {
            engaged: if r.engaged { 1 } else { 0 },
            ax: r.accel_xy[0],
            ay: r.accel_xy[1],
            lift_margin: r.lift_margin,
        };
    }
}
