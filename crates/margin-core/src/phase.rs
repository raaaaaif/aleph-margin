//! Channel 2: Two-layer closed-loop phase and transport-delay monitor.
//!
//! 1. Inner Loop (Betaflight ACRO / ANGLE rate loop):
//!    Uses PID gains (read directly from Betaflight .bbl header or configured for SITL/Aleph)
//!    to form the expected fresh PD+F control law `tau_fresh = Kp*(sp - gyro) - Kd*d(gyro)/dt + Kf*d(sp)/dt`.
//!    Comparing actual applied control torque against `tau_fresh` eliminates false positives from
//!    healthy D-term braking and Feedforward phase lead during crisp FPV stick stops, while directly
//!    exposing scheduler/filter/stale-data lag via `dSNR_inner` and causal cross-correlation lag `tau_eff_ms`.
//!
//! 2. Outer Loop (Autonomy guidance in Betaflight SITL & Aleph):
//!    Tracks Willsey-adapted directional SNR (`dSNR_outer`) between commanded lateral acceleration
//!    and ideal stabilizing direction (preserving direct compatibility with Margin v1-v4).

use libm::sqrtf;

/// Causal lag search horizon (samples at decimated phase rate ~200 Hz => 32 lags = 160 ms).
pub const LAG_BINS: usize = 32;
/// Power-of-two ring buffer length so every index uses single-cycle bitmasking (zero bounds panics).
pub const PHASE_WIN: usize = 64;
const PHASE_MASK: usize = PHASE_WIN - 1;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PidGains {
    pub kp: [f32; 3],
    pub kd: [f32; 3],
    pub kf: [f32; 3],
}

