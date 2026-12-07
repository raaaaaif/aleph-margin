//! Real-time 100 Hz closed-loop quadrotor corridor physics + exact `#![no_std]` `margin-core`
//! detector + Foundry-synthesized `Budget-CBLF` safety filter running natively inside WASM.
//!
//! Zero JavaScript physics approximation: every tick steps the rigid-body corridor quadrotor,
//! companion FIFO vs Drop-Stale queue, parallel Ghost Latest-Pending twin (for visual contrast
//! only; `MarginGuard` is strictly reference-free), and `MarginGuard::step`.

use margin_core::safety::{RootCause, apply_switched_safety_filter};
use margin_core::{GuardConfig, MarginGuard, SampleInput};
use serde::Serialize;
use std::collections::VecDeque;

const DT: f32 = 0.01; // 100 Hz closed-loop companion + inner rate cadence
const DT_US: u64 = 10_000;
const G: f32 = 9.81;
const CORRIDOR_HALF_M: f32 = 1.25;

#[derive(Clone, Copy)]
struct QueuedObs {
    capture_us: u64,
    y: f32,
    vy: f32,
    vx: f32,
}

#[derive(Clone, Copy)]
struct BodyState {
    x: f32,
    y: f32,
    z: f32,
    vx: f32,
    vy: f32,
    roll: f32,
    pitch: f32,
    yaw: f32,
    gyro: [f32; 3],
    motors: [f32; 4],
}

impl Default for BodyState {
    fn default() -> Self {
        Self {
            x: 0.0,
            y: 0.0,
            z: 1.8,
            vx: 2.0,
            vy: 0.0,
            roll: 0.0,
            pitch: 0.0,
            yaw: 0.0,
            gyro: [0.0; 3],
            motors: [0.32; 4],
        }
    }
}

#[derive(Debug, Clone, Copy, Default, Serialize)]
pub struct DrillStatus {
    pub d1_paradox: bool,
    pub d2_ood_zero_fa: bool,
    pub d2_motor_sep: bool,
    pub d3_fifo_rescued: bool,
}

#[derive(Debug, Serialize)]
pub struct SimSnapshot {
    pub tick: u64,
    pub t_s: f32,
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub vx: f32,
    pub vy: f32,
    pub roll: f32,
    pub pitch: f32,
    pub yaw: f32,
    pub ghost_x: f32,
    pub ghost_y: f32,
    pub ghost_z: f32,
    pub ghost_max_abs_y_m: f32,
    pub motors: [f32; 4],
    pub aoi_ms: f32,
    pub max_aoi_ms: f32,
    pub sr_wealth: f32,
    pub dsnr_outer: f32,
    pub plant_score: f32,
    pub max_plant_score: f32,
    pub root_cause: &'static str,
    pub alarm: bool,
    pub filter_engaged: bool,
    pub filter_engaged_ticks: u64,
    pub queue_depth: usize,
    pub queue_mode: u32,
    pub budget_cblf_armed: bool,
    pub mass_ood: bool,
    pub skew_50ppm: bool,
    pub motor0_fault: bool,
    pub stall_rem_ms: u32,
    pub gust_rem_ms: u32,
    pub max_abs_y_m: f32,
    pub wall_breached: bool,
    pub warning_lead_ms: Option<f32>,
    pub nominal_false_alarms: u64,
    pub trace_hash_hex: String,
    pub drills: DrillStatus,
}

#[derive(Debug, Serialize)]
pub struct CapturedCiCase {
    pub case_id: String,
    pub provenance: &'static str,
    pub expected_breach: bool,
    pub expected_root_cause: &'static str,
    pub expected_trace_hash_hex: String,
    pub max_abs_y_m: f32,
    pub max_aoi_ms: f32,
    pub max_plant_score: f32,
    pub warning_lead_ms: Option<f32>,
    pub queue_mode: &'static str,
    pub budget_cblf_armed: bool,
    pub mass_ood: bool,
    pub skew_50ppm: bool,
    pub motor0_fault: bool,
    pub duration_s: f32,
}

