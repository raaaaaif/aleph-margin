#![allow(clippy::needless_range_loop)]
//! Channel 3: Physically Structured Rigid-Body Inverse-Dynamics Residual (WARP, arXiv:2612.03394)
//! + Zero-Bias Fixed-Point Per-Channel INT8 Residual Kernel (L1d cache resident, < 2 KB weights).
//!
//! Separates physical hardware/actuator faults (ESC desync, bent prop, motor loss) where the
//! airframe violates rigid-body Euler balance `J*alpha + omega x (J*omega) = tau_motor(u) + f_res`
//! from software timing/stale-data bugs where the physical plant remains nominal.

use libm::sqrtf;

/// Rigid-body quadrotor parameters (defaults match Elodin betaflight-sitl 5" Quad-X).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AirframeParams {
    /// Diagonal inertia tensor [Ixx, Iyy, Izz] in kg*m^2.
    pub inertia_diag: [f32; 3],
    /// Maximum thrust per motor (N).
    pub motor_max_thrust_n: f32,
    /// Projected roll/pitch lever arm `arm_length * sqrt(2)/2` (m).
    pub lever_m: f32,
    /// Reaction yaw torque coefficient (N*m / N).
    pub yaw_coeff: f32,
    /// First-order motor lag time constant (s).
    pub motor_tau_s: f32,
    /// Rotational aerodynamic drag [dr, dp, dy] (N*m / (rad/s)).
    pub angular_drag: [f32; 3],
}

impl Default for AirframeParams {
    fn default() -> Self {
        Self {
            inertia_diag: [0.0025, 0.0025, 0.0040],
            motor_max_thrust_n: 15.0,
            lever_m: 0.12 * 0.707_106_77,
            yaw_coeff: 0.012,
            motor_tau_s: 0.020,
            angular_drag: [0.010, 0.010, 0.015],
        }
    }
}

/// 3-layer zero-bias residual head: 6 inputs -> 16 -> 16 -> 3 outputs (400 weights = 400 B INT8 / 1,600 B FP32).
/// Enforces exact zero output at equilibrium (omega=0, tau=0), matching Margin's zero-bias invariant.
pub const RES_IN: usize = 6;
pub const RES_H1: usize = 16;
pub const RES_H2: usize = 16;
pub const RES_OUT: usize = 3;

#[derive(Debug, Clone, Copy)]
pub struct ResidualNetFp32 {
    pub w1: [[f32; RES_IN]; RES_H1],
    pub w2: [[f32; RES_H1]; RES_H2],
    pub w3: [[f32; RES_H2]; RES_OUT],
}

impl ResidualNetFp32 {
    /// Default physically damped quadratic aerodynamic drag residual weights (can be replaced by JAX-trained weights).
    pub const fn default_aerodynamic() -> Self {
        let mut w1 = [[0.0_f32; RES_IN]; RES_H1];
        let mut w2 = [[0.0_f32; RES_H1]; RES_H2];
        let mut w3 = [[0.0_f32; RES_H2]; RES_OUT];
        // Encode small antisymmetric nonlinear damping channels across [wx, wy, wz, tx, ty, tz]
        let mut i = 0;
        while i < 3 {
            w1[i][i] = 0.25;
            w1[i + 3][i] = -0.25;
            w1[i + 6][i + 3] = 0.12;
            w1[i + 9][i + 3] = -0.12;
            w2[i][i] = 0.40;
            w2[i + 3][i + 3] = 0.40;
            w2[i + 6][i + 6] = 0.25;
            w2[i + 9][i + 9] = 0.25;
            w3[i][i] = -0.06;
            w3[i][i + 3] = 0.06;
            w3[i][i + 6] = 0.02;
            w3[i][i + 9] = -0.02;
            i += 1;
        }
        Self { w1, w2, w3 }
    }

    #[inline]
    pub fn forward(&self, x: [f32; RES_IN]) -> [f32; RES_OUT] {
        let mut h1 = [0.0_f32; RES_H1];
        for r in 0..RES_H1 {
            let mut acc = 0.0_f32;
            for c in 0..RES_IN {
                acc += self.w1[r][c] * x[c];
            }
            h1[r] = if acc > 0.0 { acc } else { 0.0 };
        }
        let mut h2 = [0.0_f32; RES_H2];
        for r in 0..RES_H2 {
            let mut acc = 0.0_f32;
            for c in 0..RES_H1 {
                acc += self.w2[r][c] * h1[c];
            }
            h2[r] = if acc > 0.0 { acc } else { 0.0 };
        }
        let mut out = [0.0_f32; RES_OUT];
        for r in 0..RES_OUT {
            let mut acc = 0.0_f32;
            for c in 0..RES_H2 {
                acc += self.w3[r][c] * h2[c];
            }
            out[r] = acc;
        }
        out
    }
}

