//! Online minimum-delay clock-skew and offset envelope filter for asymmetric two-chip HITL
//! (STM32H747 400 MHz crystal oscillator vs Jetson Orin NX Linux CLOCK_MONOTONIC).
//!
//! Separates steady crystal frequency skew (+-20 to +-50 ppm, i.e. 1.8 to 4.3 ms/min) from
//! genuine transport queuing and FIFO backlog bursts without requiring NTP/PTP lock.

/// Result of a single dual-clock observation update.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ClockEstimate {
    /// True estimated queuing/backlog age above the physical wire floor (milliseconds).
    pub true_aoi_ms: f32,
    /// Raw uncorrected timestamp delta (ms) before skew removal.
    pub raw_delta_ms: f32,
    /// Estimated crystal frequency skew in parts-per-million (Orin vs MCU).
    pub skew_ppm: f32,
    /// True if either timestamp jumped backward or wrapped unexpectedly.
    pub clock_anomaly: bool,
}

/// Sliding-window lower-envelope clock skew tracker (zero-allocation, O(1) per tick).
///
/// Tracks the minimum observed offset `o_k = t_rx_k - t_tx_k` over consecutive epochs of
/// length `EPOCH_SAMPLES`, then fits a bounded causal slope through recent lower-envelope
/// minima so that queuing bursts (which strictly increase `o_k`) never corrupt the baseline.
#[derive(Debug, Clone, Copy)]
pub struct ClockSkewFilter {
    initialized: bool,
    last_tx_us: u64,
    last_rx_us: u64,
    origin_tx_us: u64,
    base_offset_us: f64,
    /// Current epoch tracking
    epoch_min_offset_us: f64,
    epoch_min_tx_s: f64,
    epoch_count: u32,
    epoch_len: u32,
    /// Previous completed epoch minimum for causal slope estimation
    prev_env_offset_us: f64,
    prev_env_tx_s: f64,
    has_prev_env: bool,
    /// Smoothed skew in us/s (= ppm), clamped to +-250 ppm physical quartz envelope
    skew_ppm: f64,
    /// Rolling minimum offset floor (us) relative to origin
    floor_offset_us: f64,
    floor_tx_s: f64,
}

impl ClockSkewFilter {
    /// Create a new clock skew filter. `epoch_len` sets samples per lower-envelope epoch
    /// (e.g. 200 samples = ~250 ms at 800 Hz).
    pub const fn new(epoch_len: u32) -> Self {
        let len = if epoch_len < 8 { 8 } else { epoch_len };
        Self {
            initialized: false,
            last_tx_us: 0,
            last_rx_us: 0,
            origin_tx_us: 0,
            base_offset_us: 0.0,
            epoch_min_offset_us: f64::MAX,
            epoch_min_tx_s: 0.0,
            epoch_count: 0,
            epoch_len: len,
            prev_env_offset_us: 0.0,
            prev_env_tx_s: 0.0,
            has_prev_env: false,
            skew_ppm: 0.0,
            floor_offset_us: 0.0,
            floor_tx_s: 0.0,
        }
    }

    pub fn reset(&mut self) {
        *self = Self::new(self.epoch_len);
    }

