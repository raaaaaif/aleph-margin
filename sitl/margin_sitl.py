#!/usr/bin/env python3
"""Real Betaflight 2026.6.1 8 kHz Lockstep SITL + Elodin Physics + Rust `margin-core` Runner.

Executes real compiled `betaflight_SITL.elf` in 8 kHz UDP lockstep with Elodin physics
flying Elodin's 2.5 m gate corridor (`|y| < 1.25 m`, `SINGLE_GATE_INNER_SIZE_M = 2.5 m`)
under 100 Hz companion guidance, with live `margin-core` (compiled Rust FFI) telemetry
written directly to `elodin-db` for native Apple Metal Editor visualization and replay.

Environment variables control scenario parameters:
  MARGIN_SCENARIO_ID        : Scenario label (default: "nominal")
  MARGIN_DURATION_S         : Simulation duration in seconds (default: 16.5)
  MARGIN_FAULT_MODE         : none | latest | fifo | fifo_rescued | motor_fault | bf_sched | rc_smooth
  MARGIN_STALL_START_S      : Companion overrun start time in seconds (default: 10.5)
  MARGIN_STALL_DURATION_MS  : Companion overrun duration in ms (default: 500.0)
  MARGIN_GUST_START_S       : Lateral crosswind gust onset in seconds (default: 10.5)
  MARGIN_GUST_DURATION_S    : Lateral crosswind gust duration in seconds (default: 1.6)
  MARGIN_GUST_FORCE_N       : Peak lateral crosswind force in Newtons (default: 1.85)
  MARGIN_MASS_SCALE         : OOD mass/inertia multiplier (default: 1.0)
  MARGIN_THRUST_SCALE       : OOD battery sag thrust multiplier (default: 1.0)
  MARGIN_NOISE_SCALE        : OOD IMU noise multiplier (default: 1.0)
  MARGIN_MOTOR0_FAULT_SCALE : Motor 0 thrust scale after fault onset (default: 1.0)
  MARGIN_ARL_B              : Ramdas Universal E-Detector ARL threshold b (default: 120.0)
  MARGIN_CH1 / CH2 / CH3    : Enable/disable orthogonal channels ("1"/"0")
  MARGIN_FILTER_BETA        : Switched safety filter beta_decay (default: 9.5)
  MARGIN_FILTER_KD_SCALE    : Switched safety filter kd_scale (default: 1.80)
  MARGIN_FILTER_ALPHA_LEAD  : Switched safety filter alpha_lead (default: 0.28)
  MARGIN_FILTER_MAX_TILT    : Switched safety filter max_tilt_rad (default: 0.48)
  MARGIN_DB_PATH            : Optional output elodin-db directory path
  MARGIN_RESULT_JSON        : Path to write structured per-run telemetry + summary JSON
  MARGIN_INTERACTIVE_EDITOR : Set "1" to run with live Play-in-Editor fault console support
"""

import collections
import json
import math
import os
import socket
import subprocess
import sys
import threading
import time
import typing as ty
from dataclasses import dataclass, field
from pathlib import Path

import elodin as el
import jax
import jax.numpy as jnp
import numpy as np

SITL_DIR = Path(__file__).resolve().parent
if str(SITL_DIR) not in sys.path:
    sys.path.insert(0, str(SITL_DIR))

from comms import BetaflightSyncBridge, MAX_RC_CHANNELS, RCPacket, build_fdm_from_components
from config import DroneConfig
from controls import RcCommand, SemanticControl, semantic_to_rc
from course import Course, Gate, SINGLE_GATE_INNER_SIZE_M, gate_objects
from margin_ffi_bridge import RustMarginGuard, apply_rust_switched_filter
from sensors import IMU, SensorDataBuffer, create_sensor_system
from sim import (
    BodyDrag,
    BodyThrust,
    Drone,
    MotorCommand,
    MotorThrust,
    SimTime,
    create_body_thrust_system,
    create_drag_system,
)

# --- Extra Elodin Components for Live Fault Injection & Margin-Core Telemetry ---

ExternalWind = ty.Annotated[
    jax.Array,
    el.Component(
        "external_wind",
        el.ComponentType(el.PrimitiveType.F64, (3,)),
        metadata={"element_names": "fx,fy,fz", "external_control": "true", "priority": 105},
    ),
]

MotorHealth = ty.Annotated[
    jax.Array,
    el.Component(
        "motor_health",
        el.ComponentType(el.PrimitiveType.F64, (4,)),
        metadata={"element_names": "BR,FR,BL,FL", "external_control": "true", "priority": 104},
    ),
]

LiveFaultControl = ty.Annotated[
    jax.Array,
    el.Component(
        "live_fault_ctrl",
        el.ComponentType(el.PrimitiveType.F64, (6,)),
        metadata={
            "element_names": "seq,mode,stall_ms,gust_n,motor0_scale,filter_en",
            "external_control": "true",
            "priority": 106,
        },
    ),
]

MarginTelemetry = ty.Annotated[
    jax.Array,
    el.Component(
        "margin_telemetry",
        el.ComponentType(el.PrimitiveType.F64, (8,)),
        metadata={
            "element_names": "aoi_ms,sr_wealth,dsnr_outer,plant_score,root_cause,alarm,corridor_y_m,filter_engaged",
            "external_control": "true",
            "priority": 110,
        },
    ),
]