/// Symmetric per-channel INT8 quantized version of `ResidualNetFp32` (400 B weights + 140 B scales = 540 B total).
#[derive(Debug, Clone, Copy)]
pub struct ResidualNetInt8 {
    pub w1_q: [[i8; RES_IN]; RES_H1],
    pub s1: [f32; RES_H1],
    pub w2_q: [[i8; RES_H1]; RES_H2],
    pub s2: [f32; RES_H2],
    pub w3_q: [[i8; RES_H2]; RES_OUT],
    pub s3: [f32; RES_OUT],
}

impl ResidualNetInt8 {
    pub fn from_fp32(fp: &ResidualNetFp32) -> Self {
        let mut w1_q = [[0_i8; RES_IN]; RES_H1];
        let mut s1 = [0.0_f32; RES_H1];
        for r in 0..RES_H1 {
            let mut amax = 0.0_f32;
            for c in 0..RES_IN {
                let a = fp.w1[r][c].abs();
                if a > amax { amax = a; }
            }
            let scale = if amax > 1e-9 { amax / 127.0 } else { 1.0 };
            s1[r] = scale;
            for c in 0..RES_IN {
                w1_q[r][c] = quantize_i8(fp.w1[r][c] / scale);
            }
        }

        let mut w2_q = [[0_i8; RES_H1]; RES_H2];
        let mut s2 = [0.0_f32; RES_H2];
        for r in 0..RES_H2 {
            let mut amax = 0.0_f32;
            for c in 0..RES_H1 {
                let a = fp.w2[r][c].abs();
                if a > amax { amax = a; }
            }
            let scale = if amax > 1e-9 { amax / 127.0 } else { 1.0 };
            s2[r] = scale;
            for c in 0..RES_H1 {
                w2_q[r][c] = quantize_i8(fp.w2[r][c] / scale);
            }
        }

        let mut w3_q = [[0_i8; RES_H2]; RES_OUT];
        let mut s3 = [0.0_f32; RES_OUT];
        for r in 0..RES_OUT {
            let mut amax = 0.0_f32;
            for c in 0..RES_H2 {
                let a = fp.w3[r][c].abs();
                if a > amax { amax = a; }
            }
            let scale = if amax > 1e-9 { amax / 127.0 } else { 1.0 };
            s3[r] = scale;
            for c in 0..RES_H2 {
                w3_q[r][c] = quantize_i8(fp.w3[r][c] / scale);
            }
        }

        Self { w1_q, s1, w2_q, s2, w3_q, s3 }
    }

    /// Fixed-point integer dot-product forward pass (`i8 * i8 -> i32` accumulate, per-channel rescale).
    #[inline]
    pub fn forward(&self, x: [f32; RES_IN]) -> [f32; RES_OUT] {
        // Dynamic symmetric input quantization to i8
        let mut xmax = 0.0_f32;
        for v in x {
            let a = v.abs();
            if a > xmax { xmax = a; }
        }
        if xmax < 1e-9 {
            return [0.0; RES_OUT];
        }
        let sx = xmax / 127.0;
        let mut xq = [0_i8; RES_IN];
        for i in 0..RES_IN {
            xq[i] = quantize_i8(x[i] / sx);
        }

        let mut h1 = [0.0_f32; RES_H1];
        let mut h1_max = 0.0_f32;
        for r in 0..RES_H1 {
            let mut acc: i32 = 0;
            for c in 0..RES_IN {
                acc += (self.w1_q[r][c] as i32) * (xq[c] as i32);
            }
            let val = if acc > 0 { (acc as f32) * (self.s1[r] * sx) } else { 0.0 };
            h1[r] = val;
            if val > h1_max { h1_max = val; }
        }

        if h1_max < 1e-9 {
            return [0.0; RES_OUT];
        }
        let sh1 = h1_max / 127.0;
        let mut h1q = [0_i8; RES_H1];
        for i in 0..RES_H1 {
            h1q[i] = quantize_i8(h1[i] / sh1);
        }

        let mut h2 = [0.0_f32; RES_H2];
        let mut h2_max = 0.0_f32;
        for r in 0..RES_H2 {
            let mut acc: i32 = 0;
            for c in 0..RES_H1 {
                acc += (self.w2_q[r][c] as i32) * (h1q[c] as i32);
            }
            let val = if acc > 0 { (acc as f32) * (self.s2[r] * sh1) } else { 0.0 };
            h2[r] = val;
            if val > h2_max { h2_max = val; }
        }

        if h2_max < 1e-9 {
            return [0.0; RES_OUT];
        }
        let sh2 = h2_max / 127.0;
        let mut h2q = [0_i8; RES_H2];
        for i in 0..RES_H2 {
            h2q[i] = quantize_i8(h2[i] / sh2);
        }

        let mut out = [0.0_f32; RES_OUT];
        for r in 0..RES_OUT {
            let mut acc: i32 = 0;
            for c in 0..RES_H2 {
                acc += (self.w3_q[r][c] as i32) * (h2q[c] as i32);
            }
            out[r] = (acc as f32) * (self.s3[r] * sh2);
        }
        out
    }

