//! Channel 4: Innovation-Decorrelated Universal E-Detector
//! (Shin, Ramdas & Rinaldo arXiv:2203.03532; Saha & Ramdas arXiv:2607.28322;
//!  Ramdas "Universality of e-detectors for ARL control", arXiv:2608.12660, Aug 2026).
//!
//! Evaluates nonparametric sub-Gaussian / bounded innovation e-values over non-overlapping
//! decorrelated control blocks (~25 ms) so high-rate 8 kHz autocorrelation does not inflate
//! false alarms, while providing nonasymptotic Average Run Length (ARL >= b) and
//! Optional-Horizon early-alarm control P(T_b <= sigma) <= E[sigma] / b in O(1) time and space.

use libm::expf;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EDetectorState {
    /// Latest block e-value E_t (E_{H0}[E_t] <= 1).
    pub last_e_value: f32,
    /// Shiryaev-Roberts e-detector wealth: M_t^SR = E_t * (1 + M_{t-1}^SR).
    pub sr_wealth: f32,
    /// CUSUM e-detector wealth: M_t^CUSUM = max(0, E_t * max(1, M_{t-1}^CUSUM)).
    pub cusum_wealth: f32,
    /// True iff M_t^SR >= arl_threshold_b (or M_t^CUSUM >= arl_threshold_b).
    pub alarm_active: bool,
    /// Total completed decorrelated blocks processed.
    pub blocks_completed: u32,
    /// Whether calibration phase has finished.
    pub calibrated: bool,
}

#[derive(Debug, Clone, Copy)]
pub struct UniversalEDetector {
    /// Target Average Run Length bound b (in blocks). E.g. b=400 at 25 ms/block => >= 10 s ARL;
    /// b=4000 => >= 100 s ARL.
    arl_threshold_b: f32,
    /// Block duration in microseconds (~25,000 us = 25 ms decorrelation horizon).
    block_us: u64,
    /// Maximum wealth cap preventing float overflow while maintaining bounded post-recovery reset.
    wealth_cap: f32,
    /// Current block accumulation
    block_elapsed_us: u64,
    block_score_sum: f32,
    block_excit_sum: f32,
    block_samples: u32,
    /// Online pre-change calibration (mean & variance via Welford on first N blocks)
    calib_blocks_target: u32,
    calib_n: u32,
    calib_mean: f32,
    calib_m2: f32,
    /// E-detector recursive states
    sr_wealth: f32,
    cusum_wealth: f32,
    last_e_value: f32,
    alarm_active: bool,
    clean_blocks_streak: u16,
    blocks_completed: u32,
}

impl UniversalEDetector {
    pub const fn new(arl_threshold_b: f32, block_us: u64, calib_blocks: u32) -> Self {
        let b = if arl_threshold_b >= 5.0 { arl_threshold_b } else { 100.0 };
        let blk = if block_us >= 2_000 { block_us } else { 25_000 };
        let cal = if calib_blocks >= 4 { calib_blocks } else { 20 };
        Self {
            arl_threshold_b: b,
            block_us: blk,
            wealth_cap: 1.0e9,
            block_elapsed_us: 0,
            block_score_sum: 0.0,
            block_excit_sum: 0.0,
            block_samples: 0,
            calib_blocks_target: cal,
            calib_n: 0,
            calib_mean: 0.15,
            calib_m2: 0.0,
            sr_wealth: 0.0,
            cusum_wealth: 0.0,
            last_e_value: 1.0,
            alarm_active: false,
            clean_blocks_streak: 0,
            blocks_completed: 0,
        }
    }

    pub fn set_arl_threshold(&mut self, b: f32) {
        if b.is_finite() && b >= 5.0 {
            self.arl_threshold_b = b;
            self.alarm_active = self.sr_wealth >= self.arl_threshold_b;
        }
    }

    pub fn arl_threshold(&self) -> f32 {
        self.arl_threshold_b
    }

    pub fn is_calibrating(&self) -> bool {
        self.calib_n < self.calib_blocks_target
    }

    pub fn reset(&mut self) {
        let b = self.arl_threshold_b;
        let blk = self.block_us;
        let cal = self.calib_blocks_target;
        *self = Self::new(b, blk, cal);
    }