impl Default for PidGains {
    fn default() -> Self {
        // Scaled Betaflight 4.5+ default 5" quad nominal gains (mapped to normalized torque units)
        Self {
            kp: [0.0045, 0.0047, 0.0045],
            kd: [0.00018, 0.00020, 0.00000],
            kf: [0.00035, 0.00038, 0.00025],
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PhaseMetrics {
    /// Fresh-law inner-loop directional SNR (higher is healthier; collapses under stale phase lag).
    pub dsnr_inner: f32,
    /// Fraction of active-excitation ticks in window where applied torque opposes fresh PD+F law.
    pub rev_frac_inner: f32,
    /// Causal cross-correlation transport delay estimate between fresh PD+F command and applied torque (ms).
    pub est_lag_ms: f32,
    /// Outer-loop guidance directional SNR when outer guidance vectors are present (NaN-free, default 2.0).
    pub dsnr_outer: f32,
    /// Maneuver excitation magnitude (rad/s) used for covariate-aware thresholding.
    pub excitation_rad_s: f32,
    /// Dimensionless phase-lag anomaly score (0.0 nominal, >1.0 degraded).
    pub phase_score: f32,
}

#[derive(Debug, Clone, Copy)]
pub struct PhaseMonitor {
    gains: PidGains,
    nominal_dt_s: f32,
    decim_factor: u16,
    decim_counter: u16,
    prev_gyro: [f32; 3],
    prev_setpoint: [f32; 3],
    d_gyro_lpf: [f32; 3],
    d_sp_lpf: [f32; 3],
    trim_torque_ema: [f32; 3],
    has_prev: bool,
    // Ring buffers at decimated (~200 Hz) rate for causal lag & rolling dSNR
    fresh_buf: [[f32; 3]; PHASE_WIN],
    applied_buf: [[f32; 3]; PHASE_WIN],
    outer_cmd_buf: [[f32; 2]; PHASE_WIN],
    outer_ideal_buf: [[f32; 2]; PHASE_WIN],
    has_outer: bool,
    buf_idx: usize,
    buf_filled: usize,
    last_metrics: PhaseMetrics,
}

impl PhaseMonitor {
    pub const fn new(gains: PidGains, sample_hz: f32) -> Self {
        let hz = if sample_hz > 10.0 { sample_hz } else { 500.0 };
        // Decimate phase cross-correlation buffer cleanly to ~200 Hz (5 ms/bin, 160 ms max lag)
        let decim = if hz > 250.0 {
            let d = (hz / 200.0) as u16;
            if d < 1 { 1 } else { d }
        } else {
            1
        };
        Self {
            gains,
            nominal_dt_s: 1.0 / hz,
            decim_factor: decim,
            decim_counter: 0,
            prev_gyro: [0.0; 3],
            prev_setpoint: [0.0; 3],
            d_gyro_lpf: [0.0; 3],
            d_sp_lpf: [0.0; 3],
            trim_torque_ema: [0.0; 3],
            has_prev: false,
            fresh_buf: [[0.0; 3]; PHASE_WIN],
            applied_buf: [[0.0; 3]; PHASE_WIN],
            outer_cmd_buf: [[0.0; 2]; PHASE_WIN],
            outer_ideal_buf: [[0.0; 2]; PHASE_WIN],
            has_outer: false,
            buf_idx: 0,
            buf_filled: 0,
            last_metrics: PhaseMetrics {
                dsnr_inner: 2.0,
                rev_frac_inner: 0.0,
                est_lag_ms: 0.0,
                dsnr_outer: 2.0,
                excitation_rad_s: 0.0,
                phase_score: 0.0,
            },
        }
    }

    pub fn set_gains(&mut self, gains: PidGains) {
        self.gains = gains;
    }

    pub fn reset(&mut self) {
        self.decim_counter = 0;
        self.prev_gyro = [0.0; 3];
        self.prev_setpoint = [0.0; 3];
        self.d_gyro_lpf = [0.0; 3];
        self.d_sp_lpf = [0.0; 3];
        self.trim_torque_ema = [0.0; 3];
        self.has_prev = false;
        for v in &mut self.fresh_buf {
            *v = [0.0; 3];
        }
        for v in &mut self.applied_buf {
            *v = [0.0; 3];
        }
        for v in &mut self.outer_cmd_buf {
            *v = [0.0; 2];
        }
        for v in &mut self.outer_ideal_buf {
            *v = [0.0; 2];
        }
        self.has_outer = false;
        self.buf_idx = 0;
        self.buf_filled = 0;
        self.last_metrics = PhaseMetrics {
            dsnr_inner: 2.0,
            rev_frac_inner: 0.0,
            est_lag_ms: 0.0,
            dsnr_outer: 2.0,
            excitation_rad_s: 0.0,
            phase_score: 0.0,
        };
    }

    pub fn reconfigure(&mut self, gains: PidGains, sample_hz: f32) {
        let hz = if sample_hz > 10.0 { sample_hz } else { 500.0 };
        let decim = if hz > 250.0 {
            let d = (hz / 200.0) as u16;
            if d < 1 { 1 } else { d }
        } else {
            1
        };
        self.gains = gains;
        self.nominal_dt_s = 1.0 / hz;
        self.decim_factor = decim;
        self.reset();
    }

    /// Update with current `dt_s`, body `gyro` (rad/s), `setpoint` (rad/s), applied control torque
    /// `applied_torque` (roll, pitch, yaw), and optional outer guidance `(u_applied, u_ideal)`.
    pub fn update(
        &mut self,
        dt_s: f32,
        gyro: [f32; 3],
        setpoint: [f32; 3],
        applied_torque: [f32; 3],
        outer_pair: Option<([f32; 2], [f32; 2])>,
    ) -> PhaseMetrics {
        let dt = if dt_s.is_finite() && dt_s > 1e-5 && dt_s < 0.5 {
            dt_s
        } else {
            self.nominal_dt_s
        };

        // Low-pass filtered derivatives (cutoff ~45 Hz) to match real Betaflight D-term LPF
        let alpha_d = (dt / (dt + 0.0035)).clamp(0.01, 0.85);
        // Slow trim EMA (~1.5 s) removes steady I-term aerodynamic/CG offset so trim never looks anti-phase
        let alpha_trim = (dt / (dt + 1.5)).clamp(1e-4, 0.05);

        let mut fresh = [0.0_f32; 3];
        let mut applied_ac = [0.0_f32; 3];

        if self.has_prev {
            for i in 0..3 {
                let dg = (gyro[i] - self.prev_gyro[i]) / dt;
                let dsp = (setpoint[i] - self.prev_setpoint[i]) / dt;
                self.d_gyro_lpf[i] += alpha_d * (dg - self.d_gyro_lpf[i]);
                self.d_sp_lpf[i] += alpha_d * (dsp - self.d_sp_lpf[i]);
                self.trim_torque_ema[i] += alpha_trim * (applied_torque[i] - self.trim_torque_ema[i]);

                let err = setpoint[i] - gyro[i];
                fresh[i] = self.gains.kp[i] * err
                    - self.gains.kd[i] * self.d_gyro_lpf[i]
                    + self.gains.kf[i] * self.d_sp_lpf[i];
                applied_ac[i] = applied_torque[i] - self.trim_torque_ema[i];
            }
        } else {
            self.trim_torque_ema = applied_torque;
            self.has_prev = true;
        }
        self.prev_gyro = gyro;
        self.prev_setpoint = setpoint;

        self.decim_counter += 1;
        if self.decim_counter < self.decim_factor {
            return self.last_metrics;
        }
        self.decim_counter = 0;

        let widx = self.buf_idx & PHASE_MASK;
        self.fresh_buf[widx] = fresh;
        self.applied_buf[widx] = applied_ac;
        if let Some((u_app, u_id)) = outer_pair {
            self.outer_cmd_buf[widx] = u_app;
            self.outer_ideal_buf[widx] = u_id;
            self.has_outer = true;
        }
        self.buf_idx = (widx + 1) & PHASE_MASK;
        if self.buf_filled < PHASE_WIN {
            self.buf_filled += 1;
        }

        let excitation = sqrtf(
            setpoint[0] * setpoint[0] + setpoint[1] * setpoint[1] + setpoint[2] * setpoint[2]
                + 0.25 * (gyro[0] * gyro[0] + gyro[1] * gyro[1] + gyro[2] * gyro[2]),
        );

        let filled = self.buf_filled.min(PHASE_WIN);
        if filled < 16 {
            self.last_metrics.excitation_rad_s = excitation;
            return self.last_metrics;
        }

        // Compute fresh-law inner directional SNR + anti-phase fraction
        let mut sig_sum = 0.0_f32;
        let mut err_sum = 0.0_f32;
        let mut active_cnt = 0_u32;
        let mut rev_cnt = 0_u32;

        for k in 0..filled {
            let slot = k & PHASE_MASK;
            let f = self.fresh_buf[slot];
            let a = self.applied_buf[slot];
            let fn2 = f[0] * f[0] + f[1] * f[1] + f[2] * f[2];
            let an2 = a[0] * a[0] + a[1] * a[1] + a[2] * a[2];
            // Gate strictly above BMI270 gyro noise floor so calm hover/cruise never triggers noise lag
            if fn2 > 4.0e-4 && an2 > 4.0e-4 {
                let fn_norm = sqrtf(fn2);
                let u = [f[0] / fn_norm, f[1] / fn_norm, f[2] / fn_norm];
                let proj = u[0] * a[0] + u[1] * a[1] + u[2] * a[2];
                active_cnt += 1;
                if proj < 0.0 {
                    rev_cnt += 1;
                    // Entire vector is anti-phase error
                    err_sum += sqrtf(an2);
                } else {
                    sig_sum += proj;
                    let ox = a[0] - proj * u[0];
                    let oy = a[1] - proj * u[1];
                    let oz = a[2] - proj * u[2];
                    err_sum += sqrtf(ox * ox + oy * oy + oz * oz);
                }
            }
        }

        let dsnr_inner = if active_cnt >= 8 {
            (sig_sum / (err_sum + 1e-4)).min(10.0)
        } else {
            2.0
        };
        let rev_frac_inner = if active_cnt >= 8 {
            (rev_cnt as f32) / (active_cnt as f32)
        } else {
            0.0
        };

        // Causal cross-correlation transport delay estimate:
        // Find lag L >= 0 maximizing sum_t dot(fresh(t - L), applied(t))
        let max_lag = LAG_BINS.min(filled / 2);
        let mut best_lag = 0usize;
        let mut best_corr = -1e30_f32;
        let mut zero_corr = 0.0_f32;
        let mut norm_f = 0.0_f32;
        let mut norm_a = 0.0_f32;

        for lag in 0..max_lag {
            let mut dot = 0.0_f32;
            let count = filled.saturating_sub(lag).max(1);
            for j in 0..count {
                let idx_a = self.buf_idx.wrapping_sub(1 + j) & PHASE_MASK;
                let idx_f = self.buf_idx.wrapping_sub(1 + j + lag) & PHASE_MASK;
                let f = self.fresh_buf[idx_f];
                let a = self.applied_buf[idx_a];
                dot += f[0] * a[0] + f[1] * a[1] + f[2] * a[2];
                if lag == 0 {
                    norm_f += f[0] * f[0] + f[1] * f[1] + f[2] * f[2];
                    norm_a += a[0] * a[0] + a[1] * a[1] + a[2] * a[2];
                }
            }
            let mean_dot = dot / (count as f32);
            if lag == 0 {
                zero_corr = mean_dot;
            }
            if mean_dot > best_corr {
                best_corr = mean_dot;
                best_lag = lag;
            }
        }

        let bin_ms = self.nominal_dt_s * (self.decim_factor as f32) * 1000.0;
        let corr_denom = sqrtf(norm_f * norm_a) / (filled as f32) + 1e-6;
        // Only report nonzero transport lag if active signal exists and delayed correlation beats lag-0 cleanly
        let est_lag_ms = if active_cnt >= 8 && best_lag > 0 && (best_corr - zero_corr) / corr_denom > 0.18 {
            (best_lag as f32) * bin_ms
        } else {
            0.0
        };

        // Optional outer-loop guidance dSNR (for SITL / Aleph corridor & gate guidance)
        let dsnr_outer = if self.has_outer {
            let mut osig = 0.0_f32;
            let mut oerr = 0.0_f32;
            let mut ocnt = 0_u32;
            for k in 0..filled {
                let slot = k & PHASE_MASK;
                let id = self.outer_ideal_buf[slot];
                let ap = self.outer_cmd_buf[slot];
                let in2 = id[0] * id[0] + id[1] * id[1];
                let an2 = ap[0] * ap[0] + ap[1] * ap[1];
                if in2 > 1e-5 && an2 > 1e-5 {
                    let in_norm = sqrtf(in2);
                    let u = [id[0] / in_norm, id[1] / in_norm];
                    let proj = u[0] * ap[0] + u[1] * ap[1];
                    ocnt += 1;
                    if proj < 0.0 {
                        oerr += sqrtf(an2);
                    } else {
                        osig += proj;
                        let ox = ap[0] - proj * u[0];
                        let oy = ap[1] - proj * u[1];
                        oerr += sqrtf(ox * ox + oy * oy);
                    }
                }
            }
            if ocnt >= 4 { (osig / (oerr + 1e-4)).min(10.0) } else { 2.0 }
        } else {
            2.0
        };

        // Combined dimensionless phase anomaly score (0 nominal, >= 1.0 strong phase reversal / lag)
        let inner_drop = (0.90 - dsnr_inner).max(0.0) / 0.55;
        let outer_drop = if self.has_outer { (0.85 - dsnr_outer).max(0.0) / 0.50 } else { 0.0 };
        let lag_term = (est_lag_ms - 12.0).max(0.0) / 30.0;
        let rev_term = (rev_frac_inner - 0.30).max(0.0) / 0.35;
        let phase_score = inner_drop + outer_drop + lag_term + rev_term;

        self.last_metrics = PhaseMetrics {
            dsnr_inner,
            rev_frac_inner,
            est_lag_ms,
            dsnr_outer,
            excitation_rad_s: excitation,
            phase_score,
        };
        self.last_metrics
    }
}