    /// Update with capture timestamp `tx_us` (MCU / source domain) and receive/apply timestamp
    /// `rx_us` (Orin / consumer domain), both in microseconds.
    pub fn update(&mut self, tx_us: u64, rx_us: u64) -> ClockEstimate {
        if !self.initialized {
            self.initialized = true;
            self.last_tx_us = tx_us;
            self.last_rx_us = rx_us;
            self.origin_tx_us = tx_us;
            let raw_offset = (rx_us as i128 - tx_us as i128) as f64;
            self.base_offset_us = raw_offset;
            self.floor_offset_us = 0.0;
            self.floor_tx_s = 0.0;
            self.epoch_min_offset_us = 0.0;
            self.epoch_min_tx_s = 0.0;
            self.epoch_count = 1;
            return ClockEstimate {
                true_aoi_ms: 0.0,
                raw_delta_ms: 0.0,
                skew_ppm: 0.0,
                clock_anomaly: false,
            };
        }

        // Distinguish huge reboot/epoch jumps (> 60 s) from stale/out-of-order packet replays.
        // Never re-anchor the baseline on a small backward capture timestamp, or a replayed stale
        // packet would mask its own age!
        let tx_jump_fwd = tx_us.saturating_sub(self.last_tx_us) > 60_000_000;
        let rx_jump_fwd = rx_us.saturating_sub(self.last_rx_us) > 60_000_000;
        let tx_jump_back = self.last_tx_us.saturating_sub(tx_us) > 60_000_000;
        let rx_jump_back = self.last_rx_us.saturating_sub(rx_us) > 60_000_000;
        if tx_jump_fwd || rx_jump_fwd || tx_jump_back || rx_jump_back {
            self.reset();
            let mut est = self.update(tx_us, rx_us);
            est.clock_anomaly = true;
            return est;
        }

        let is_out_of_order = tx_us < self.last_tx_us || rx_us < self.last_rx_us;
        if tx_us > self.last_tx_us {
            self.last_tx_us = tx_us;
        }
        if rx_us > self.last_rx_us {
            self.last_rx_us = rx_us;
        }

        let t_s = (tx_us as i128 - self.origin_tx_us as i128) as f64 * 1e-6;
        let raw_offset_us = (rx_us as i128 - tx_us as i128) as f64;
        let rel_offset_us = raw_offset_us - self.base_offset_us;

        // Predict wire floor at current t_s from lower-envelope model
        let predicted_floor_us = self.floor_offset_us + self.skew_ppm * (t_s - self.floor_tx_s);

        // Only update lower-envelope floor on in-order packets
        if !is_out_of_order && rel_offset_us < predicted_floor_us {
            self.floor_offset_us = rel_offset_us;
            self.floor_tx_s = t_s;
        }

        // Update current epoch minimum (strictly lower-envelope -> immune to positive queue spikes)
        if !is_out_of_order {
            if rel_offset_us < self.epoch_min_offset_us {
                self.epoch_min_offset_us = rel_offset_us;
                self.epoch_min_tx_s = t_s;
            }
            self.epoch_count += 1;
        }

        if self.epoch_count >= self.epoch_len {
            let env_off = self.epoch_min_offset_us;
            let env_t = self.epoch_min_tx_s;
            if self.has_prev_env {
                let dt = env_t - self.prev_env_tx_s;
                if dt > 0.05 {
                    let inst_ppm = (env_off - self.prev_env_offset_us) / dt;
                    // Only adapt skew when the epoch minimum did not jump massively
                    // (a large jump means the whole epoch was inside a backlog stall!)
                    if inst_ppm.abs() <= 250.0 {
                        self.skew_ppm = 0.80 * self.skew_ppm + 0.20 * inst_ppm;
                        // Gentle anchor update when tracking steady drift
                        self.floor_offset_us = env_off;
                        self.floor_tx_s = env_t;
                    }
                }
            } else {
                self.floor_offset_us = env_off;
                self.floor_tx_s = env_t;
            }
            // Only advance previous clean envelope if not obviously stalled (> 2 ms jump)
            let pred_env = self.floor_offset_us + self.skew_ppm * (env_t - self.floor_tx_s);
            if (env_off - pred_env).abs() < 2000.0 || !self.has_prev_env {
                self.prev_env_offset_us = env_off;
                self.prev_env_tx_s = env_t;
                self.has_prev_env = true;
            }
            self.epoch_min_offset_us = f64::MAX;
            self.epoch_count = 0;
        }

        let current_floor = self.floor_offset_us + self.skew_ppm * (t_s - self.floor_tx_s);
        let queue_delay_us = (rel_offset_us - current_floor).max(0.0);

        ClockEstimate {
            true_aoi_ms: (queue_delay_us * 1e-3) as f32,
            raw_delta_ms: (rel_offset_us * 1e-3) as f32,
            skew_ppm: self.skew_ppm as f32,
            clock_anomaly: is_out_of_order,
        }
    }

    /// Unwrap a 32-bit ARM Cortex-M7 DWT cycle counter into monotonic 64-bit microseconds.
    #[inline]
    pub fn unwrap_dwt_us(prev_cycles: u32, curr_cycles: u32, prev_total_cycles: u64, core_hz: u32) -> (u64, u64) {
        let delta = curr_cycles.wrapping_sub(prev_cycles) as u64;
        let total = prev_total_cycles.saturating_add(delta);
        let denom = if core_hz < 1_000_000 { 1 } else { (core_hz / 1_000_000) as u64 };
        (total, total / denom)
    }
}
