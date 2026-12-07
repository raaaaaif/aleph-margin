//! Bare-metal ARM Cortex-M7 (`thumbv7em-none-eabihf`, Aleph STM32H747) Tier-0 Simplex Guardian
//! static footprint & ABI verification harness. Zero `std`, zero `alloc`, zero panics.

#![no_std]
#![deny(clippy::unwrap_used)]
#![deny(clippy::expect_used)]

use core::mem::MaybeUninit;
use core::panic::PanicInfo;
use margin_core::safety::RootCause;
use margin_core::{GuardConfig, GuardOutput, MarginGuard, SampleInput};

#[panic_handler]
fn m7_panic_halt(_info: &PanicInfo) -> ! {
    loop {
        core::hint::spin_loop();
    }
}

/// Static DTCM-resident guard instance (zero heap allocation, exact static `.bss` size).
static mut GUARD_STORAGE: MaybeUninit<MarginGuard> = MaybeUninit::uninit();
static mut GUARD_INIT: bool = false;

#[inline(never)]
#[unsafe(no_mangle)]
pub extern "C" fn aleph_m7_guard_init(sample_hz: f32, arl_b: f32) {
    let mut cfg = GuardConfig::default();
    cfg.sample_hz = sample_hz;
    cfg.arl_threshold_b = arl_b;
    unsafe {
        let slot = &mut *core::ptr::addr_of_mut!(GUARD_STORAGE);
        MarginGuard::init_in_place(slot, cfg);
        *core::ptr::addr_of_mut!(GUARD_INIT) = true;
    }
}

/// Deterministic C-ABI entrypoint callable directly from STM32H747 `sensor-fw` superloop.
/// Returns packed status byte (RootCause as u8) and writes `sr_wealth` and `aoi_ms` out.
#[unsafe(no_mangle)]
pub extern "C" fn aleph_m7_guard_step(
    time_us: u64,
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
    out_sr_wealth: *mut f32,
    out_aoi_ms: *mut f32,
) -> u8 {
    unsafe {
        if !*core::ptr::addr_of!(GUARD_INIT) {
            aleph_m7_guard_init(800.0, 120.0);
        }
        let guard = (*core::ptr::addr_of_mut!(GUARD_STORAGE)).assume_init_mut();
        let out: GuardOutput = guard.step(SampleInput {
            time_us,
            capture_time_us: Some(capture_time_us),
            gyro_rad_s: [gx, gy, gz],
            setpoint_rad_s: [sx, sy, sz],
            motors_norm: [m0, m1, m2, m3],
            applied_torque_nm: None,
            applied_pid_sum: None,
            outer_guidance_xy: None,
            emc_mhz: None,
            gpu_load_pct: None,
        });
        if !out_sr_wealth.is_null() {
            *out_sr_wealth = out.edet.sr_wealth;
        }
        if !out_aoi_ms.is_null() {
            *out_aoi_ms = out.timing.aoi_ms;
        }
        out.root_cause as u8
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn aleph_m7_guard_trace_hash() -> u64 {
    unsafe {
        if !*core::ptr::addr_of!(GUARD_INIT) {
            return 0;
        }
        let guard = (*core::ptr::addr_of!(GUARD_STORAGE)).assume_init_ref();
        guard.trace_hash()
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn aleph_m7_guard_struct_bytes() -> u32 {
    core::mem::size_of::<MarginGuard>() as u32
}

#[unsafe(no_mangle)]
pub extern "C" fn aleph_m7_root_cause_timing() -> u8 {
    RootCause::TimingStaleDrift as u8
}