@dataclass
class MarginAugment(el.Archetype):
    external_wind: ExternalWind = field(default_factory=lambda: jnp.zeros(3))
    motor_health: MotorHealth = field(default_factory=lambda: jnp.ones(4))
    live_fault_ctrl: LiveFaultControl = field(default_factory=lambda: jnp.zeros(6))
    margin_telemetry: MarginTelemetry = field(default_factory=lambda: jnp.zeros(8))


def create_health_motor_dynamics(cfg: DroneConfig):
    dt = cfg.dt
    tau = cfg.motor_time_constant
    max_thrust = cfg.motor_max_thrust
    alpha = dt / (dt + tau)

    @el.map
    def motor_dynamics(
        cmd: MotorCommand, health: MotorHealth, thrust: MotorThrust
    ) -> MotorThrust:
        cmd_clamped = jnp.clip(cmd, 0.0, 1.0)
        h = jnp.clip(health, 0.0, 1.5)
        target_thrust = cmd_clamped * max_thrust * h
        return thrust + alpha * (target_thrust - thrust)

    return motor_dynamics


def create_wind_apply_forces(cfg: DroneConfig):
    gravity_vec = jnp.array([0.0, 0.0, -cfg.gravity])
    angular_drag = jnp.array(cfg.angular_drag)

    @el.map
    def apply_forces(
        thrust: BodyThrust,
        drag: BodyDrag,
        wind: ExternalWind,
        pos: el.WorldPos,
        vel: el.WorldVel,
        inertia: el.Inertia,
        force: el.Force,
    ) -> el.Force:
        quat = pos.angular()
        world_thrust = quat @ thrust
        gravity_force = el.SpatialForce(linear=gravity_vec * inertia.mass())
        drag_force = el.SpatialForce(linear=drag)
        wind_force = el.SpatialForce(linear=wind)
        omega = vel.angular()
        omega_mag = jnp.linalg.norm(omega)
        angular_drag_force = el.SpatialForce(torque=-angular_drag * omega_mag * omega)
        return force + world_thrust + gravity_force + drag_force + wind_force + angular_drag_force

    return apply_forces


def create_ground_contact(cfg: DroneConfig):
    ground_z = cfg.ground_level + 0.05

    @el.map
    def ground_contact(
        pos: el.WorldPos, vel: el.WorldVel, force: el.Force
    ) -> tuple[el.WorldPos, el.WorldVel]:
        p = pos.linear()
        v = vel.linear()
        q = pos.angular()
        w = vel.angular()
        on_ground = p[2] < ground_z
        new_z = jnp.where(on_ground, ground_z, p[2])
        new_vz = jnp.where(on_ground & (v[2] < 0.0), 0.0, v[2])
        new_vx = jnp.where(on_ground, v[0] * 0.5, v[0])
        new_vy = jnp.where(on_ground, v[1] * 0.5, v[1])
        new_w = jnp.where(on_ground, w * 0.5, w)
        return (
            el.SpatialTransform(angular=q, linear=jnp.array([p[0], p[1], new_z])),
            el.SpatialMotion(angular=new_w, linear=jnp.array([new_vx, new_vy, new_vz])),
        )

    return ground_contact


def create_time_step(cfg: DroneConfig):
    dt = cfg.dt

    @el.map
    def step_time(t: SimTime) -> SimTime:
        return t + dt

    return step_time


def quat_xyzw_to_euler(q: np.ndarray) -> tuple[float, float, float]:
    qx, qy, qz, qw = float(q[0]), float(q[1]), float(q[2]), float(q[3])
    sinr_cosp = 2.0 * (qw * qx + qy * qz)
    cosr_cosp = 1.0 - 2.0 * (qx * qx + qy * qy)
    roll = math.atan2(sinr_cosp, cosr_cosp)
    sinp = float(np.clip(2.0 * (qw * qy - qz * qx), -1.0, 1.0))
    pitch = math.asin(sinp)
    siny_cosp = 2.0 * (qw * qz + qx * qy)
    cosy_cosp = 1.0 - 2.0 * (qy * qy + qz * qz)
    yaw = math.atan2(siny_cosp, cosy_cosp)
    return roll, pitch, yaw


def quat_xyzw_to_yaw(q: np.ndarray) -> float:
    return quat_xyzw_to_euler(q)[2]


