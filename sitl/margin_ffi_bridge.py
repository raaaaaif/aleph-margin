"""Thin ctypes bridge to the compiled Rust `margin-core` (`libmargin_ffi.dylib/.so`).

Ensures the Betaflight SITL harness executes the exact same zero-allocation Rust
detector and threshold-switched Budget-CBLF safety filter compiled for Cortex-M7,
Aleph Orin NX aarch64, and wasm32.
"""

from __future__ import annotations

import ctypes
import platform
from dataclasses import dataclass
from pathlib import Path

ROOT_CAUSE_NAMES = {
    0: "NOMINAL",
    1: "NOMINAL_DYNAMIC",
    2: "TIMING_STALE_DRIFT",
    3: "ACTUATOR_PLANT_FAULT",
    4: "COMPOUND_TIMING_DISTURBANCE",
    5: "INVALID_SENSOR_INPUT",
}


class FfiStepOutput(ctypes.Structure):
    _fields_ = [
        ("aoi_ms", ctypes.c_float),
        ("aoi_excess_ms_s", ctypes.c_float),
        ("dt_us", ctypes.c_float),
        ("dt_ratio", ctypes.c_float),
        ("window_overruns_m", ctypes.c_uint32),
        ("dsnr_inner", ctypes.c_float),
        ("dsnr_outer", ctypes.c_float),
        ("est_lag_ms", ctypes.c_float),
        ("plant_resid_rad_s2", ctypes.c_float),
        ("plant_score", ctypes.c_float),
        ("timing_score", ctypes.c_float),
        ("phase_score", ctypes.c_float),
        ("combined_score", ctypes.c_float),
        ("sr_wealth", ctypes.c_float),
        ("cusum_wealth", ctypes.c_float),
        ("last_e_value", ctypes.c_float),
        ("alarm_active", ctypes.c_uint32),
        ("root_cause", ctypes.c_uint32),
        ("safety_filter_trigger", ctypes.c_uint32),
        ("trace_hash", ctypes.c_uint64),
    ]


class FfiSafetyOut(ctypes.Structure):
    _fields_ = [
        ("engaged", ctypes.c_uint32),
        ("ax", ctypes.c_float),
        ("ay", ctypes.c_float),
        ("lift_margin", ctypes.c_float),
    ]


@dataclass(slots=True)
class StepResult:
    aoi_ms: float
    aoi_excess_ms_s: float
    dt_us: float
    dt_ratio: float
    window_overruns_m: int
    dsnr_inner: float
    dsnr_outer: float
    est_lag_ms: float
    plant_resid_rad_s2: float
    plant_score: float
    timing_score: float
    phase_score: float
    combined_score: float
    sr_wealth: float
    cusum_wealth: float
    last_e_value: float
    alarm_active: bool
    root_cause_id: int
    root_cause: str
    safety_filter_trigger: bool
    trace_hash: int


def _load_lib() -> ctypes.CDLL:
    repo_root = Path(__file__).resolve().parents[1]
    ext = "dylib" if platform.system() == "Darwin" else "so"
    lib_path = repo_root / "target" / "release" / f"libmargin_ffi.{ext}"
    if not lib_path.is_file():
        raise FileNotFoundError(
            f"Compiled Rust margin-ffi library not found at {lib_path}. "
            "Run: cargo build -p margin-ffi --release"
        )
    lib = ctypes.CDLL(str(lib_path))
    lib.margin_guard_new.argtypes = [
        ctypes.c_float,
        ctypes.c_float,
        ctypes.c_float,
        ctypes.c_uint64,
        ctypes.c_uint32,
        ctypes.c_uint32,
        ctypes.c_uint32,
        ctypes.c_uint32,
    ]
    lib.margin_guard_new.restype = ctypes.c_void_p
    lib.margin_guard_free.argtypes = [ctypes.c_void_p]
    lib.margin_guard_free.restype = None
    lib.margin_guard_step.argtypes = [
        ctypes.c_void_p,
        ctypes.c_uint64,
        ctypes.c_uint32,
        ctypes.c_uint64,
        ctypes.c_float,
        ctypes.c_float,
        ctypes.c_float,
        ctypes.c_float,
        ctypes.c_float,
        ctypes.c_float,
        ctypes.c_float,
        ctypes.c_float,
        ctypes.c_float,
        ctypes.c_float,
        ctypes.c_uint32,
        ctypes.c_float,
        ctypes.c_float,
        ctypes.c_float,
        ctypes.c_float,
        ctypes.POINTER(FfiStepOutput),
    ]
    lib.margin_guard_step.restype = None
    lib.margin_switched_filter.argtypes = [
        ctypes.c_uint32,
        ctypes.c_float,
        ctypes.c_float,
        ctypes.c_float,
        ctypes.c_float,
        ctypes.c_float,
        ctypes.c_float,
        ctypes.c_float,
        ctypes.c_float,
        ctypes.c_float,
        ctypes.POINTER(FfiSafetyOut),
    ]
    lib.margin_switched_filter.restype = None
    return lib


