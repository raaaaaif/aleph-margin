//! Channel 1: Loop-period jitter, weakly-hard (m, k) consecutive deadline-miss tracking,
//! cumulative Age-of-Information (AoI) excess, and Jetson Orin EMC memory-clock pressure.

use crate::clock::{ClockEstimate, ClockSkewFilter};

/// Fixed sliding window size for weakly-hard (m, k) deadline miss rate.
pub const WEAKLY_HARD_K: usize = 32;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TimingMetrics {
    /// Measured sample interval dt in microseconds.
    pub dt_us: f32,
    /// Ratio dt_us / nominal_dt_us.
    pub dt_ratio: f32,
    /// Consecutive deadline overruns (ticks with dt_ratio > overrun_ratio).
    pub consecutive_overruns: u16,
    /// Windowed deadline misses m out of last K=32 ticks.
    pub window_overruns_m: u8,
    /// Skew-corrected queuing AoI in milliseconds (dual-clock mode) or accumulated jitter lag (single-clock).
    pub aoi_ms: f32,
    /// Cumulative excess AoI integral in ms*s (direct match to Margin v1-v4 scalar).
    pub aoi_excess_ms_s: f32,
    /// Orin EMC memory-clock pressure score in [0.0, 1.0] (0 when nominal or unavailable).
    pub emc_pressure: f32,
    /// Estimated crystal clock skew (ppm) when dual-clock timestamps are provided.
    pub clock_skew_ppm: f32,
    /// Standardized timing anomaly innovation (0.0 when healthy, >1.0 when overrunning).
    pub timing_score: f32,
}

#[derive(Debug, Clone, Copy)]
pub struct TimingMonitor {
    nominal_dt_us: f32,
    nominal_aoi_ms: f32,
    overrun_ratio: f32,
    emc_floor_mhz: f32,
    last_time_us: Option<u64>,
    skew_filter: ClockSkewFilter,
    ring: [u8; WEAKLY_HARD_K],
    ring_idx: usize,
    window_sum: u8,
    consecutive_overruns: u16,
    aoi_excess_ms_s: f64,
    single_clock_lag_ms: f32,
}

impl TimingMonitor {
    pub const fn new(nominal_dt_us: f32, nominal_aoi_ms: f32) -> Self {
        let dt = if nominal_dt_us > 1.0 { nominal_dt_us } else { 125.0 };
        let aoi = if nominal_aoi_ms >= 0.0 { nominal_aoi_ms } else { 0.0 };
        Self {
            nominal_dt_us: dt,
            nominal_aoi_ms: aoi,
            overrun_ratio: 1.35,
            emc_floor_mhz: 1600.0, // Orin NX nominal active LPDDR5 EMC threshold (MHz)
            last_time_us: None,
            skew_filter: ClockSkewFilter::new(200),
            ring: [0; WEAKLY_HARD_K],
            ring_idx: 0,
            window_sum: 0,
            consecutive_overruns: 0,
            aoi_excess_ms_s: 0.0,
            single_clock_lag_ms: 0.0,
        }
    }

    pub fn reset(&mut self) {
        self.last_time_us = None;
        self.skew_filter.reset();
        self.ring = [0; WEAKLY_HARD_K];
        self.ring_idx = 0;
        self.window_sum = 0;
        self.consecutive_overruns = 0;
        self.aoi_excess_ms_s = 0.0;
        self.single_clock_lag_ms = 0.0;
    }