def corridor_guidance_law(
    pos_enu: np.ndarray,
    vel_enu: np.ndarray,
    yaw: float,
    t_s: float,
    target_z: float = 1.8,
    cruise_vx: float = 2.0,
    max_tilt_rad: float = math.radians(18.0),
) -> tuple[float, float, float, float, float, float]:
    """Outer-loop 100 Hz corridor position/velocity controller -> (ax_w, ay_w, roll, pitch, throttle, yaw_cmd).

    Holds corridor centerline y = 0.0 m, altitude z = 1.8 m, and cruises forward along +X
    toward the 2.5 m gate at x = 10 m (corridor clearance boundary |y| = 1.25 m).
    """
    # Lateral hold on y = 0, forward velocity hold along +X once at cruise altitude
    z = float(pos_enu[2])
    vz = float(vel_enu[2])
    y = float(pos_enu[1])
    vy = float(vel_enu[1])
    vx = float(vel_enu[0])

    # Altitude PI/PD onto target_z (after clean armed idle at 5.0-5.8 s)
    z_ref = target_z if t_s >= 7.8 else min(target_z, max(0.05, (t_s - 5.8) * 0.9))
    thr_cmd = 0.145 + 0.085 * (z_ref - z) - 0.095 * vz
    thr_cmd = float(np.clip(thr_cmd, 0.08, 0.55))

    # Forward speed ramps up once airborne past t=8.2 s
    vx_ref = cruise_vx if t_s >= 8.2 else 0.0
    ax_w = float(np.clip(1.45 * (vx_ref - vx), -3.5, 3.5))
    # Crisp corridor centerline hold on y = 0.0 m (tuned for 1.25 m gate clearance)
    ay_w = float(np.clip(-3.80 * y - 2.90 * vy, -6.0, 6.0))

    return ax_w, ay_w, thr_cmd, yaw, y, vy


def accel_to_betaflight_sticks(
    ax_w: float,
    ay_w: float,
    thr_cmd: float,
    yaw: float,
    yaw_rate: float,
    max_tilt_rad: float = math.radians(28.0),
) -> SemanticControl:
    """Convert desired world ENU lateral acceleration (ax_w, ay_w) to Betaflight ANGLE-mode sticks."""
    c, s = math.cos(yaw), math.sin(yaw)
    ax_b = c * ax_w + s * ay_w
    ay_b = -s * ax_w + c * ay_w
    g = 9.81
    # Betaflight ANGLE mode default max angle is 55 deg (~0.96 rad) at full stick=1.0
    bf_angle_full_rad = math.radians(55.0)
    # In Betaflight SITL Package D audit signs:
    # +pitch stick pitches nose down -> accelerates forward (+ax_b)
    # +roll stick rolls right -> accelerates right (-ay_b in FLU where +Y is left)
    pitch_rad = float(np.clip(math.atan2(ax_b, g), -max_tilt_rad, max_tilt_rad))
    roll_rad = float(np.clip(math.atan2(-ay_b, g), -max_tilt_rad, max_tilt_rad))
    pitch_stick = float(np.clip(pitch_rad / bf_angle_full_rad, -0.65, 0.65))
    roll_stick = float(np.clip(roll_rad / bf_angle_full_rad, -0.65, 0.65))
    # Hold yaw = 0
    yaw_err = math.atan2(math.sin(-yaw), math.cos(-yaw))
    yaw_stick = float(np.clip(-0.45 * yaw_err + 0.12 * yaw_rate, -0.25, 0.25))
    return SemanticControl(
        roll=roll_stick,
        pitch=pitch_stick,
        throttle=thr_cmd,
        yaw=yaw_stick,
        armed=True,
        angle_mode=True,
    )


def env_float(key: str, default: float) -> float:
    return float(os.environ.get(key, str(default)))


def env_bool(key: str, default: bool) -> bool:
    raw = os.environ.get(key)
    if raw is None:
        return default
    return raw.strip().lower() in ("1", "true", "yes", "on")