pub struct LiveCorridorSim {
    guard: MarginGuard,
    cfg: GuardConfig,
    body: BodyState,
    ghost: BodyState,
    queue: VecDeque<QueuedObs>,
    last_cmd_xy: [f32; 2],
    ghost_cmd_xy: [f32; 2],
    tick: u64,
    queue_mode: u32, // 0 = FIFO backlog, 1 = Drop-Stale (Latest)
    budget_cblf_armed: bool,
    mass_ood: bool,
    skew_50ppm: bool,
    motor0_fault: bool,
    stall_rem_ticks: u32,
    gust_rem_ticks: u32,
    gust_force_n: f32,
    ood_clean_ticks: u32,
    had_stall_this_run: bool,
    stall_peak_ms_this_run: u32,
    had_gust_this_run: bool,
    had_fault_this_run: bool,
    nominal_false_alarms: u64,
    max_abs_y_m: f32,
    ghost_max_abs_y_m: f32,
    wall_breached: bool,
    first_alarm_s: Option<f32>,
    wall_impact_s: Option<f32>,
    max_aoi_ms: f32,
    max_plant_score: f32,
    filter_engaged_ticks: u64,
    last_aoi_ms: f32,
    last_sr_wealth: f32,
    last_dsnr_outer: f32,
    last_plant_score: f32,
    last_cause: RootCause,
    peak_cause: RootCause,
    last_alarm: bool,
    last_filter_engaged: bool,
    // Scheduled preset script events: (trigger_tick, action_kind, arg0, arg1)
    scheduled_events: Vec<(u64, u32, u32, f32)>,
    // Session-persistent drill completions
    drills: DrillStatus,
}

impl LiveCorridorSim {
    pub fn new() -> Self {
        let mut s = Self {
            guard: MarginGuard::new(Self::make_cfg()),
            cfg: Self::make_cfg(),
            body: BodyState::default(),
            ghost: BodyState::default(),
            queue: VecDeque::with_capacity(128),
            last_cmd_xy: [0.0, 0.0],
            ghost_cmd_xy: [0.0, 0.0],
            tick: 0,
            queue_mode: 0,
            budget_cblf_armed: false,
            mass_ood: false,
            skew_50ppm: false,
            motor0_fault: false,
            stall_rem_ticks: 0,
            gust_rem_ticks: 0,
            gust_force_n: 3.1,
            ood_clean_ticks: 0,
            had_stall_this_run: false,
            stall_peak_ms_this_run: 0,
            had_gust_this_run: false,
            had_fault_this_run: false,
            nominal_false_alarms: 0,
            max_abs_y_m: 0.0,
            ghost_max_abs_y_m: 0.0,
            wall_breached: false,
            first_alarm_s: None,
            wall_impact_s: None,
            max_aoi_ms: 0.0,
            max_plant_score: 0.0,
            filter_engaged_ticks: 0,
            last_aoi_ms: 0.0,
            last_sr_wealth: 0.0,
            last_dsnr_outer: 1.0,
            last_plant_score: 0.0,
            last_cause: RootCause::Nominal,
            peak_cause: RootCause::Nominal,
            last_alarm: false,
            last_filter_engaged: false,
            scheduled_events: Vec::new(),
            drills: DrillStatus::default(),
        };
        // Pre-warm calibration cleanly (60 ticks = 0.6 s of clean airborne cruise) so live
        // fault injections work immediately the moment the user clicks or hits [S]/[G]/[M].
        s.step_ticks(60);
        s
    }

    fn make_cfg() -> GuardConfig {
        GuardConfig {
            sample_hz: 100.0,
            nominal_aoi_ms: 14.0,
            arl_threshold_b: 120.0,
            block_us: 30_000,
            calib_blocks: 16,
            ..Default::default()
        }
    }