    /// Step Channel 1 with sample timestamp `t_us`, optional source capture timestamp
    /// `capture_t_us` (for dual-clock SITL / Aleph HITL), and optional Jetson Orin EMC clock MHz.
    pub fn update(
        &mut self,
        t_us: u64,
        capture_t_us: Option<u64>,
        emc_mhz: Option<f32>,
        gpu_load_pct: Option<f32>,
    ) -> TimingMetrics {
        let dt_us = match self.last_time_us {
            None => {
                self.last_time_us = Some(t_us);
                self.nominal_dt_us
            }
            Some(prev) => {
                self.last_time_us = Some(t_us);
                if t_us > prev {
                    let raw = (t_us - prev) as f32;
                    // Cap single-tick outlier at 2.0 s to avoid poisoning integration on log gaps
                    if raw.is_finite() { raw.min(2_000_000.0) } else { self.nominal_dt_us }
                } else {
                    self.nominal_dt_us
                }
            }
        };

        let dt_ratio = dt_us / self.nominal_dt_us;
        let is_overrun = dt_ratio > self.overrun_ratio;

        // Update weakly-hard (m, k) sliding ring (power-of-two mask proves bounds statically)
        let idx = self.ring_idx & (WEAKLY_HARD_K - 1);
        let prev_bit = self.ring[idx];
        let new_bit = if is_overrun { 1 } else { 0 };
        self.window_sum = self.window_sum.saturating_sub(prev_bit).saturating_add(new_bit);
        self.ring[idx] = new_bit;
        self.ring_idx = (idx + 1) & (WEAKLY_HARD_K - 1);

        if is_overrun {
            self.consecutive_overruns = self.consecutive_overruns.saturating_add(1);
        } else {
            self.consecutive_overruns = 0;
        }

        // Dual-clock skew-corrected AoI vs single-clock jitter accumulation
        let (aoi_ms, clock_skew_ppm) = if let Some(cap_us) = capture_t_us {
            let est: ClockEstimate = self.skew_filter.update(cap_us, t_us);
            (est.true_aoi_ms, est.skew_ppm)
        } else {
            // Single-clock mode (.bbl): accumulate overrun excess with gentle recovery decay
            let excess_ms = ((dt_us - self.nominal_dt_us).max(0.0)) * 1e-3;
            let decay = 0.96_f32;
            self.single_clock_lag_ms = (self.single_clock_lag_ms * decay + excess_ms).min(2000.0);
            (self.single_clock_lag_ms, 0.0)
        };

        let excess_aoi = (aoi_ms - self.nominal_aoi_ms).max(0.0);
        let dt_s = (dt_us * 1e-6) as f64;
        self.aoi_excess_ms_s += (excess_aoi as f64) * dt_s;

        // Orin EMC memory-clock contention pressure (arXiv:2606.16106)
        let emc_pressure = match (emc_mhz, gpu_load_pct) {
            (Some(emc), Some(gpu)) if emc.is_finite() && gpu.is_finite() && emc > 0.0 => {
                let clock_deficit = ((self.emc_floor_mhz - emc) / self.emc_floor_mhz).clamp(0.0, 1.0);
                let gpu_load = (gpu / 100.0).clamp(0.0, 1.0);
                // High GPU occupancy paired with downclocked EMC is the exact deadline-miss regime
                (0.65 * clock_deficit + 0.35 * gpu_load * (0.4 + 0.6 * clock_deficit)).clamp(0.0, 1.0)
            }
            (Some(emc), None) if emc.is_finite() && emc > 0.0 => {
                ((self.emc_floor_mhz - emc) / self.emc_floor_mhz).clamp(0.0, 1.0)
            }
            _ => 0.0,
        };

        // Combined dimensionless timing score: 0 when nominal, >= 1.0 when overrunning / backlogged
        let jitter_term = (dt_ratio - 1.0).max(0.0);
        let burst_term = (self.window_sum as f32) / 6.0; // >= 6 misses in 32 ticks => 1.0
        let aoi_term = excess_aoi / 25.0; // 25 ms excess queuing age => 1.0
        let timing_score = jitter_term + burst_term + aoi_term + 0.5 * emc_pressure;

        TimingMetrics {
            dt_us,
            dt_ratio,
            consecutive_overruns: self.consecutive_overruns,
            window_overruns_m: self.window_sum,
            aoi_ms,
            aoi_excess_ms_s: self.aoi_excess_ms_s as f32,
            emc_pressure,
            clock_skew_ppm,
            timing_score,
        }
    }
}