def main() -> int:
    scenario_id = os.environ.get("MARGIN_SCENARIO_ID", "nominal")
    duration_s = env_float("MARGIN_DURATION_S", 16.5)
    fault_mode = os.environ.get("MARGIN_FAULT_MODE", "none").strip().lower()
    stall_start_s = env_float("MARGIN_STALL_START_S", 10.5)
    stall_duration_ms = env_float("MARGIN_STALL_DURATION_MS", 500.0)
    gust_start_s = env_float("MARGIN_GUST_START_S", 10.5)
    gust_duration_s = env_float("MARGIN_GUST_DURATION_S", 1.6)
    gust_force_n = env_float("MARGIN_GUST_FORCE_N", 1.48)
    mass_scale = env_float("MARGIN_MASS_SCALE", 1.0)
    thrust_scale = env_float("MARGIN_THRUST_SCALE", 1.0)
    noise_scale = env_float("MARGIN_NOISE_SCALE", 1.0)
    motor0_fault_scale = env_float("MARGIN_MOTOR0_FAULT_SCALE", 1.0)
    arl_b = env_float("MARGIN_ARL_B", 120.0)
    en_ch1 = env_bool("MARGIN_CH1", True)
    en_ch2 = env_bool("MARGIN_CH2", True)
    en_ch3 = env_bool("MARGIN_CH3", True)
    filt_beta = env_float("MARGIN_FILTER_BETA", 2.2)
    filt_kd = env_float("MARGIN_FILTER_KD_SCALE", 3.60)
    filt_alpha = env_float("MARGIN_FILTER_ALPHA_LEAD", 0.95)
    filt_max_tilt = env_float("MARGIN_FILTER_MAX_TILT", 0.48)
    db_path = os.environ.get("MARGIN_DB_PATH", str(SITL_DIR / f"tmp_db_{scenario_id}"))
    result_json = os.environ.get("MARGIN_RESULT_JSON", "")
    interactive_editor = env_bool("MARGIN_INTERACTIVE_EDITOR", False)

    # Corridor half-width matches Elodin's SINGLE_GATE_INNER_SIZE_M / 2 = 1.25 m
    corridor_half_m = SINGLE_GATE_INNER_SIZE_M * 0.5

    cfg = DroneConfig(
        mass=0.8 * mass_scale,
        inertia_diagonal=np.array([0.0025, 0.0025, 0.0040]) * mass_scale,
        motor_max_thrust=15.0 * thrust_scale,
        simulation_rate=8000.0,
        simulation_time=duration_s,
        sensor_noise=True,
    )
    cfg.set_as_global()

    betaflight_bin = SITL_DIR / "betaflight" / "obj" / "main" / "betaflight_SITL.elf"
    if not betaflight_bin.is_file():
        print(f"ERROR: Missing {betaflight_bin}", file=sys.stderr)
        return 1

    # Kill any leftover SITL instance before s10 starts a clean one
    if "--no-s10" not in sys.argv:
        subprocess.run(["pkill", "-f", "betaflight_SITL"], capture_output=True, check=False)
        time.sleep(0.15)

    # Optional separate-process OS CPU contention for Type I Betaflight C scheduler test
    # (runs in separate child processes so it contends at OS scheduler level without blocking Python's GIL)
    stress_procs: list[subprocess.Popen] = []
    if fault_mode == "bf_sched":
        for _ in range(4):
            p = subprocess.Popen(
                [sys.executable, "-c", "x=1.0001\nwhile True:\n for _ in range(100000): x=(x*1.000003)%1000.0"],
                stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL,
            )
            stress_procs.append(p)

    course = Course(
        name="corridor_gate",
        gates=(
            Gate(index=0, center=(10.0, 0.0, 1.8), yaw=0.0, inner_size=SINGLE_GATE_INNER_SIZE_M),
            Gate(index=1, center=(20.0, 0.0, 1.8), yaw=0.0, inner_size=SINGLE_GATE_INNER_SIZE_M),
        ),
    )

    world = el.World()
    drone_entity = world.spawn(
        [
            el.Body(
                world_pos=el.SpatialTransform(
                    angular=el.Quaternion(jnp.array(cfg.initial_quaternion)),
                    linear=jnp.array(cfg.initial_position),
                ),
                world_vel=el.SpatialMotion(
                    angular=jnp.array(cfg.initial_angular_velocity),
                    linear=jnp.array(cfg.initial_velocity),
                ),
                inertia=el.SpatialInertia(
                    mass=cfg.mass,
                    inertia=jnp.array(cfg.inertia_diagonal),
                ),
            ),
            Drone(),
            MarginAugment(),
            IMU(),
        ],
        name="drone",
    )

    world.recipe(
        el.s10.PyRecipe.process(
            name="Betaflight SITL",
            cmd=str(betaflight_bin),
            cwd=str(SITL_DIR),
        )
    )

    # Build clean Elodin Editor schematic (matte gates + live 3D drone + Margin-Core graphs)
    import elodin.ui as ui
    schematic_items = [
        ui.tabs(
            ui.hsplit(
                ui.viewport(
                    name="Betaflight 8 kHz Lockstep Corridor",
                    pos="drone.world_pos + (0,0,0,0, -4.5,-2.5,2.2)",
                    look_at="drone.world_pos",
                    show_grid=True,
                    active=True,
                ),
                ui.vsplit(
                    ui.graph("drone.margin_telemetry", name="Margin-Core Telemetry (AoI / SR / dSNR / WARP / Y)"),
                    ui.graph("drone.world_pos.linear()", name="Position ENU (m)"),
                    ui.graph("drone.motor_command", name="Betaflight Motor Commands"),
                    ui.graph("drone.gyro", name="Body Gyro (rad/s)"),
                    share=0.38,
                ),
                name="Corridor",
            )
        ),
        ui.object_3d(
            "drone.world_pos",
            mesh=ui.glb("edu-450-v2-drone.glb", scale=10.0),
        ),
        *gate_objects(course),
    ]
    world.schematic(ui.schematic(*schematic_items), "aleph-margin-sitl.kdl")

    motor_dyn = create_health_motor_dynamics(cfg)
    body_thrust = create_body_thrust_system(cfg)
    drag_sys = create_drag_system(cfg)
    apply_forces = create_wind_apply_forces(cfg)
    ground_sys = create_ground_contact(cfg)
    time_sys = create_time_step(cfg)
    sensor_sys = create_sensor_system(cfg)
    dynamics = motor_dyn | body_thrust | drag_sys | el.six_dof(sys=apply_forces) | ground_sys | time_sys | sensor_sys

    # Runtime state
    bridge = BetaflightSyncBridge(timeout_ms=150)
    sensor_buf = SensorDataBuffer()
    guard = RustMarginGuard(
        sample_hz=100.0,
        nominal_aoi_ms=10.0,
        arl_threshold_b=arl_b,
        block_us=25_000,
        calib_blocks=20,
        enable_ch1=en_ch1,
        enable_ch2=en_ch2,
        enable_ch3=en_ch3,
    )

    guidance_period_ticks = 80  # 8000 Hz / 80 = 100 Hz companion guidance cadence
    max_ticks = cfg.total_sim_ticks

    # Companion telemetry queue (models OS socket SO_RCVBUF for FIFO vs Latest)
    obs_queue: collections.deque[tuple[float, np.ndarray, np.ndarray, float, float]] = collections.deque()

    state = {
        "started": False,
        "bridge_ok": False,
        "motors": np.zeros(4),
        "rc_cmd": semantic_to_rc(SemanticControl.safe()),
        "last_rc_written": None,
        "stall_active": False,
        "stall_end_s": -1.0,
        "active_mode": fault_mode,
        "active_gust_n": gust_force_n,
        "active_gust_start": gust_start_s,
        "active_gust_end": gust_start_s + gust_duration_s,
        "active_motor0_scale": motor0_fault_scale,
        "filter_enabled": (fault_mode == "fifo_rescued"),
        "last_ctrl_seq": 0.0,
        "wall_impact_s": None,
        "first_alarm_s": None,
        "first_alarm_cause": "NOMINAL",
        "post_wake_alarm_s": None,
        "max_abs_y_m": 0.0,
        "max_aoi_ms": 0.0,
        "max_aoi_excess_ms_s": 0.0,
        "max_sr_wealth": 0.0,
        "max_plant_score": 0.0,
        "min_dsnr_outer": 2.0,
        "filter_engaged_ticks": 0,
        "last_trace_hash": 0,
        "last_guard_out": None,
        "trace_samples": [],  # Downsampled 25 Hz full trace for web auditor & evidence
        "t0_wall": time.monotonic(),
        "step_wall_us": [],
    }

    rng = np.random.default_rng(42)

    def post_step(tick: int, ctx: el.StepContext):
        t_s = tick * cfg.dt
        t_us = int(round(t_s * 1_000_000.0))

        if not state["bridge_ok"]:
            bridge.start()
            # Handshake wait for real Betaflight SITL process to bind UDP sockets
            deadline = time.monotonic() + 12.0
            fdm0 = build_fdm_from_components(
                np.array(list(cfg.initial_quaternion) + list(cfg.initial_position)),
                np.zeros(6),
                np.array([0.0, 0.0, 9.81]),
                np.zeros(3),
                0.0,
            )
            rc0 = RCPacket(timestamp=0.0)
            rc0.channels[:6] = np.array([1500, 1500, 1000, 1500, 1000, 1800], dtype=np.uint16)
            while time.monotonic() < deadline:
                try:
                    m = bridge.step(fdm0, rc0, timeout_ms=100)
                    state["motors"] = m
                    state["bridge_ok"] = True
                    state["t0_wall"] = time.monotonic()
                    break
                except TimeoutError:
                    time.sleep(0.05)
            if not state["bridge_ok"]:
                raise RuntimeError("Betaflight SITL did not respond to UDP handshake within 12s")

        # Read Elodin physics state in one fast batch op
        batch = ctx.component_batch_operation(
            reads=["drone.world_pos", "drone.world_vel", "drone.accel", "drone.gyro"]
        )
        world_pos = np.asarray(batch["drone.world_pos"], dtype=np.float64)
        world_vel = np.asarray(batch["drone.world_vel"], dtype=np.float64)
        imu_accel = np.asarray(batch["drone.accel"], dtype=np.float64)
        imu_gyro = np.asarray(batch["drone.gyro"], dtype=np.float64)

        if noise_scale != 1.0:
            imu_gyro = imu_gyro + rng.normal(0.0, 0.015 * (noise_scale - 1.0), size=3)

        # Check Play-in-Editor live fault injection control component (at 50 Hz)
        if interactive_editor and (tick % 160 == 0):
            ctrl = np.array(ctx.read_component("drone.live_fault_ctrl"), dtype=np.float64)
            if ctrl[0] > state["last_ctrl_seq"]:
                state["last_ctrl_seq"] = float(ctrl[0])
                m_code = int(round(ctrl[1]))
                mode_map = {0: "none", 1: "latest", 2: "fifo", 3: "fifo_rescued", 4: "motor_fault"}
                state["active_mode"] = mode_map.get(m_code, "fifo")
                dur_ms = float(ctrl[2]) if ctrl[2] > 0 else 500.0
                state["stall_end_s"] = t_s + dur_ms * 1e-3
                state["active_gust_n"] = float(ctrl[3])
                state["active_gust_start"] = t_s
                state["active_gust_end"] = t_s + 1.6
                state["active_motor0_scale"] = float(ctrl[4]) if ctrl[4] > 0 else 1.0
                state["filter_enabled"] = bool(ctrl[5] > 0.5)

        # Apply physical crosswind gust force & motor health to Elodin world
        wind_y = (
            state["active_gust_n"]
            if (state["active_gust_start"] <= t_s <= state["active_gust_end"])
            else 0.0
        )
        m0_health = (
            state["active_motor0_scale"]
            if (state["active_mode"] == "motor_fault" and t_s >= stall_start_s)
            else 1.0
        )
        if tick % 80 == 0:
            ctx.write_component("drone.external_wind", np.array([0.0, wind_y, 0.0], dtype=np.float64))
            ctx.write_component(
                "drone.motor_health", np.array([m0_health, 1.0, 1.0, 1.0], dtype=np.float64)
            )

        # Track corridor wall impact (|y| >= 1.25 m once flying past t=7.0 s)
        pos_enu = world_pos[4:7]
        vel_enu = world_vel[3:6]
        abs_y = abs(float(pos_enu[1]))
        if t_s >= 7.0:
            if abs_y > state["max_abs_y_m"]:
                state["max_abs_y_m"] = abs_y
            if state["wall_impact_s"] is None and abs_y >= corridor_half_m:
                state["wall_impact_s"] = t_s

        # 100 Hz companion autonomy + Rust margin-core boundary
        if tick % guidance_period_ticks == 0:
            yaw_now = quat_xyzw_to_yaw(world_pos[:4])
            yaw_rate_now = float(world_vel[2])

            if t_s < 5.0:
                # Wait for Betaflight gyro calibration & boot grace
                ctrl_sem = SemanticControl.safe()
                state["rc_cmd"] = semantic_to_rc(ctrl_sem)
            elif t_s < 5.8:
                # Clean Betaflight arming sequence: armed=True with throttle=0.0 (< min_check)
                ctrl_sem = SemanticControl(
                    roll=0.0, pitch=0.0, throttle=0.0, yaw=0.0, armed=True, angle_mode=True
                )
                state["rc_cmd"] = semantic_to_rc(ctrl_sem)
            else:
                # Fresh observation arrives on companion socket
                obs_queue.append((t_s, pos_enu.copy(), vel_enu.copy(), yaw_now, yaw_rate_now))

                # Determine whether companion worker is stalled right now
                stall_end = (
                    (stall_start_s + stall_duration_ms * 1e-3)
                    if not interactive_editor
                    else state["stall_end_s"]
                )
                in_stall = (
                    state["active_mode"] in ("latest", "fifo", "fifo_rescued")
                    and (
                        (not interactive_editor and stall_start_s <= t_s < stall_end)
                        or (interactive_editor and t_s < stall_end)
                    )
                )

                if in_stall:
                    # Companion stalled: holds last RC command while socket buffer accumulates frames
                    obs_t_s = obs_queue[0][0]
                    age_ms = (t_s - obs_t_s) * 1000.0
                    ideal_ax, ideal_ay, _, _, _, _ = corridor_guidance_law(
                        pos_enu, vel_enu, yaw_now, t_s
                    )
                    held_ax, held_ay = state.get("last_cmd_accel", (ideal_ax, ideal_ay))
                    cap_us = int(round(obs_t_s * 1_000_000.0))
                else:
                    # Worker awake: choose Latest-Pending vs FIFO-Backlog catch-up drain policy
                    if state["active_mode"] in ("fifo", "fifo_rescued"):
                        # Drain queued FIFO backlog at ~1.5x arrival rate (exact stale catch-up
                        # dynamics matching elodin-db -> mekf TCP SO_RCVBUF burst replay):
                        # pops 1 frame on even ticks, 2 frames on odd ticks when backlogged.
                        if len(obs_queue) > 1 and ((tick // guidance_period_ticks) % 2 == 1):
                            obs_queue.popleft()
                        obs_t_s, obs_pos, obs_vel, obs_yaw, obs_yr = obs_queue.popleft()
                    else:
                        # Latest-pending: drains socket to freshest observation immediately
                        obs_t_s, obs_pos, obs_vel, obs_yaw, obs_yr = obs_queue[-1]
                        obs_queue.clear()

                    age_ms = max(0.0, (t_s - obs_t_s) * 1000.0)
                    cap_us = int(round(obs_t_s * 1_000_000.0))

                    # Ideal fresh acceleration at current true state
                    ideal_ax, ideal_ay, _, _, _, _ = corridor_guidance_law(
                        pos_enu, vel_enu, yaw_now, t_s
                    )
                    # Companion computes guidance from its dequeued observation (stale if FIFO!)
                    nom_ax, nom_ay, thr_cmd, _, _, _ = corridor_guidance_law(
                        obs_pos, obs_vel, obs_yaw, obs_t_s
                    )

                    # Apply threshold-switched Rust Budget-CBLF safety filter when enabled & triggered
                    trig = bool(
                        state["filter_enabled"]
                        and state["last_guard_out"] is not None
                        and (
                            state["last_guard_out"].safety_filter_trigger
                            or age_ms > 40.0
                        )
                    )
                    engaged, cmd_ax, cmd_ay, _lift_margin = apply_rust_switched_filter(
                        trigger=trig,
                        aoi_ms=age_ms,
                        nom_ax=nom_ax,
                        nom_ay=nom_ay,
                        vx=float(vel_enu[0]),
                        vy=float(vel_enu[1]),
                        beta_decay=filt_beta,
                        kd_scale=filt_kd,
                        alpha_lead=filt_alpha,
                        max_tilt_rad=filt_max_tilt,
                    )
                    if engaged:
                        state["filter_engaged_ticks"] += 1
                    state["last_cmd_accel"] = (cmd_ax, cmd_ay)
                    held_ax, held_ay = cmd_ax, cmd_ay

                    ctrl_sem = accel_to_betaflight_sticks(
                        cmd_ax, cmd_ay, thr_cmd, yaw_now, yaw_rate_now
                    )
                    state["rc_cmd"] = semantic_to_rc(ctrl_sem)

                # Step compiled Rust `margin-core` once airborne & settled (t >= 8.2 s)
                if t_s >= 8.2:
                    # Compute true Betaflight ANGLE-mode inner rate setpoint:
                    # omega_sp = level_strength * (angle_cmd - angle_meas)
                    roll_m, pitch_m, _ = quat_xyzw_to_euler(world_pos[:4])
                    bf_full = math.radians(55.0)
                    roll_cmd_rad = float(state["rc_cmd"].roll - 1500) / 500.0 * bf_full
                    pitch_cmd_rad = float(state["rc_cmd"].pitch - 1500) / 500.0 * bf_full
                    level_kp = 5.0
                    sp_rate = (
                        level_kp * (roll_cmd_rad - roll_m),
                        level_kp * (pitch_cmd_rad - pitch_m),
                        -float(state["rc_cmd"].yaw - 1500) / 500.0 * 2.0,
                    )
                    g_out = guard.step(
                        time_us=t_us,
                        gyro_rad_s=(float(imu_gyro[0]), float(imu_gyro[1]), float(imu_gyro[2])),
                        setpoint_rad_s=sp_rate,
                        motors_norm=(
                            float(state["motors"][0]),
                            float(state["motors"][1]),
                            float(state["motors"][2]),
                            float(state["motors"][3]),
                        ),
                        capture_time_us=cap_us,
                        outer_pair=((held_ax, held_ay), (ideal_ax, ideal_ay)),
                    )
                    state["last_guard_out"] = g_out
                    state["last_trace_hash"] = g_out.trace_hash
                    if g_out.aoi_ms > state["max_aoi_ms"]:
                        state["max_aoi_ms"] = g_out.aoi_ms
                    if g_out.aoi_excess_ms_s > state["max_aoi_excess_ms_s"]:
                        state["max_aoi_excess_ms_s"] = g_out.aoi_excess_ms_s
                    if g_out.sr_wealth > state["max_sr_wealth"]:
                        state["max_sr_wealth"] = g_out.sr_wealth
                    if g_out.plant_score > state["max_plant_score"]:
                        state["max_plant_score"] = g_out.plant_score
                    if g_out.dsnr_outer < state["min_dsnr_outer"]:
                        state["min_dsnr_outer"] = g_out.dsnr_outer
                    if g_out.alarm_active and state["first_alarm_s"] is None:
                        state["first_alarm_s"] = t_s
                        state["first_alarm_cause"] = g_out.root_cause
                    # Post-wake divergence alarm (distinguishes FIFO catch-up from Latest-Pending)
                    if (
                        t_s >= stall_end + 0.05
                        and g_out.alarm_active
                        and g_out.aoi_ms > 30.0
                        and state["post_wake_alarm_s"] is None
                    ):
                        state["post_wake_alarm_s"] = t_s

                    ctx.write_component(
                        "drone.margin_telemetry",
                        np.array(
                            [
                                g_out.aoi_ms,
                                min(g_out.sr_wealth, 1e5),
                                g_out.dsnr_outer,
                                g_out.plant_score,
                                float(g_out.root_cause_id),
                                1.0 if g_out.alarm_active else 0.0,
                                float(pos_enu[1]),
                                1.0 if (state["filter_enabled"] and g_out.safety_filter_trigger) else 0.0,
                            ],
                            dtype=np.float64,
                        ),
                    )

                    # Record 25 Hz trace snapshot (every 4th 100 Hz tick)
                    if (tick // guidance_period_ticks) % 4 == 0:
                        state["trace_samples"].append(
                            {
                                "t_s": round(t_s, 4),
                                "x_m": round(float(pos_enu[0]), 4),
                                "y_m": round(float(pos_enu[1]), 4),
                                "z_m": round(float(pos_enu[2]), 4),
                                "vx": round(float(vel_enu[0]), 3),
                                "vy": round(float(vel_enu[1]), 3),
                                "aoi_ms": round(g_out.aoi_ms, 2),
                                "sr_wealth": round(min(g_out.sr_wealth, 1e6), 2),
                                "dsnr_outer": round(g_out.dsnr_outer, 3),
                                "dsnr_inner": round(g_out.dsnr_inner, 3),
                                "est_lag_ms": round(g_out.est_lag_ms, 1),
                                "plant_score": round(g_out.plant_score, 3),
                                "alarm": g_out.alarm_active,
                                "root_cause": g_out.root_cause,
                                "wind_y": round(wind_y, 3),
                                "motors": [round(float(m), 3) for m in state["motors"]],
                            }
                        )

        # Exchange lockstep FDM + RC packet with REAL Betaflight 2026.6.1 SITL
        sensor_buf.update(
            world_pos=world_pos,
            world_vel=world_vel,
            accel=imu_accel,
            gyro=imu_gyro,
            timestamp=t_s,
            copy=False,
        )
        fdm = sensor_buf.build_fdm()
        rc_pkt = RCPacket(timestamp=t_s)
        rc = state["rc_cmd"]
        rc_pkt.channels[0] = rc.roll
        rc_pkt.channels[1] = rc.pitch
        rc_pkt.channels[2] = rc.throttle
        rc_pkt.channels[3] = rc.yaw
        rc_pkt.channels[4] = rc.arm
        rc_pkt.channels[5] = rc.mode

        t_step0 = time.perf_counter_ns()
        try:
            motors = bridge.step(fdm, rc_pkt)
            state["motors"] = motors
        except TimeoutError:
            pass
        if tick % 80 == 0:
            state["step_wall_us"].append((time.perf_counter_ns() - t_step0) / 1000.0)

        ctx.write_component("drone.motor_command", state["motors"].astype(np.float64))

        if tick == max_ticks - 1:
            bridge.stop()
            ctx.stop_recipes()
            for p in stress_procs:
                p.terminate()

    # Run Elodin simulation!
    world.run(
        dynamics,
        simulation_rate=cfg.pid_rate,
        generate_real_time=True,
        max_ticks=max_ticks,
        post_step=post_step,
        db_path=db_path,
        interactive=interactive_editor,
    )

    for p in stress_procs:
        p.terminate()
        try:
            p.wait(timeout=1.0)
        except subprocess.TimeoutExpired:
            p.kill()
    bridge.stop()

    if bridge.step_count == 0:
        guard.close()
        return 0

    wall_s = time.monotonic() - state["t0_wall"]
    wall_impact = state["wall_impact_s"]
    alarm_s = state["first_alarm_s"]
    post_wake_s = state["post_wake_alarm_s"]
    lead_ms = (
        round((wall_impact - alarm_s) * 1000.0, 1)
        if (wall_impact is not None and alarm_s is not None)
        else None
    )
    post_wake_lead_ms = (
        round((wall_impact - post_wake_s) * 1000.0, 1)
        if (wall_impact is not None and post_wake_s is not None)
        else None
    )

    step_us_arr = np.array(state["step_wall_us"], dtype=np.float64) if state["step_wall_us"] else np.array([0.0])

    summary = {
        "provenance": "sitl_lockstep_measured",
        "betaflight_version": "2026.6.1 (6dbc4218)",
        "scenario_id": scenario_id,
        "fault_mode": fault_mode,
        "stall_start_s": stall_start_s,
        "stall_duration_ms": stall_duration_ms,
        "gust_force_n": gust_force_n,
        "mass_scale": mass_scale,
        "thrust_scale": thrust_scale,
        "noise_scale": noise_scale,
        "motor0_fault_scale": motor0_fault_scale,
        "arl_threshold_b": arl_b,
        "channels": {"ch1": en_ch1, "ch2": en_ch2, "ch3": en_ch3},
        "corridor_half_width_m": corridor_half_m,
        "sim_duration_s": duration_s,
        "wall_time_s": round(wall_s, 2),
        "sync_steps": int(bridge.step_count),
        "lockstep_rtt_us": {
            "p50": round(float(np.percentile(step_us_arr, 50)), 1),
            "p99": round(float(np.percentile(step_us_arr, 99)), 1),
            "max": round(float(np.max(step_us_arr)), 1),
        },
        "max_abs_y_m": round(state["max_abs_y_m"], 4),
        "corridor_breached": wall_impact is not None,
        "wall_impact_s": round(wall_impact, 4) if wall_impact is not None else None,
        "first_alarm_s": round(alarm_s, 4) if alarm_s is not None else None,
        "first_alarm_cause": state["first_alarm_cause"],
        "post_wake_alarm_s": round(post_wake_s, 4) if post_wake_s is not None else None,
        "reference_free_lead_time_ms": lead_ms,
        "post_wake_lead_time_ms": post_wake_lead_ms,
        "max_aoi_ms": round(state["max_aoi_ms"], 2),
        "max_aoi_excess_ms_s": round(state["max_aoi_excess_ms_s"], 2),
        "max_sr_wealth": round(state["max_sr_wealth"], 2),
        "max_plant_score": round(state["max_plant_score"], 3),
        "min_dsnr_outer": round(state["min_dsnr_outer"], 3),
        "filter_engaged_ticks": int(state["filter_engaged_ticks"]),
        "trace_hash_hex": f"0x{state['last_trace_hash']:016x}",
        "trace": state["trace_samples"],
    }

    print(
        f"[SITL:{scenario_id}] mode={fault_mode} stall={stall_duration_ms:.0f}ms "
        f"max|y|={summary['max_abs_y_m']:.3f}m breach={summary['corridor_breached']} "
        f"alarm={summary['first_alarm_s']}s ({summary['first_alarm_cause']}) "
        f"lead={lead_ms}ms aoi_max={summary['max_aoi_ms']}ms plant_max={summary['max_plant_score']} "
        f"steps={summary['sync_steps']} hash={summary['trace_hash_hex']}"
    )

    if result_json:
        out_p = Path(result_json)
        out_p.parent.mkdir(parents=True, exist_ok=True)
        out_p.write_text(json.dumps(summary, indent=2) + "\n")

    guard.close()
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
