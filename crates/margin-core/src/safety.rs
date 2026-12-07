//! 3-Way Root-Cause Classifier + Threshold-Switched Delay-Compensated Safety Filter
//! (Mikołajczyk et al. arXiv:2611.27540 + Budget-CBLF, Liu & Wang arXiv:2612.00945).

use crate::edetector::EDetectorState;
use crate::phase::PhaseMetrics;
use crate::timing::TimingMetrics;
use crate::warp_int8::WarpMetrics;
use libm::expf;

/// Deterministic 3-way root-cause fault classification.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[repr(u8)]
pub enum RootCause {
    Nominal = 0,
    NominalDynamic = 1,
    TimingStaleDrift = 2,
    ActuatorPlantFault = 3,
    CompoundTimingDisturbance = 4,
    InvalidSensorInput = 5,
}

impl RootCause {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Nominal => "NOMINAL",
            Self::NominalDynamic => "NOMINAL_DYNAMIC",
            Self::TimingStaleDrift => "TIMING_STALE_DRIFT",
            Self::ActuatorPlantFault => "ACTUATOR_PLANT_FAULT",
            Self::CompoundTimingDisturbance => "COMPOUND_TIMING_DISTURBANCE",
            Self::InvalidSensorInput => "INVALID_SENSOR_INPUT",
        }
    }
}

/// Switched safety filter parameters (synthesized via Elodin Foundry, dormant when nominal).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SwitchedFilterParams {
    /// Exponential proportional attenuation rate vs observation age (1/s).
    pub beta_decay: f32,
    /// Damping multiplier scale under staleness.
    pub kd_scale: f32,
    /// Causal velocity lead factor.
    pub alpha_lead: f32,
    /// Maximum allowed lateral tilt angle (rad) under Budget-CBLF vertical-lift energy guard.
    pub max_tilt_rad: f32,
}

impl Default for SwitchedFilterParams {
    fn default() -> Self {
        Self {
            beta_decay: 2.2,
            kd_scale: 3.60,
            alpha_lead: 0.95,
            max_tilt_rad: 0.48, // ~27.5 deg vertical-lift safe cap
        }
    }
}

/// Output of the threshold-switched safety filter.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SafetyFilterOutput {
    /// True iff the filter actively modified the nominal command (strictly false in nominal flight).
    pub engaged: bool,
    /// Safe lateral acceleration command [ax, ay] (m/s^2).
    pub accel_xy: [f32; 2],
    /// Vertical lift margin ratio remaining after tilt allocation (1.0 = level).
    pub lift_margin: f32,
}

/// Classify root cause cleanly from the three orthogonal physical channels + Ramdas E-Detector.
pub fn classify_root_cause(
    input_valid: bool,
    timing: &TimingMetrics,
    phase: &PhaseMetrics,
    warp: &WarpMetrics,
    edet: &EDetectorState,
) -> RootCause {
    if !input_valid {
        return RootCause::InvalidSensorInput;
    }
    if !edet.alarm_active {
        if phase.excitation_rad_s > 3.5 {
            return RootCause::NominalDynamic;
        }
        return RootCause::Nominal;
    }

    let timing_active = timing.timing_score >= 0.75 || timing.aoi_ms >= 25.0 || phase.phase_score >= 0.75;
    let plant_active = warp.plant_score >= 0.90;

    match (timing_active, plant_active) {
        (true, true) => RootCause::CompoundTimingDisturbance,
        (true, false) => RootCause::TimingStaleDrift,
        (false, true) => RootCause::ActuatorPlantFault,
        (false, false) => {
            // Tie-break by largest normalized channel score
            if warp.plant_score > timing.timing_score && warp.plant_score > phase.phase_score {
                RootCause::ActuatorPlantFault
            } else {
                RootCause::TimingStaleDrift
            }
        }
    }
}

/// Threshold-switched Budget-CBLF + age-compensated guidance filter.
/// Strictly returns the unmodified `nominal_accel_xy` whenever `!engage` (0.0 nominal regression).
pub fn apply_switched_safety_filter(
    params: &SwitchedFilterParams,
    engage: bool,
    age_ms: f32,
    nominal_accel_xy: [f32; 2],
    vel_xy: [f32; 2],
    gravity_mps2: f32,
) -> SafetyFilterOutput {
    if !engage {
        return SafetyFilterOutput {
            engaged: false,
            accel_xy: nominal_accel_xy,
            lift_margin: 1.0,
        };
    }

    let age_s = (age_ms * 1e-3).clamp(0.0, 2.0);
    let atten = expf(-params.beta_decay * age_s).clamp(0.25, 1.0);
    // Preserve forward cruise axis while applying delay-compensated cross-track lead + velocity
    // damping (`vel_xy[1] * age_s` compensates stale-frame drift without breaking FIFO ordering)
    let mut ax = nominal_accel_xy[0];
    let lead_comp = params.alpha_lead * 6.0 * (vel_xy[1] * age_s);
    let mut ay = nominal_accel_xy[1] * atten - params.kd_scale * vel_xy[1] - lead_comp;

    // Closed-form scalar Budget-CBLF energy guard: bound horizontal acceleration so total tilt
    // stays within `max_tilt_rad`, prioritizing lateral corridor safety over forward cruise
    let g = gravity_mps2.max(1.0);
    let a_max = g * libm::tanf(params.max_tilt_rad.clamp(0.1, 0.75));
    if ay.abs() > a_max {
        ay = if ay > 0.0 { a_max } else { -a_max };
    }
    let ax_rem = libm::sqrtf((a_max * a_max - ay * ay).max(0.0));
    if ax.abs() > ax_rem {
        ax = if ax > 0.0 { ax_rem } else { -ax_rem };
    }
    let final_mag = libm::sqrtf(ax * ax + ay * ay);
    let lift_margin = g / libm::sqrtf(g * g + final_mag * final_mag);

    SafetyFilterOutput {
        engaged: true,
        accel_xy: [ax, ay],
        lift_margin,
    }
}