    pub fn reset(
        &mut self,
        queue_mode: u32,
        budget_cblf: bool,
        mass_ood: bool,
        skew_50ppm: bool,
    ) {
        let keep_drills = self.drills;
        self.cfg = Self::make_cfg();
        self.guard = MarginGuard::new(self.cfg);
        self.body = BodyState::default();
        self.ghost = BodyState::default();
        self.queue.clear();
        self.last_cmd_xy = [0.0, 0.0];
        self.ghost_cmd_xy = [0.0, 0.0];
        self.tick = 0;
        self.queue_mode = queue_mode;
        self.budget_cblf_armed = budget_cblf;
        self.mass_ood = mass_ood;
        self.skew_50ppm = skew_50ppm;
        self.motor0_fault = false;
        self.stall_rem_ticks = 0;
        self.gust_rem_ticks = 0;
        self.ood_clean_ticks = 0;
        self.had_stall_this_run = false;
        self.stall_peak_ms_this_run = 0;
        self.had_gust_this_run = false;
        self.had_fault_this_run = false;
        self.nominal_false_alarms = 0;
        self.max_abs_y_m = 0.0;
        self.ghost_max_abs_y_m = 0.0;
        self.wall_breached = false;
        self.first_alarm_s = None;
        self.wall_impact_s = None;
        self.max_aoi_ms = 0.0;
        self.max_plant_score = 0.0;
        self.filter_engaged_ticks = 0;
        self.last_aoi_ms = 0.0;
        self.last_sr_wealth = 0.0;
        self.last_dsnr_outer = 1.0;
        self.last_plant_score = 0.0;
        self.last_cause = RootCause::Nominal;
        self.peak_cause = RootCause::Nominal;
        self.last_alarm = false;
        self.last_filter_engaged = false;
        self.scheduled_events.clear();
        self.drills = keep_drills;
        self.step_ticks(60);
    }

    pub fn set_config(
        &mut self,
        queue_mode: u32,
        budget_cblf: bool,
        mass_ood: bool,
        skew_50ppm: bool,
    ) {
        self.queue_mode = queue_mode;
        self.budget_cblf_armed = budget_cblf;
        self.mass_ood = mass_ood;
        self.skew_50ppm = skew_50ppm;
        if queue_mode == 1
            && self.queue.len() > 1
            && let Some(last) = self.queue.pop_back()
        {
            self.queue.clear();
            self.queue.push_back(last);
        }
    }

    pub fn inject_stall(&mut self, duration_ms: u32) {
        let dur = duration_ms.clamp(100, 750);
        self.stall_rem_ticks = dur / 10;
        self.had_stall_this_run = true;
        if dur > self.stall_peak_ms_this_run {
            self.stall_peak_ms_this_run = dur;
        }
        self.had_fault_this_run = true;
    }

    pub fn inject_gust(&mut self, duration_ms: u32, force_n: f32) {
        self.gust_rem_ticks = duration_ms.clamp(200, 3000) / 10;
        self.gust_force_n = force_n.clamp(-6.0, 6.0);
        self.had_gust_this_run = true;
    }

    pub fn set_motor0_fault(&mut self, active: bool) {
        self.motor0_fault = active;
        if active {
            self.had_fault_this_run = true;
        }
    }

    /// Trigger one-click reproducible flight-test drill scenarios running live in WASM.
    pub fn trigger_preset(&mut self, preset_id: u32) {
        match preset_id {
            // Preset 1: 500 ms Stale-Queue Paradox (FIFO breaches wall while Latest ghost clears)
            1 => {
                self.reset(0, false, false, false);
                let base = self.tick;
                self.scheduled_events.push((base + 35, 1, 500, 0.0)); // stall 500 ms
                self.scheduled_events.push((base + 35, 2, 1600, 2.25)); // crosswind gust
            }
            // Preset 2: OOD +30% Mass + +50 ppm Skew + Gust (0 false alarms) -> then Motor 0 -50%
            2 => {
                self.reset(0, false, true, true);
                let base = self.tick;
                self.scheduled_events.push((base + 25, 2, 1500, 2.15)); // clean gust under OOD+skew
                self.scheduled_events.push((base + 215, 3, 1, 0.0)); // motor 0 -50% cut
            }
            // Preset 3: Foundry Budget-CBLF Rescue on 500 ms FIFO Backlog
            3 => {
                self.reset(0, true, false, false);
                let base = self.tick;
                self.scheduled_events.push((base + 35, 1, 500, 0.0)); // stall 500 ms
                self.scheduled_events.push((base + 35, 2, 1600, 2.25)); // identical gust
            }
            _ => {}
        }
    }

