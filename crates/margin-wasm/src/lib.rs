//! Browser WebAssembly (`wasm32-unknown-unknown`) build of `margin-core` + pure-Rust
//! `blackbox-log` `.bbl`/`.bfl` decoder + real-time 100 Hz closed-loop Red-Team corridor sandbox.
//!
//! Exports a minimal zero-glue raw WASM ABI loaded directly via native browser
//! `WebAssembly.instantiateStreaming` with zero bundler or `wasm-bindgen` requirement.
//! Guarantees bit-identical `trace_hash_hex` to native `bbl-to-elodin` and `aleph-margin-guard`.

mod live_sim;

use bbl_to_elodin::{AnalyzeOptions, analyze_bbl_bytes};
use live_sim::LiveCorridorSim;
use margin_core::{GuardConfig, MarginGuard, SampleInput};
use std::cell::RefCell;

thread_local! {
    static LAST_RESULT: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
    static LIVE_SIM: RefCell<Option<LiveCorridorSim>> = const { RefCell::new(None) };
}

#[unsafe(no_mangle)]
pub extern "C" fn wasm_alloc(len: usize) -> *mut u8 {
    let mut buf = Vec::<u8>::with_capacity(len);
    let ptr = buf.as_mut_ptr();
    std::mem::forget(buf);
    ptr
}