_LIB: ctypes.CDLL | None = None


def get_lib() -> ctypes.CDLL:
    global _LIB
    if _LIB is None:
        _LIB = _load_lib()
    return _LIB


class RustMarginGuard:
    """RAII wrapper around compiled Rust `margin_core::MarginGuard`."""

    def __init__(
        self,
        sample_hz: float = 100.0,
        nominal_aoi_ms: float = 10.0,
        arl_threshold_b: float = 120.0,
        block_us: int = 25_000,
        calib_blocks: int = 20,
        enable_ch1: bool = True,
        enable_ch2: bool = True,
        enable_ch3: bool = True,
    ) -> None:
        self._lib = get_lib()
        self._ptr = self._lib.margin_guard_new(
            float(sample_hz),
            float(nominal_aoi_ms),
            float(arl_threshold_b),
            int(block_us),
            int(calib_blocks),
            1 if enable_ch1 else 0,
            1 if enable_ch2 else 0,
            1 if enable_ch3 else 0,
        )
        self._out = FfiStepOutput()

    def close(self) -> None:
        if getattr(self, "_ptr", None):
            self._lib.margin_guard_free(self._ptr)
            self._ptr = None

    def __del__(self) -> None:
        self.close()

    def step(
        self,
        time_us: int,
        gyro_rad_s: tuple[float, float, float],
        setpoint_rad_s: tuple[float, float, float],
        motors_norm: tuple[float, float, float, float],
        capture_time_us: int | None = None,
        outer_pair: tuple[tuple[float, float], tuple[float, float]] | None = None,
    ) -> StepResult:
        has_cap = 1 if capture_time_us is not None else 0
        cap_us = int(capture_time_us) if capture_time_us is not None else 0
        has_out = 1 if outer_pair is not None else 0
        oax, oay = outer_pair[0] if outer_pair is not None else (0.0, 0.0)
        oix, oiy = outer_pair[1] if outer_pair is not None else (0.0, 0.0)

        self._lib.margin_guard_step(
            self._ptr,
            int(time_us),
            has_cap,
            cap_us,
            float(gyro_rad_s[0]),
            float(gyro_rad_s[1]),
            float(gyro_rad_s[2]),
            float(setpoint_rad_s[0]),
            float(setpoint_rad_s[1]),
            float(setpoint_rad_s[2]),
            float(motors_norm[0]),
            float(motors_norm[1]),
            float(motors_norm[2]),
            float(motors_norm[3]),
            has_out,
            float(oax),
            float(oay),
            float(oix),
            float(oiy),
            ctypes.byref(self._out),
        )
        o = self._out
        rc_id = int(o.root_cause)
        return StepResult(
            aoi_ms=float(o.aoi_ms),
            aoi_excess_ms_s=float(o.aoi_excess_ms_s),
            dt_us=float(o.dt_us),
            dt_ratio=float(o.dt_ratio),
            window_overruns_m=int(o.window_overruns_m),
            dsnr_inner=float(o.dsnr_inner),
            dsnr_outer=float(o.dsnr_outer),
            est_lag_ms=float(o.est_lag_ms),
            plant_resid_rad_s2=float(o.plant_resid_rad_s2),
            plant_score=float(o.plant_score),
            timing_score=float(o.timing_score),
            phase_score=float(o.phase_score),
            combined_score=float(o.combined_score),
            sr_wealth=float(o.sr_wealth),
            cusum_wealth=float(o.cusum_wealth),
            last_e_value=float(o.last_e_value),
            alarm_active=bool(o.alarm_active),
            root_cause_id=rc_id,
            root_cause=ROOT_CAUSE_NAMES.get(rc_id, "UNKNOWN"),
            safety_filter_trigger=bool(o.safety_filter_trigger),
            trace_hash=int(o.trace_hash),
        )


def apply_rust_switched_filter(
    trigger: bool,
    aoi_ms: float,
    nom_ax: float,
    nom_ay: float,
    vx: float,
    vy: float,
    beta_decay: float = 9.5,
    kd_scale: float = 1.80,
    alpha_lead: float = 0.28,
    max_tilt_rad: float = 0.48,
) -> tuple[bool, float, float, float]:
    lib = get_lib()
    out = FfiSafetyOut()
    lib.margin_switched_filter(
        1 if trigger else 0,
        float(aoi_ms),
        float(nom_ax),
        float(nom_ay),
        float(vx),
        float(vy),
        float(beta_decay),
        float(kd_scale),
        float(alpha_lead),
        float(max_tilt_rad),
        ctypes.byref(out),
    )
    return bool(out.engaged), float(out.ax), float(out.ay), float(out.lift_margin)