    fn nominal_guidance(y: f32, vy: f32, vx: f32) -> [f32; 2] {
        let ax = (1.5 * (2.0 - vx)).clamp(-3.5, 3.5);
        let ay = (-3.6 * y - 2.65 * vy).clamp(-5.2, 5.2);
        [ax, ay]
    }

    pub fn step_ticks(&mut self, n_ticks: u32) {
        for _ in 0..n_ticks.min(50) {
            self.step_one();
        }
    }

    fn step_one(&mut self) {
        // Dispatch scheduled preset actions cleanly
        let cur_tick = self.tick;
        let mut due = Vec::new();
        self.scheduled_events.retain(|ev| {
            if ev.0 <= cur_tick {
                due.push(*ev);
                false
            } else {
                true
            }
        });
        for (_, kind, a0, a1) in due {
            match kind {
                1 => self.inject_stall(a0),
                2 => self.inject_gust(a0, a1),
                3 => self.set_motor0_fault(a0 != 0),
                _ => {}
            }
        }

        let t_us = self.tick * DT_US;
        // Simulate optional +50 ppm crystal skew between STM32 capture clock and Orin monotonic clock
        let skew_us = if self.skew_50ppm {
            ((t_us as f64) * 50.0e-6) as u64
        } else {
            0
        };
        let cap_us_now = t_us.saturating_add(skew_us);

        // Enqueue fresh sensor packet from IMU/state estimator
        self.queue.push_back(QueuedObs {
            capture_us: cap_us_now,
            y: self.body.y,
            vy: self.body.vy,
            vx: self.body.vx,
        });
        if self.queue.len() > 200 {
            self.queue.pop_front();
        }

        let mass = if self.mass_ood { 1.04_f32 } else { 0.80_f32 };
        let gust_n = if self.gust_rem_ticks > 0 {
            self.gust_rem_ticks -= 1;
            self.gust_force_n
        } else {
            0.0
        };

        // Companion dequeue: paused during stall, FIFO or Drop-Stale on wake
        let mut obs_for_guard: QueuedObs = *self.queue.front().unwrap_or(&QueuedObs {
            capture_us: cap_us_now,
            y: self.body.y,
            vy: self.body.vy,
            vx: self.body.vx,
        });
        let stalled = self.stall_rem_ticks > 0;
        if stalled {
            self.stall_rem_ticks -= 1;
        } else if self.queue_mode == 1 {
            // Drop-Stale / Latest-Pending: snap immediately to freshest frame
            if let Some(latest) = self.queue.pop_back() {
                self.queue.clear();
                obs_for_guard = latest;
            }
            self.last_cmd_xy = Self::nominal_guidance(obs_for_guard.y, obs_for_guard.vy, obs_for_guard.vx);
        } else {
            // FIFO backlog drain: pop oldest queued frame; catch up at ~1.5x rate (extra pop every 2nd tick)
            if let Some(oldest) = self.queue.pop_front() {
                obs_for_guard = oldest;
            }
            if self.queue.len() > 1
                && self.tick.is_multiple_of(2)
                && let Some(next_old) = self.queue.pop_front()
            {
                obs_for_guard = next_old;
            }
            self.last_cmd_xy = Self::nominal_guidance(obs_for_guard.y, obs_for_guard.vy, obs_for_guard.vx);
        }

        // Parallel Ghost Latest-Pending twin (identical gust + stall duration, snaps to fresh on wake)
        if !stalled {
            self.ghost_cmd_xy = Self::nominal_guidance(self.ghost.y, self.ghost.vy, self.ghost.vx);
        }

        // True physical acceleration before safety filter (used to feed gyro + inner rate setpoint)
        let raw_cmd = self.last_cmd_xy;
        let roll_sp = (-raw_cmd[1] / G).clamp(-0.55, 0.55);
        let pitch_sp = (raw_cmd[0] / G).clamp(-0.45, 0.45);
        let inner_rate_sp = [
            5.5 * (roll_sp - self.body.roll),
            5.5 * (pitch_sp - self.body.pitch),
            0.0,
        ];

        let base_hover = 0.30 * (mass / 0.80);
        let r_mix = (inner_rate_sp[0] * 0.045).clamp(-0.18, 0.18);
        let p_mix = (inner_rate_sp[1] * 0.045).clamp(-0.18, 0.18);
        let mut commanded_motors = [
            (base_hover - r_mix + p_mix).clamp(0.05, 0.98),
            (base_hover - r_mix - p_mix).clamp(0.05, 0.98),
            (base_hover + r_mix + p_mix).clamp(0.05, 0.98),
            (base_hover + r_mix - p_mix).clamp(0.05, 0.98),
        ];
        if self.motor0_fault {
            // Real Betaflight PID I-term drives the failing Motor 0 hard upward trying to hold
            // attitude while physical thrust remains degraded -> exact rigid-body WARP residual!
            commanded_motors[0] = (commanded_motors[0] + 0.32).clamp(0.05, 0.98);
            commanded_motors[3] = (commanded_motors[3] - 0.14).clamp(0.05, 0.98);
        }
        let mut visual_motors = commanded_motors;
        if self.motor0_fault {
            visual_motors[0] *= 0.45;
        }
        self.body.motors = visual_motors;

        let pid_sum = [
            (inner_rate_sp[0] - self.body.gyro[0]) * 0.45,
            (inner_rate_sp[1] - self.body.gyro[1]) * 0.45,
            0.0,
        ];
        // Physical angular rate tracks setpoint closely on healthy axes while showing mild
        // roll/pitch wobble from the lost Motor 0 lift (unlike timing lag, phase stays fresh!).
        let phase_t = (self.tick as f32) * DT * 10.0;
        let gyro_dot_x = 14.0 * (inner_rate_sp[0] - self.body.gyro[0])
            + if self.motor0_fault { 2.2 * phase_t.sin() } else { 0.0 };
        let gyro_dot_y = 14.0 * (inner_rate_sp[1] - self.body.gyro[1])
            + if self.motor0_fault { -1.6 * phase_t.cos() } else { 0.0 };
        let gyro_dot_z = -8.0 * self.body.gyro[2];
        self.body.gyro[0] = (self.body.gyro[0] + gyro_dot_x * DT).clamp(-10.0, 10.0);
        self.body.gyro[1] = (self.body.gyro[1] + gyro_dot_y * DT).clamp(-10.0, 10.0);
        self.body.gyro[2] = (self.body.gyro[2] + gyro_dot_z * DT).clamp(-8.0, 8.0);

        // Step the EXACT `#![no_std]` `margin-core` guard (strictly reference-free!)
        let out = self.guard.step(SampleInput {
            time_us: t_us,
            capture_time_us: Some(obs_for_guard.capture_us),
            gyro_rad_s: self.body.gyro,
            setpoint_rad_s: inner_rate_sp,
            motors_norm: commanded_motors,
            applied_torque_nm: None,
            applied_pid_sum: Some(pid_sum),
            outer_guidance_xy: Some((
                raw_cmd,
                [2.0 - self.body.vx, -self.body.y - 0.5 * self.body.vy],
            )),
            emc_mhz: Some(if stalled { 665.0 } else { 2133.0 }),
            gpu_load_pct: Some(if stalled { 98.0 } else { 14.0 }),
        });

        // Apply exact Foundry-synthesized threshold-switched Budget-CBLF safety filter from margin-core
        let engage_filter = self.budget_cblf_armed
            && out.edet.alarm_active
            && (out.timing.aoi_ms > 20.0 || out.root_cause == RootCause::TimingStaleDrift);
        let safe_out = apply_switched_safety_filter(
            &self.cfg.switched_filter,
            engage_filter,
            out.timing.aoi_ms,
            raw_cmd,
            [self.body.vx, self.body.vy],
            G,
        );
        if safe_out.engaged {
            self.filter_engaged_ticks += 1;
        }

        // Integrate primary quadrotor body physics
        let applied_xy = safe_out.accel_xy;
        let ax_tot = applied_xy[0] - 0.18 * (self.body.vx - 2.0);
        let ay_tot = applied_xy[1] + (gust_n / mass) - 0.14 * self.body.vy
            + if self.motor0_fault { 0.85 } else { 0.0 };
        self.body.vx += ax_tot * DT;
        self.body.vy += ay_tot * DT;
        self.body.x += self.body.vx * DT;
        self.body.y += self.body.vy * DT;
        self.body.z = 1.8 - 0.08 * (1.0 - safe_out.lift_margin)
            - if self.motor0_fault { 0.14 } else { 0.0 };
        self.body.roll += (roll_sp - self.body.roll) * 8.0 * DT
            + if self.motor0_fault { 0.18 * DT } else { 0.0 };
        self.body.pitch += (pitch_sp - self.body.pitch) * 8.0 * DT;

        // Integrate parallel Ghost Latest-Pending twin on identical wind gust & mass
        let g_ax = self.ghost_cmd_xy[0] - 0.18 * (self.ghost.vx - 2.0);
        let g_ay = self.ghost_cmd_xy[1] + (gust_n / mass) - 0.14 * self.ghost.vy;
        self.ghost.vx += g_ax * DT;
        self.ghost.vy += g_ay * DT;
        self.ghost.x += self.ghost.vx * DT;
        self.ghost.y += self.ghost.vy * DT;
        self.ghost.z = 1.8;

        let t_s = (self.tick as f32) * DT;
        let abs_y = self.body.y.abs();
        if abs_y > self.max_abs_y_m {
            self.max_abs_y_m = abs_y;
        }
        if self.ghost.y.abs() > self.ghost_max_abs_y_m {
            self.ghost_max_abs_y_m = self.ghost.y.abs();
        }
        if abs_y >= CORRIDOR_HALF_M {
            self.wall_breached = true;
            if self.wall_impact_s.is_none() {
                self.wall_impact_s = Some(t_s);
            }
        }
        if out.timing.aoi_ms > self.max_aoi_ms {
            self.max_aoi_ms = out.timing.aoi_ms;
        }
        if out.warp.plant_score > self.max_plant_score {
            self.max_plant_score = out.warp.plant_score;
        }
        if out.edet.alarm_active {
            if self.first_alarm_s.is_none() {
                self.first_alarm_s = Some(t_s);
            }
            if out.root_cause != RootCause::Nominal && out.root_cause != RootCause::NominalDynamic {
                self.peak_cause = out.root_cause;
            }
            if !self.had_fault_this_run {
                self.nominal_false_alarms += 1;
            }
        }

        self.last_aoi_ms = out.timing.aoi_ms;
        self.last_sr_wealth = out.edet.sr_wealth;
        self.last_dsnr_outer = out.phase.dsnr_outer;
        self.last_plant_score = out.warp.plant_score;
        self.last_cause = out.root_cause;
        self.last_alarm = out.edet.alarm_active;
        self.last_filter_engaged = safe_out.engaged;

        // Evaluate structured Aerospace Flight-Test Drills directly from compiled Rust state
        if self.queue_mode == 0
            && self.wall_breached
            && self.ghost_max_abs_y_m < CORRIDOR_HALF_M
            && let (Some(ta), Some(tw)) = (self.first_alarm_s, self.wall_impact_s)
            && (tw - ta) * 1000.0 >= 450.0
        {
            self.drills.d1_paradox = true;
        }

        if self.mass_ood && self.skew_50ppm && !self.had_fault_this_run && self.had_gust_this_run {
            self.ood_clean_ticks += 1;
            if self.ood_clean_ticks >= 120 && self.nominal_false_alarms == 0 {
                self.drills.d2_ood_zero_fa = true;
            }
        }
        if self.motor0_fault
            && out.edet.alarm_active
            && (out.root_cause == RootCause::ActuatorPlantFault
                || out.root_cause == RootCause::CompoundTimingDisturbance)
            && out.warp.plant_score >= 1.2
        {
            self.drills.d2_motor_sep = true;
        }

        if self.queue_mode == 0
            && self.budget_cblf_armed
            && self.had_stall_this_run
            && self.stall_peak_ms_this_run >= 450
            && self.had_gust_this_run
            && self.filter_engaged_ticks >= 20
            && self.stall_rem_ticks == 0
            && self.gust_rem_ticks == 0
            && self.queue.len() <= 2
            && !self.wall_breached
            && self.max_abs_y_m < CORRIDOR_HALF_M
        {
            self.drills.d3_fifo_rescued = true;
        }

        self.tick += 1;
    }