/// # Safety
/// `ptr` must have been returned by `wasm_alloc(len)` and not previously freed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn wasm_free(ptr: *mut u8, len: usize) {
    if !ptr.is_null() && len > 0 {
        unsafe {
            let _ = Vec::from_raw_parts(ptr, 0, len);
        }
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn wasm_result_ptr() -> *const u8 {
    LAST_RESULT.with(|cell| cell.borrow().as_ptr())
}

#[unsafe(no_mangle)]
pub extern "C" fn wasm_result_len() -> usize {
    LAST_RESULT.with(|cell| cell.borrow().len())
}

/// Parse and audit a raw Betaflight `.bbl`/`.bfl` file in browser memory using the exact
/// compiled Rust `margin-core` + `blackbox-log` engine. Writes UTF-8 JSON into `LAST_RESULT`.
/// Returns 0 on success, 1 on parse/input error.
///
/// # Safety
/// `ptr` must point to a valid readable buffer of at least `len` bytes in WASM linear memory.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn analyze_bbl_wasm(
    ptr: *const u8,
    len: usize,
    arl_b: f32,
    enable_ch1: u32,
    enable_ch2: u32,
    enable_ch3: u32,
) -> u32 {
    if ptr.is_null() || len == 0 {
        set_result(br#"{"error":"empty input buffer"}"#);
        return 1;
    }
    let slice = unsafe { std::slice::from_raw_parts(ptr, len) };
    let opts = AnalyzeOptions {
        arl_threshold_b: if arl_b >= 5.0 { arl_b } else { 250.0 },
        enable_ch1: enable_ch1 != 0,
        enable_ch2: enable_ch2 != 0,
        enable_ch3: enable_ch3 != 0,
        max_trace_points: 320,
        max_frames: 1_000_000,
    };
    match analyze_bbl_bytes(slice, opts) {
        Ok(report) => match serde_json::to_vec(&report) {
            Ok(bytes) => {
                set_result(&bytes);
                0
            }
            Err(e) => {
                set_result(format!(r#"{{"error":"serialize: {e}"}}"#).as_bytes());
                1
            }
        },
        Err(e) => {
            let escaped = e.replace('"', "'");
            set_result(format!(r#"{{"error":"{escaped}"}}"#).as_bytes());
            1
        }
    }
}

/// Deterministic cross-silicon verification vector (identical to `aleph-margin-guard --self-test`).
/// Returns the exact 64-bit FNV-1a `trace_hash()` so JS/CI can assert bit-exact parity
/// between `wasm32`, native `arm64`, and Aleph `aarch64`.
#[unsafe(no_mangle)]
pub extern "C" fn verify_cross_silicon_vector_hash(arl_b: f32) -> u64 {
    let cfg = GuardConfig {
        sample_hz: 800.0,
        nominal_aoi_ms: 6.0,
        arl_threshold_b: arl_b,
        ..Default::default()
    };
    let mut guard = MarginGuard::new(cfg);

    for k in 0..2_000u64 {
        let t_us = k * 1_250;
        let cap_us = if k < 1_200 {
            t_us
        } else if k < 1_440 {
            1_200 * 1_250
        } else {
            t_us.saturating_sub(300_000)
        };
        guard.step(SampleInput {
            time_us: t_us,
            capture_time_us: Some(cap_us),
            gyro_rad_s: [0.05, -0.03, 0.01],
            setpoint_rad_s: [0.05, -0.03, 0.01],
            motors_norm: [0.28, 0.28, 0.28, 0.28],
            applied_torque_nm: None,
            applied_pid_sum: None,
            outer_guidance_xy: None,
            emc_mhz: Some(2133.0),
            gpu_load_pct: Some(12.0),
        });
    }
    guard.trace_hash()
}

fn with_sim<F: FnOnce(&mut LiveCorridorSim)>(f: F) {
    LIVE_SIM.with(|cell| {
        let mut opt = cell.borrow_mut();
        let sim = opt.get_or_insert_with(LiveCorridorSim::new);
        f(sim);
    });
}

fn write_sim_snapshot() {
    with_sim(|sim| {
        if let Ok(bytes) = serde_json::to_vec(&sim.snapshot()) {
            set_result(&bytes);
        }
    });
}

#[unsafe(no_mangle)]
pub extern "C" fn sim_reset(
    queue_mode: u32,
    budget_cblf: u32,
    mass_ood: u32,
    skew_50ppm: u32,
) {
    with_sim(|sim| {
        sim.reset(queue_mode, budget_cblf != 0, mass_ood != 0, skew_50ppm != 0);
    });
    write_sim_snapshot();
}

#[unsafe(no_mangle)]
pub extern "C" fn sim_set_config(
    queue_mode: u32,
    budget_cblf: u32,
    mass_ood: u32,
    skew_50ppm: u32,
) {
    with_sim(|sim| {
        sim.set_config(queue_mode, budget_cblf != 0, mass_ood != 0, skew_50ppm != 0);
    });
    write_sim_snapshot();
}

#[unsafe(no_mangle)]
pub extern "C" fn sim_inject_stall(duration_ms: u32) {
    with_sim(|sim| sim.inject_stall(duration_ms));
    write_sim_snapshot();
}

#[unsafe(no_mangle)]
pub extern "C" fn sim_inject_gust(duration_ms: u32, force_n: f32) {
    with_sim(|sim| sim.inject_gust(duration_ms, force_n));
    write_sim_snapshot();
}

#[unsafe(no_mangle)]
pub extern "C" fn sim_set_motor0_fault(active: u32) {
    with_sim(|sim| sim.set_motor0_fault(active != 0));
    write_sim_snapshot();
}

#[unsafe(no_mangle)]
pub extern "C" fn sim_trigger_preset(preset_id: u32) {
    with_sim(|sim| sim.trigger_preset(preset_id));
    write_sim_snapshot();
}

#[unsafe(no_mangle)]
pub extern "C" fn sim_step(n_ticks: u32) {
    with_sim(|sim| sim.step_ticks(n_ticks));
    write_sim_snapshot();
}

#[unsafe(no_mangle)]
pub extern "C" fn sim_export_ci_case() {
    with_sim(|sim| {
        if let Ok(bytes) = serde_json::to_vec_pretty(&sim.export_ci_case()) {
            set_result(&bytes);
        }
    });
}

fn set_result(bytes: &[u8]) {
    LAST_RESULT.with(|cell| {
        let mut v = cell.borrow_mut();
        v.clear();
        v.extend_from_slice(bytes);
    });
}