    pub const fn weight_bytes() -> usize {
        RES_H1 * RES_IN + RES_H2 * RES_H1 + RES_OUT * RES_H2
    }
}

#[inline]
fn quantize_i8(v: f32) -> i8 {
    let clamped = v.clamp(-127.0, 127.0);
    let rounded = if clamped >= 0.0 { clamped + 0.5 } else { clamped - 0.5 };
    rounded as i8
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WarpMetrics {
    /// Measured minus predicted angular acceleration norm (rad/s^2).
    pub plant_resid_rad_s2: f32,
    /// Estimated external/fault torque norm (N*m).
    pub ext_torque_nm: f32,
    /// Dimensionless actuator/plant fault score (0 nominal, >1.0 actuator fault / desync).
    pub plant_score: f32,
}

#[derive(Debug, Clone, Copy)]
pub struct WarpResidualMonitor {
    params: AirframeParams,
    net_int8: ResidualNetInt8,
    motor_thrust: [f32; 4],
    prev_gyro: [f32; 3],
    alpha_lpf: [f32; 3],
    alpha_pred_lpf: [f32; 3],
    resid_ema: f32,
    baseline_resid: f32,
    calib_sum: f32,
    calib_count: u32,
    has_prev: bool,
}

impl WarpResidualMonitor {
    pub fn new(params: AirframeParams) -> Self {
        let fp = ResidualNetFp32::default_aerodynamic();
        Self::with_weights(params, ResidualNetInt8::from_fp32(&fp))
    }

    pub const fn with_weights(params: AirframeParams, net_int8: ResidualNetInt8) -> Self {
        Self {
            params,
            net_int8,
            motor_thrust: [0.0; 4],
            prev_gyro: [0.0; 3],
            alpha_lpf: [0.0; 3],
            alpha_pred_lpf: [0.0; 3],
            resid_ema: 0.0,
            baseline_resid: 25.0, // rad/s^2 nominal vibration floor before online calibration
            calib_sum: 0.0,
            calib_count: 0,
            has_prev: false,
        }
    }

    pub fn reset(&mut self) {
        self.motor_thrust = [0.0; 4];
        self.prev_gyro = [0.0; 3];
        self.alpha_lpf = [0.0; 3];
        self.alpha_pred_lpf = [0.0; 3];
        self.resid_ema = 0.0;
        self.calib_sum = 0.0;
        self.calib_count = 0;
        self.has_prev = false;
    }

    /// Map native Betaflight Quad-X normalized motors [BR(0), FR(1), BL(2), FL(3)] -> FLU body torque [tx, ty, tz] (N*m).
    #[inline]
    pub fn mix_quad_x_torque(params: &AirframeParams, thrust: [f32; 4]) -> [f32; 3] {
        // FLU: +X forward, +Y left, +Z up
        // BR(0): (-d, -d), CW (-1)
        // FR(1): (+d, -d), CCW (+1)
        // BL(2): (-d, +d), CCW (+1)
        // FL(3): (+d, +d), CW (-1)
        let d = params.lever_m;
        let tx = d * (thrust[2] + thrust[3] - thrust[0] - thrust[1]); // roll torque about +X
        let ty = d * (thrust[0] + thrust[2] - thrust[1] - thrust[3]); // pitch torque about +Y
        let tz = params.yaw_coeff * (thrust[1] + thrust[2] - thrust[0] - thrust[3]); // yaw about +Z
        [tx, ty, tz]
    }

    /// Update Channel 3 with `dt_s`, body `gyro` (rad/s), and normalized motors `[0, 1]` (or explicit torque).
    pub fn update(
        &mut self,
        dt_s: f32,
        gyro: [f32; 3],
        motors_norm: [f32; 4],
        explicit_torque: Option<[f32; 3]>,
        is_calibrating: bool,
    ) -> WarpMetrics {
        let dt = if dt_s.is_finite() && dt_s > 1e-5 && dt_s < 0.5 { dt_s } else { 0.002 };

        // Advance first-order motor lag
        let m_alpha = (dt / (dt + self.params.motor_tau_s)).clamp(0.005, 1.0);
        for i in 0..4 {
            let target = motors_norm[i].clamp(0.0, 1.0) * self.params.motor_max_thrust_n;
            self.motor_thrust[i] += m_alpha * (target - self.motor_thrust[i]);
        }

        let tau_cmd = explicit_torque.unwrap_or_else(|| Self::mix_quad_x_torque(&self.params, self.motor_thrust));

        if !self.has_prev {
            self.prev_gyro = gyro;
            self.has_prev = true;
            return WarpMetrics {
                plant_resid_rad_s2: 0.0,
                ext_torque_nm: 0.0,
                plant_score: 0.0,
            };
        }

        // Low-pass filtered measured angular acceleration (~35 Hz) to reject motor-harmonic gyro noise
        let a_lpf = (dt / (dt + 0.0045)).clamp(0.01, 0.85);
        for i in 0..3 {
            let raw_alpha = (gyro[i] - self.prev_gyro[i]) / dt;
            self.alpha_lpf[i] += a_lpf * (raw_alpha - self.alpha_lpf[i]);
        }
        self.prev_gyro = gyro;

        // Rigid-body Euler balance: J * alpha_hat = tau_cmd - drag * omega - omega x (J * omega)
        let ix = self.params.inertia_diag[0].max(1e-5);
        let iy = self.params.inertia_diag[1].max(1e-5);
        let iz = self.params.inertia_diag[2].max(1e-5);

        let jw = [ix * gyro[0], iy * gyro[1], iz * gyro[2]];
        let gyroscopic = [
            gyro[1] * jw[2] - gyro[2] * jw[1],
            gyro[2] * jw[0] - gyro[0] * jw[2],
            gyro[0] * jw[1] - gyro[1] * jw[0],
        ];

        // Learned INT8 aerodynamic/inflow residual correction (scaled input)
        let net_in = [
            (gyro[0] * 0.1).clamp(-2.0, 2.0),
            (gyro[1] * 0.1).clamp(-2.0, 2.0),
            (gyro[2] * 0.1).clamp(-2.0, 2.0),
            tau_cmd[0].clamp(-2.0, 2.0),
            tau_cmd[1].clamp(-2.0, 2.0),
            tau_cmd[2].clamp(-2.0, 2.0),
        ];
        let tau_res_corr = self.net_int8.forward(net_in);

        // Pass predicted angular acceleration through the IDENTICAL state-variable LPF (a_lpf)
        // as measured alpha_lpf so crisp stick steps never create derivative-lag false residuals!
        let mut ext_tau = [0.0_f32; 3];
        let mut alpha_err = [0.0_f32; 3];
        let j_arr = [ix, iy, iz];
        for i in 0..3 {
            let net_tau = tau_cmd[i] - self.params.angular_drag[i] * gyro[i] - gyroscopic[i] + tau_res_corr[i];
            let alpha_pred_raw = net_tau / j_arr[i];
            self.alpha_pred_lpf[i] += a_lpf * (alpha_pred_raw - self.alpha_pred_lpf[i]);
            alpha_err[i] = self.alpha_lpf[i] - self.alpha_pred_lpf[i];
            ext_tau[i] = j_arr[i] * alpha_err[i];
        }

        let resid_norm = sqrtf(
            alpha_err[0] * alpha_err[0] + alpha_err[1] * alpha_err[1] + alpha_err[2] * alpha_err[2],
        );
        let ext_norm = sqrtf(
            ext_tau[0] * ext_tau[0] + ext_tau[1] * ext_tau[1] + ext_tau[2] * ext_tau[2],
        );

        let ema_a = (dt / (dt + 0.025)).clamp(0.01, 0.5);
        self.resid_ema += ema_a * (resid_norm - self.resid_ema);

        if is_calibrating && self.calib_count < 2000 {
            self.calib_sum += self.resid_ema;
            self.calib_count += 1;
            let mean = self.calib_sum / (self.calib_count as f32);
            self.baseline_resid = mean.max(15.0);
        }

        // Normalize plant residual against calibrated nominal baseline + maneuver scale
        let omega_mag = sqrtf(gyro[0] * gyro[0] + gyro[1] * gyro[1] + gyro[2] * gyro[2]);
        let adaptive_scale = self.baseline_resid * (1.0 + 0.18 * omega_mag);
        let plant_score = ((self.resid_ema - adaptive_scale) / (adaptive_scale + 10.0)).max(0.0);

        WarpMetrics {
            plant_resid_rad_s2: self.resid_ema,
            ext_torque_nm: ext_norm,
            plant_score,
        }
    }
}