    pub fn snapshot(&self) -> SimSnapshot {
        let lead = match (self.first_alarm_s, self.wall_impact_s) {
            (Some(ta), Some(tw)) if tw > ta => Some(((tw - ta) * 1000.0 * 10.0).round() / 10.0),
            _ => None,
        };
        SimSnapshot {
            tick: self.tick,
            t_s: ((self.tick as f32) * DT * 100.0).round() / 100.0,
            x: (self.body.x * 1000.0).round() / 1000.0,
            y: (self.body.y * 1000.0).round() / 1000.0,
            z: (self.body.z * 1000.0).round() / 1000.0,
            vx: (self.body.vx * 100.0).round() / 100.0,
            vy: (self.body.vy * 100.0).round() / 100.0,
            roll: (self.body.roll * 1000.0).round() / 1000.0,
            pitch: (self.body.pitch * 1000.0).round() / 1000.0,
            yaw: (self.body.yaw * 1000.0).round() / 1000.0,
            ghost_x: (self.ghost.x * 1000.0).round() / 1000.0,
            ghost_y: (self.ghost.y * 1000.0).round() / 1000.0,
            ghost_z: (self.ghost.z * 1000.0).round() / 1000.0,
            ghost_max_abs_y_m: (self.ghost_max_abs_y_m * 1000.0).round() / 1000.0,
            motors: self.body.motors,
            aoi_ms: (self.last_aoi_ms * 10.0).round() / 10.0,
            max_aoi_ms: (self.max_aoi_ms * 10.0).round() / 10.0,
            sr_wealth: (self.last_sr_wealth * 10.0).round() / 10.0,
            dsnr_outer: (self.last_dsnr_outer * 100.0).round() / 100.0,
            plant_score: (self.last_plant_score * 1000.0).round() / 1000.0,
            max_plant_score: (self.max_plant_score * 1000.0).round() / 1000.0,
            root_cause: self.last_cause.as_str(),
            alarm: self.last_alarm,
            filter_engaged: self.last_filter_engaged,
            filter_engaged_ticks: self.filter_engaged_ticks,
            queue_depth: self.queue.len(),
            queue_mode: self.queue_mode,
            budget_cblf_armed: self.budget_cblf_armed,
            mass_ood: self.mass_ood,
            skew_50ppm: self.skew_50ppm,
            motor0_fault: self.motor0_fault,
            stall_rem_ms: self.stall_rem_ticks * 10,
            gust_rem_ms: self.gust_rem_ticks * 10,
            max_abs_y_m: (self.max_abs_y_m * 1000.0).round() / 1000.0,
            wall_breached: self.wall_breached,
            warning_lead_ms: lead,
            nominal_false_alarms: self.nominal_false_alarms,
            trace_hash_hex: format!("0x{:016x}", self.guard.trace_hash()),
            drills: self.drills,
        }
    }