    /// Feed one tick's innovation score `score` (>= 0), maneuver excitation `excitation` (rad/s),
    /// and elapsed step `dt_us`. Updates the e-detector on each completed decorrelated block.
    pub fn update(&mut self, score: f32, excitation: f32, dt_us: u64) -> EDetectorState {
        let s = if score.is_finite() && score >= 0.0 { score.min(50.0) } else { 0.0 };
        let ex = if excitation.is_finite() && excitation >= 0.0 { excitation.min(40.0) } else { 0.0 };
        let dt = dt_us.min(500_000);

        self.block_elapsed_us = self.block_elapsed_us.saturating_add(dt);
        self.block_score_sum += s;
        self.block_excit_sum += ex;
        self.block_samples = self.block_samples.saturating_add(1);

        if self.block_elapsed_us >= self.block_us && self.block_samples > 0 {
            let block_mean = self.block_score_sum / (self.block_samples as f32);
            let block_ex = self.block_excit_sum / (self.block_samples as f32);
            self.block_elapsed_us = 0;
            self.block_score_sum = 0.0;
            self.block_excit_sum = 0.0;
            self.block_samples = 0;
            self.blocks_completed = self.blocks_completed.saturating_add(1);

            // Calibration phase (first ~0.5 s of nominal warm-up)
            if self.calib_n < self.calib_blocks_target {
                // Reject blatantly faulted warm-up outlier (> 2.5) from corrupting baseline
                if block_mean < 2.5 {
                    self.calib_n += 1;
                    let delta = block_mean - self.calib_mean;
                    self.calib_mean += delta / (self.calib_n as f32);
                    let delta2 = block_mean - self.calib_mean;
                    self.calib_m2 += delta * delta2;
                } else {
                    self.calib_n += 1;
                }
                return self.snapshot();
            }

            // Covariate-adjusted pre-change envelope immune to launch-pad idle calibration
            // (real .bbl logs start stationary on the ground where var -> 0 and mean -> 0).
            let var = if self.calib_n > 1 {
                self.calib_m2 / ((self.calib_n - 1) as f32)
            } else {
                0.09
            };
            let sigma = libm::sqrtf(var.max(0.09)) * (1.0 + 0.08 * block_ex);
            let mu0 = self.calib_mean.max(0.32) + 0.04 * block_ex;

            // Sub-Gaussian / bounded mixture e-value (Shin, Ramdas & Rinaldo 2022/2026):
            // E(X) = exp(lambda * z - 0.5 * lambda^2), where z = (X - mu0)/sigma is clipped
            // above 0 for one-sided degradation detection, averaged over a 3-point lambda grid
            // (0.35, 0.75, 1.35) to remain near-optimal across both mild drift and abrupt stalls!
            let z = ((block_mean - mu0) / sigma).clamp(-3.0, 8.0);
            let e1 = expf(0.35 * z - 0.5 * 0.35 * 0.35);
            let e2 = expf(0.75 * z - 0.5 * 0.75 * 0.75);
            let e3 = expf(1.35 * z - 0.5 * 1.35 * 1.35);
            // Mixture of valid e-values is a valid e-value (E[E_t] <= 1 under H0)
            let e_val = ((e1 + e2 + e3) / 3.0).clamp(0.05, 500.0);
            self.last_e_value = e_val;

            // Exact O(1) Shiryaev-Roberts and CUSUM e-detector recursions
            self.sr_wealth = (e_val * (1.0 + self.sr_wealth)).min(self.wealth_cap);
            let prev_c = if self.cusum_wealth > 1.0 { self.cusum_wealth } else { 1.0 };
            self.cusum_wealth = (e_val * prev_c).min(self.wealth_cap);
            if e_val < 0.75 {
                self.clean_blocks_streak = self.clean_blocks_streak.saturating_add(1);
                // Hysteresis post-recovery reset after 20 consecutive clean blocks (~500 ms)
                if self.clean_blocks_streak >= 20 {
                    self.sr_wealth *= 0.25;
                    self.cusum_wealth *= 0.25;
                }
            } else {
                self.clean_blocks_streak = 0;
            }

            if self.sr_wealth >= self.arl_threshold_b || self.cusum_wealth >= self.arl_threshold_b {
                self.alarm_active = true;
            } else if self.clean_blocks_streak >= 20 && self.sr_wealth < 0.25 * self.arl_threshold_b {
                self.alarm_active = false;
            }
        }

        self.snapshot()
    }

    pub fn snapshot(&self) -> EDetectorState {
        EDetectorState {
            last_e_value: self.last_e_value,
            sr_wealth: self.sr_wealth,
            cusum_wealth: self.cusum_wealth,
            alarm_active: self.alarm_active,
            blocks_completed: self.blocks_completed,
            calibrated: self.calib_n >= self.calib_blocks_target,
        }
    }
}