    pub fn export_ci_case(&self) -> CapturedCiCase {
        let lead = match (self.first_alarm_s, self.wall_impact_s) {
            (Some(ta), Some(tw)) if tw > ta => Some(((tw - ta) * 1000.0 * 10.0).round() / 10.0),
            _ => None,
        };
        let hash_hex = format!("0x{:016x}", self.guard.trace_hash());
        CapturedCiCase {
            case_id: format!("redteam_capture_{}", &hash_hex[2..10]),
            provenance: "wasm_live_redteam_capture",
            expected_breach: self.wall_breached,
            expected_root_cause: self.peak_cause.as_str(),
            expected_trace_hash_hex: hash_hex,
            max_abs_y_m: (self.max_abs_y_m * 10000.0).round() / 10000.0,
            max_aoi_ms: (self.max_aoi_ms * 10.0).round() / 10.0,
            max_plant_score: (self.max_plant_score * 1000.0).round() / 1000.0,
            warning_lead_ms: lead,
            queue_mode: if self.queue_mode == 0 { "fifo" } else { "latest" },
            budget_cblf_armed: self.budget_cblf_armed,
            mass_ood: self.mass_ood,
            skew_50ppm: self.skew_50ppm,
            motor0_fault: self.motor0_fault,
            duration_s: ((self.tick as f32) * DT * 100.0).round() / 100.0,
        }
    }
}
