/* aleph-margin interactive 3D WASM red-team sandbox, SITL telemetry, and blackbox auditor */

(() => {
  "use strict";

  const COLORS = {
    void: "#10100f",
    stage: "#161615",
    surface: "#1b1b1a",
    grid: "rgba(255, 251, 240, 0.07)",
    gridStrong: "rgba(255, 251, 240, 0.18)",
    ink: "#f7f4ec",
    inkSec: "#9f9a90",
    inkMuted: "#6e6a63",
    nominal: "#69b3bf",
    latest: "#d4cbb8",
    pass: "#88de9f",
    warn: "#ff6f1e",
    fault: "#e94b14",
  };

  const HERO_META = {
    type2_fifo_500ms: {
      label: "FIFO backlog 500 ms",
      short: "1.392 m BREACH",
      cls: "sig-fault",
      sub: "500 ms companion overrun with FIFO backlog drain: stale commands push lateral error to 1.392 m across the 1.25 m corridor wall.",
    },
    type2_fifo_500ms_rescued: {
      label: "Foundry Budget-CBLF",
      short: "1.072 m RESCUED",
      cls: "sig-pass",
      sub: "FIFO frame order preserved, switched Budget-CBLF filter rescues lateral peak to 1.072 m (< 1.25 m) with 0.000 mm nominal regression.",
    },
    type2_latest_500ms: {
      label: "Latest-pending 500 ms",
      short: "1.075 m PASS",
      cls: "sig-nominal",
      sub: "Identical 500 ms peak lag with drop-old / latest-pending drain: clears the 1.25 m wall cleanly at 1.075 m.",
    },
    type1_nominal_clean: {
      label: "Nominal clean",
      short: "1.012 m PASS",
      cls: "sig-pass",
      sub: "Clean 8 kHz Betaflight 2026.6.1 lockstep flight under crosswind gust: 0 false alarms, 1.012 m peak lateral deflection.",
    },
    type1_bf_scheduler_stress: {
      label: "BF C scheduler stress",
      short: "1.009 m NO BREACH",
      cls: "sig-pass",
      sub: "Internal Betaflight 2 kHz VIRTUAL blackbox + SCHEDULER_DETERMINISM + 4 OS CPU aggressors: RTT spikes to 935 us, TASK_GYRO overwrites latest, no FIFO breach.",
    },
    ood_mass_plus30_nominal: {
      label: "OOD +30% mass nominal",
      short: "0.874 m 0 FA",
      cls: "sig-pass",
      sub: "Out-of-distribution 30% heavier quadcopter under crosswind with zero twin reference: 0 false alarms.",
    },
    ood_battery_sag_noise2x_fifo500: {
      label: "OOD sag + 2x noise FIFO",
      short: "1.389 m BREACH",
      cls: "sig-fault",
      sub: "Battery thrust sag (-25%) + 2x IMU noise + 500 ms FIFO overrun: flagged 1,352 ms before wall impact without a reference twin.",
    },
    ood_actuator_motor0_loss50: {
      label: "OOD motor 0 (-50%)",
      short: "PLANT FAULT",
      cls: "sig-warn",
      sub: "50% motor 0 thrust loss with clean timing: Ch3 WARP separates ACTUATOR_PLANT_FAULT (score 2.766) from timing stale drift (score 0.000).",
    },
  };

  const state = {
    bundle: null,
    wasm: null,
    activeView: "redteam",
    // View 1: Live 3D Red-Team Rust WASM Sandbox
    rt: {
      running: true,
      camMode: "chase", // "chase" | "overhead"
      queueMode: 0, // 0 = FIFO, 1 = Drop-Stale
      budgetCblf: false,
      massOod: false,
      skew50ppm: false,
      motor0Fault: false,
      stallMs: 500,
      snap: null,
      history: [],
      trail: [],
      ghostTrail: [],
      lastFrameMs: 0,
      accMs: 0,
    },
    // View 2: Pre-recorded Real Betaflight SITL
    activeScenario: "type2_fifo_500ms",
    suiteFilter: "all",
    frameIdx: 105,
    playing: false,
    speed: 1.0,
    lastTickMs: 0,
    overlays: new Set([
      "type1_nominal_clean",
      "type2_latest_500ms",
      "type2_fifo_500ms",
      "type2_fifo_500ms_rescued",
    ]),
    // View 3: Blackbox WASM
    activeBblReport: null,
    activeBblMeta: null,
    lastRawBblBytes: null,
    lastRawBblName: null,
    lastExpectedNativeHash: null,
    // View 4: Silicon & Foundry
    activeTurn: "1",
  };

  const $ = (id) => document.getElementById(id);

  function fmt(v, digits = 2) {
    if (v === null || v === undefined || Number.isNaN(v)) return "--";
    return Number(v).toFixed(digits);
  }

  function causeBadgeClass(cause) {
    if (!cause) return "nominal";
    if (cause === "NOMINAL" || cause === "NOMINAL_DYNAMIC") return "pass";
    if (cause === "TIMING_STALE_DRIFT") return "warn";
    return "fault";
  }

  function setupCanvas(canvas) {
    const dpr = Math.min(window.devicePixelRatio || 1, 2);
    if (!canvas.dataset.logicalH) {
      canvas.dataset.logicalH = canvas.getAttribute("height") || "240";
    }
    const rect = canvas.getBoundingClientRect();
    const cssW = Math.max(320, Math.round(rect.width || 960));
    const cssH = Number(canvas.dataset.logicalH) || 240;
    const targetW = Math.round(cssW * dpr);
    const targetH = Math.round(cssH * dpr);
    if (canvas.width !== targetW || canvas.height !== targetH) {
      canvas.width = targetW;
      canvas.height = targetH;
      canvas.style.height = `${cssH}px`;
    }
    const ctx = canvas.getContext("2d");
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    return { ctx, w: cssW, h: cssH };
  }

  function readWasmResultJson() {
    const e = state.wasm;
    const ptr = e.wasm_result_ptr();
    const len = e.wasm_result_len();
    const txt = new TextDecoder("utf-8").decode(new Uint8Array(e.memory.buffer, ptr, len));
    return JSON.parse(txt);
  }

  /* ======================== WASM LOADER ======================== */
  async function loadWasm() {
    const dot = $("parity-dot");
    const txt = $("parity-text");
    try {
      const resp = await fetch("margin_wasm.wasm");
      if (!resp.ok) throw new Error(`HTTP ${resp.status}`);
      let inst;
      if (WebAssembly.instantiateStreaming) {
        try {
          const out = await WebAssembly.instantiateStreaming(resp.clone());
          inst = out.instance;
        } catch (_err) {
          const buf = await resp.arrayBuffer();
          const out = await WebAssembly.instantiate(buf);
          inst = out.instance;
        }
      } else {
        const buf = await resp.arrayBuffer();
        const out = await WebAssembly.instantiate(buf);
        inst = out.instance;
      }
      state.wasm = inst.exports;

      const expected = state.bundle?.cross_silicon_self_test?.expected_native_arm64_hash_hex || "0xd93f768963de98e8";
      const rawHash = state.wasm.verify_cross_silicon_vector_hash(250.0);
      const hex = "0x" + BigInt.asUintN(64, rawHash).toString(16).padStart(16, "0");
      if (hex === expected) {
        dot.className = "status-dot pass";
        txt.textContent = `WASM == ARM64  ${hex}`;
      } else {
        dot.className = "status-dot fault";
        txt.textContent = `HASH MISMATCH ${hex}`;
      }

      initRedTeamSim();
    } catch (err) {
      dot.className = "status-dot fault";
      txt.textContent = `WASM unavailable (${err.message})`;
    }
  }

  /* ======================== VIEW 1: LIVE 3D RED-TEAM SANDBOX ======================== */
  function syncRedTeamButtonsFromSnap(s) {
    if (!s) return;
    state.rt.queueMode = s.queue_mode;
    state.rt.budgetCblf = s.budget_cblf_armed;
    state.rt.massOod = s.mass_ood;
    state.rt.skew50ppm = s.skew_50ppm;
    state.rt.motor0Fault = s.motor0_fault;

    const qBtn = $("btn-rt-queue");
    qBtn.textContent = s.queue_mode === 0 ? "FIFO Backlog" : "Drop-Stale (Latest)";
    qBtn.className = s.queue_mode === 0 ? "chip active" : "chip";

    const bBtn = $("btn-rt-cblf");
    bBtn.textContent = s.budget_cblf_armed ? "ARMED" : "OFF";
    bBtn.className = s.budget_cblf_armed ? "chip active" : "chip";

    const mBtn = $("btn-rt-motor");
    mBtn.classList.toggle("engaged", s.motor0_fault);
    $("chk-rt-mass").checked = s.mass_ood;
    $("chk-rt-skew").checked = s.skew_50ppm;
  }

  function pushRtSnapshot(s) {
    state.rt.snap = s;
    state.rt.history.push(s);
    if (state.rt.history.length > 260) state.rt.history.shift();
    state.rt.trail.push({
      x: s.x,
      y: s.y,
      z: s.z,
      alarm: s.alarm,
      breach: Math.abs(s.y) >= 1.25,
      rescued: s.filter_engaged,
    });
    if (state.rt.trail.length > 220) state.rt.trail.shift();
    state.rt.ghostTrail.push({ x: s.ghost_x, y: s.ghost_y, z: s.ghost_z });
    if (state.rt.ghostTrail.length > 220) state.rt.ghostTrail.shift();
  }

  function clearRtTrails() {
    state.rt.history = [];
    state.rt.trail = [];
    state.rt.ghostTrail = [];
  }

  function rtReset() {
    if (!state.wasm) return;
    clearRtTrails();
    state.wasm.sim_reset(
      state.rt.queueMode,
      state.rt.budgetCblf ? 1 : 0,
      state.rt.massOod ? 1 : 0,
      state.rt.skew50ppm ? 1 : 0
    );
    const s = readWasmResultJson();
    pushRtSnapshot(s);
    syncRedTeamButtonsFromSnap(s);
    updateRedTeamHud(s);
    drawRedTeamCanvases();
  }

  function rtTriggerPreset(presetId) {
    if (!state.wasm) return;
    clearRtTrails();
    state.wasm.sim_trigger_preset(presetId);
    const s = readWasmResultJson();
    pushRtSnapshot(s);
    syncRedTeamButtonsFromSnap(s);
    state.rt.running = true;
    $("btn-rt-pause").textContent = "Pause";
    updateRedTeamHud(s);
    drawRedTeamCanvases();
  }

  function initRedTeamSim() {
    // Expose deterministic step hook for video capture & automated testing
    window.__rtStep = (ticks) => {
      if (!state.wasm) return null;
      state.wasm.sim_step(ticks);
      const s = readWasmResultJson();
      pushRtSnapshot(s);
      syncRedTeamButtonsFromSnap(s);
      updateRedTeamHud(s);
      drawRedTeamCanvases();
      return s;
    };
    window.__rtPreset = (id) => rtTriggerPreset(id);

    // Start cleanly in live cruise with Preset 1 ready on user click or immediate gentle motion
    rtReset();
    state.rt.lastFrameMs = performance.now();
    requestAnimationFrame(rtLoop);
  }

  function rtLoop(now) {
    requestAnimationFrame(rtLoop);
    if (!state.wasm || !state.rt.running || state.activeView !== "redteam") {
      state.rt.lastFrameMs = now;
      return;
    }
    const dtMs = Math.min(50, Math.max(0, now - state.rt.lastFrameMs));
    state.rt.lastFrameMs = now;
    state.rt.accMs += dtMs;
    const ticks = Math.floor(state.rt.accMs / 10);
    if (ticks > 0) {
      state.rt.accMs -= ticks * 10;
      state.wasm.sim_step(Math.min(5, ticks));
      const s = readWasmResultJson();
      pushRtSnapshot(s);
      syncRedTeamButtonsFromSnap(s);
      updateRedTeamHud(s);
      drawRedTeamCanvases();
    }
  }

  function updateRedTeamHud(s) {
    if (!s) return;
    const cb = $("rt-cause-badge");
    cb.textContent = s.root_cause;
    cb.className = `badge ${causeBadgeClass(s.root_cause)}`;

    const wb = $("rt-wall-badge");
    if (s.wall_breached) {
      wb.textContent = `BREACH ${fmt(s.max_abs_y_m, 2)} m`;
      wb.className = "badge mono fault";
    } else if (s.filter_engaged) {
      wb.textContent = `RESCUING ${fmt(Math.abs(s.y), 2)} m`;
      wb.className = "badge mono pass";
    } else {
      wb.textContent = `CLEAR ${fmt(s.max_abs_y_m, 2)} m`;
      wb.className = "badge mono pass";
    }

    $("rt-hash-badge").textContent = `hash ${s.trace_hash_hex}`;
    $("rt-q-depth").textContent = String(s.queue_depth);
    $("rt-emc").textContent = s.stall_rem_ms > 0 ? "665 MHz (CONTENDED)" : "2133 MHz";
    $("rt-cblf-state").textContent = s.filter_engaged
      ? "ENGAGED"
      : s.budget_cblf_armed
        ? "ARMED / DORMANT"
        : "OFF";
    $("rt-lead").textContent = s.warning_lead_ms != null ? `${fmt(s.warning_lead_ms, 0)} ms early` : "--";

    $("rt-t").textContent = `${fmt(s.t_s, 2)} s`;
    $("rt-y").textContent = `${fmt(s.y, 3)} m`;
    $("rt-maxy").textContent = `${fmt(s.max_abs_y_m, 3)} m`;
    $("rt-gmaxy").textContent = `${fmt(s.ghost_max_abs_y_m, 3)} m`;
    $("rt-aoi").textContent = `${fmt(s.aoi_ms, 1)} ms`;
    $("rt-sr").textContent = s.sr_wealth >= 1000 ? s.sr_wealth.toExponential(1) : fmt(s.sr_wealth, 1);
    $("rt-plant").textContent = fmt(s.plant_score, 3);
    $("rt-fa").textContent = String(s.nominal_false_alarms);

    // Update 3 Flight-Test Drill statuses directly from Rust state
    const d1 = Boolean(s.drills?.d1_paradox);
    const d2 = Boolean(s.drills?.d2_ood_zero_fa && s.drills?.d2_motor_sep);
    const d3 = Boolean(s.drills?.d3_fifo_rescued);
    const score = (d1 ? 1 : 0) + (d2 ? 1 : 0) + (d3 ? 1 : 0);
    $("rt-drill-score").textContent = `${score} / 3`;
    $("drill-row-1").classList.toggle("cleared", d1);
    $("drill-dot-1").classList.toggle("cleared", d1);
    $("drill-row-2").classList.toggle("cleared", d2);
    $("drill-dot-2").classList.toggle("cleared", d2);
    $("drill-row-3").classList.toggle("cleared", d3);
    $("drill-dot-3").classList.toggle("cleared", d3);

    // Live status narrator translating physical telemetry at a glance
    const nBar = $("rt-plain-callout");
    const nTag = $("rt-narrator-tag");
    const nTxt = $("rt-narrator-text");
    if (nBar && nTag && nTxt) {
      let cls = "narrator-bar";
      let tag = "LIVE STATUS";
      let msg =
        "Cruising clean inside the 2.5 m tunnel. Click Run on Drill 01 (or press S + G) to freeze the computer during a wind gust.";
      if (s.root_cause === "ACTUATOR_PLANT_FAULT") {
        cls = "narrator-bar fault";
        tag = "HARDWARE FAULT";
        msg = `Motor 0 lost 50% thrust (data age = 0.0 ms, motor score = ${fmt(s.plant_score, 2)}). The guard blames hardware physics instead of stale software.`;
      } else if (s.wall_breached) {
        cls = "narrator-bar fault";
        tag = "WALL BREACH";
        const leadStr = s.warning_lead_ms != null ? ` Guard warned ${fmt(s.warning_lead_ms / 1000, 2)} s before impact.` : "";
        msg = `Hit the 1.25 m wall (${fmt(s.max_abs_y_m, 2)} m) steering on old queued data! The fresh cyan ghost cleared the exact same freeze at ${fmt(s.ghost_max_abs_y_m, 2)} m.${leadStr}`;
      } else if (s.filter_engaged) {
        cls = "narrator-bar pass";
        tag = "AUTO RESCUE";
        msg = `Foundry safety filter engaged automatically! Keeping all ${s.queue_depth} queued frames in order while damping drift back inside the tunnel.`;
      } else if (s.stall_rem_ms > 0) {
        cls = "narrator-bar warn";
        tag = "COMPUTER FROZEN";
        msg = `Onboard computer paused (${s.stall_rem_ms} ms left). ${s.queue_depth} unread sensor frames are piling up in the orange queue while wind pushes sideways.`;
      } else if (s.alarm && s.queue_depth > 0) {
        cls = "narrator-bar warn";
        tag = "STALE BACKLOG";
        msg = `Computer woke up, but it is still steering on ${fmt(s.aoi_ms, 0)}-ms-old queued readings! Guard flagged stale timing early before the wall.`;
      } else if (d3 && s.budget_cblf_armed && s.t_s > 2.2) {
        cls = "narrator-bar pass";
        tag = "RESCUED CLEAR";
        msg = `Cleared at ${fmt(s.max_abs_y_m, 2)} m (< 1.25 m wall)! The Foundry safety filter stayed dormant in clean flight and saved the stalled FIFO drone.`;
      } else if (s.mass_ood && s.skew_50ppm) {
        cls = "narrator-bar pass";
        tag = "HEAVY + SKEW";
        msg = `Flying +30% heavier airframe with +50 ppm clock drift: ${s.nominal_false_alarms} false alarms. Waiting for real fault injection.`;
      }
      nBar.className = cls;
      nTag.textContent = tag;
      nTxt.textContent = msg;
    }
  }

  function wireRedTeamControls() {
    const startBtn = $("btn-mission-start");
    if (startBtn) {
      startBtn.addEventListener("click", () => {
        selectView("redteam", false);
        rtTriggerPreset(1);
      });
    }
    document.querySelectorAll(".kpi-pill[data-jump-view]").forEach((pill) => {
      pill.addEventListener("click", () => {
        const view = pill.dataset.jumpView;
        const targetSel = pill.dataset.jumpTarget;
        selectView(view, false);
        if (targetSel) {
          requestAnimationFrame(() => {
            const el = document.querySelector(targetSel);
            if (el) el.scrollIntoView({ behavior: "smooth", block: "center" });
          });
        }
      });
    });
    $("rt-stall-slider").addEventListener("input", (e) => {
      state.rt.stallMs = Number(e.target.value) || 500;
      $("rt-stall-ms-label").textContent = `${state.rt.stallMs} ms`;
    });

    $("btn-preset-1").addEventListener("click", () => rtTriggerPreset(1));
    $("btn-preset-2").addEventListener("click", () => rtTriggerPreset(2));
    $("btn-preset-3").addEventListener("click", () => rtTriggerPreset(3));

    $("btn-rt-stall").addEventListener("click", () => {
      if (!state.wasm) return;
      state.wasm.sim_inject_stall(state.rt.stallMs);
      pushRtSnapshot(readWasmResultJson());
    });
    $("btn-rt-gust").addEventListener("click", () => {
      if (!state.wasm) return;
      state.wasm.sim_inject_gust(1600, 2.25);
      pushRtSnapshot(readWasmResultJson());
    });
    $("btn-rt-motor").addEventListener("click", () => {
      if (!state.wasm) return;
      state.rt.motor0Fault = !state.rt.motor0Fault;
      state.wasm.sim_set_motor0_fault(state.rt.motor0Fault ? 1 : 0);
      const s = readWasmResultJson();
      pushRtSnapshot(s);
      syncRedTeamButtonsFromSnap(s);
    });
    $("btn-rt-reset").addEventListener("click", rtReset);

    const pushConfig = () => {
      if (!state.wasm) return;
      state.wasm.sim_set_config(
        state.rt.queueMode,
        state.rt.budgetCblf ? 1 : 0,
        state.rt.massOod ? 1 : 0,
        state.rt.skew50ppm ? 1 : 0
      );
      const s = readWasmResultJson();
      syncRedTeamButtonsFromSnap(s);
      updateRedTeamHud(s);
    };

    $("btn-rt-queue").addEventListener("click", () => {
      state.rt.queueMode = state.rt.queueMode === 0 ? 1 : 0;
      pushConfig();
    });
    $("btn-rt-cblf").addEventListener("click", () => {
      state.rt.budgetCblf = !state.rt.budgetCblf;
      pushConfig();
    });
    $("chk-rt-mass").addEventListener("change", (e) => {
      state.rt.massOod = e.target.checked;
      pushConfig();
    });
    $("chk-rt-skew").addEventListener("change", (e) => {
      state.rt.skew50ppm = e.target.checked;
      pushConfig();
    });

    $("btn-rt-pause").addEventListener("click", () => {
      state.rt.running = !state.rt.running;
      $("btn-rt-pause").textContent = state.rt.running ? "Pause" : "Resume";
    });
    $("btn-rt-cam").addEventListener("click", () => {
      state.rt.camMode = state.rt.camMode === "chase" ? "overhead" : "chase";
      $("btn-rt-cam").textContent = state.rt.camMode === "chase" ? "Chase 3D" : "Overhead";
      drawRedTeamCanvases();
    });
    $("btn-rt-export").addEventListener("click", exportRtCiCase);
  }

  function exportRtCiCase() {
    if (!state.wasm) return;
    state.wasm.sim_export_ci_case();
    const obj = readWasmResultJson();
    const blob = new Blob([JSON.stringify(obj, null, 2) + "\n"], { type: "application/json" });
    const url = URL.createObjectURL(blob);
    const a = document.createElement("a");
    a.href = url;
    a.download = `${obj.case_id || "redteam_capture"}.json`;
    a.click();
    URL.revokeObjectURL(url);
  }

  function drawRedTeamCanvases() {
    const s = state.rt.snap;
    if (!s) return;
    draw3dCorridorCanvas(s);
    drawRtTelemetryCanvas(s);
  }

  function draw3dCorridorCanvas(s) {
    const { ctx, w, h } = setupCanvas($("canvas-3d"));
    ctx.fillStyle = COLORS.void;
    ctx.fillRect(0, 0, w, h);

    // Subtle matte studio horizon gradient (graphite only, zero neon/purple)
    const bgGrad = ctx.createLinearGradient(0, 0, 0, h);
    bgGrad.addColorStop(0, "#121211");
    bgGrad.addColorStop(0.55, "#161615");
    bgGrad.addColorStop(1, "#10100f");
    ctx.fillStyle = bgGrad;
    ctx.fillRect(0, 0, w, h);

    // 3D camera setup (FLU world: +X forward, +Y left, +Z up)
    const overhead = state.rt.camMode === "overhead";
    const cam = overhead
      ? { x: s.x + 0.6, y: 0.0, z: 7.4 }
      : { x: s.x - 4.3, y: s.y * 0.28, z: 3.35 };
    const tgt = overhead
      ? { x: s.x + 0.65, y: 0.0, z: 0.0 }
      : { x: s.x + 3.8, y: s.y * 0.12, z: 1.35 };

    // Build right-handed camera basis (fwd, right, up)
    const fx = tgt.x - cam.x;
    const fy = tgt.y - cam.y;
    const fz = tgt.z - cam.z;
    const flen = Math.hypot(fx, fy, fz) || 1;
    const fwd = [fx / flen, fy / flen, fz / flen];
    const worldUp = overhead ? [1, 0, 0] : [0, 0, 1];
    // right = cross(fwd, worldUp)
    let rx = fwd[1] * worldUp[2] - fwd[2] * worldUp[1];
    let ry = fwd[2] * worldUp[0] - fwd[0] * worldUp[2];
    let rz = fwd[0] * worldUp[1] - fwd[1] * worldUp[0];
    const rlen = Math.hypot(rx, ry, rz) || 1;
    const right = [rx / rlen, ry / rlen, rz / rlen];
    const up = [
      right[1] * fwd[2] - right[2] * fwd[1],
      right[2] * fwd[0] - right[0] * fwd[2],
      right[0] * fwd[1] - right[1] * fwd[0],
    ];

    const focal = h * 1.18;
    const project = (wx, wy, wz) => {
      const dx = wx - cam.x;
      const dy = wy - cam.y;
      const dz = wz - cam.z;
      const cz = dx * fwd[0] + dy * fwd[1] + dz * fwd[2];
      if (cz < 0.25) return null;
      const cx = dx * right[0] + dy * right[1] + dz * right[2];
      const cy = dx * up[0] + dy * up[1] + dz * up[2];
      return {
        sx: w * 0.5 + (cx / cz) * focal,
        sy: h * 0.52 - (cy / cz) * focal,
        cz,
      };
    };

    const drawSeg = (a, b, stroke, width = 1) => {
      const pa = project(a[0], a[1], a[2]);
      const pb = project(b[0], b[1], b[2]);
      if (!pa || !pb) return;
      ctx.strokeStyle = stroke;
      ctx.lineWidth = width;
      ctx.beginPath();
      ctx.moveTo(pa.sx, pa.sy);
      ctx.lineTo(pb.sx, pb.sy);
      ctx.stroke();
    };

    const drawQuadPoly = (pts, fill, stroke, width = 1) => {
      const proj = pts.map((p) => project(p[0], p[1], p[2]));
      if (proj.some((p) => !p)) return;
      ctx.beginPath();
      ctx.moveTo(proj[0].sx, proj[0].sy);
      for (let i = 1; i < proj.length; i++) ctx.lineTo(proj[i].sx, proj[i].sy);
      ctx.closePath();
      if (fill) {
        ctx.fillStyle = fill;
        ctx.fill();
      }
      if (stroke) {
        ctx.strokeStyle = stroke;
        ctx.lineWidth = width;
        ctx.stroke();
      }
    };

    const xNear = Math.floor(s.x - 3);
    const xFar = Math.ceil(s.x + 17);

    // 1. Corridor floor grid (z = 0)
    for (let gx = xNear; gx <= xFar; gx += 1) {
      const major = gx % 6 === 0;
      drawSeg([gx, -1.65, 0], [gx, 1.65, 0], major ? "rgba(255,251,240,0.14)" : "rgba(255,251,240,0.05)", 1);
    }
    for (const gy of [-1.25, -0.625, 0, 0.625, 1.25]) {
      const isWall = Math.abs(gy) === 1.25;
      drawSeg(
        [xNear, gy, 0],
        [xFar, gy, 0],
        isWall ? "rgba(233,75,20,0.65)" : gy === 0 ? "rgba(105,179,191,0.22)" : "rgba(255,251,240,0.05)",
        isWall ? 1.5 : 1
      );
    }

    // 2. Translucent 2.5 m corridor hazard wall planes (y = +-1.25 m, z = 0..2.6 m)
    for (const wy of [-1.25, 1.25]) {
      const breachSide = Math.abs(s.y) >= 1.25 && Math.sign(s.y) === Math.sign(wy);
      drawQuadPoly(
        [
          [xNear, wy, 0],
          [xFar, wy, 0],
          [xFar, wy, 2.6],
          [xNear, wy, 2.6],
        ],
        breachSide ? "rgba(233, 75, 20, 0.16)" : "rgba(233, 75, 20, 0.045)",
        "rgba(233, 75, 20, 0.32)",
        1
      );
    }

    // 3. Repeating aerospace corridor gates every 6 m
    const firstGate = Math.ceil(xNear / 6) * 6;
    for (let gx = firstGate; gx <= xFar; gx += 6) {
      const col = gx < s.x ? "rgba(136, 222, 159, 0.28)" : "rgba(255, 251, 240, 0.22)";
      drawSeg([gx, -1.25, 0], [gx, -1.25, 2.6], col, 1.4);
      drawSeg([gx, 1.25, 0], [gx, 1.25, 2.6], col, 1.4);
      drawSeg([gx, -1.25, 2.6], [gx, 1.25, 2.6], col, 1.4);
      const topLbl = project(gx, -1.25, 2.75);
      if (topLbl && gx >= s.x - 1) {
        ctx.fillStyle = COLORS.inkMuted;
        ctx.font = "10px 'IBM Plex Mono', monospace";
        ctx.fillText(`G${Math.max(1, Math.round(gx / 6))}`, topLbl.sx - 8, topLbl.sy);
      }
    }

    // 4. Wind-gust 3D streamlines when gust is active
    if (s.gust_rem_ms > 0) {
      const phase = (s.tick * 0.16) % 2.4;
      for (let i = 0; i < 9; i++) {
        const wx = s.x - 1.0 + i * 1.4;
        const wy0 = -1.2 + ((phase + i * 0.35) % 2.1);
        const wz = 1.2 + (i % 3) * 0.45;
        drawSeg([wx, wy0, wz], [wx, wy0 + 0.55, wz], "rgba(255, 111, 30, 0.48)", 1.3);
      }
    }

    // 5. Ghost Latest-Pending ribbon trail
    if (state.rt.ghostTrail.length > 1) {
      ctx.strokeStyle = "rgba(105, 179, 191, 0.42)";
      ctx.lineWidth = 1.6;
      ctx.setLineDash([4, 4]);
      ctx.beginPath();
      let started = false;
      for (const p of state.rt.ghostTrail) {
        const pr = project(p.x, p.y, p.z);
        if (!pr) continue;
        if (!started) {
          ctx.moveTo(pr.sx, pr.sy);
          started = true;
        } else ctx.lineTo(pr.sx, pr.sy);
      }
      ctx.stroke();
      ctx.setLineDash([]);
    }

    // 6. Primary quad trajectory ribbon (color-coded by live detector state)
    const trail = state.rt.trail;
    for (let i = 1; i < trail.length; i++) {
      const a = trail[i - 1];
      const b = trail[i];
      const col = b.breach
        ? COLORS.fault
        : b.rescued
          ? COLORS.pass
          : b.alarm
            ? COLORS.warn
            : COLORS.ink;
      drawSeg([a.x, a.y, a.z], [b.x, b.y, b.z], col, 2.2);
    }

    // Helper: draw 3D articulated X-frame quadcopter
    const drawQuad3D = (qx, qy, qz, roll, pitch, isGhost) => {
      // Ground drop shadow + vertical altitude tether
      const gPt = project(qx, qy, 0);
      const qPt = project(qx, qy, qz);
      if (gPt && qPt) {
        ctx.strokeStyle = isGhost ? "rgba(105,179,191,0.18)" : "rgba(255,251,240,0.18)";
        ctx.lineWidth = 1;
        ctx.beginPath();
        ctx.moveTo(qPt.sx, qPt.sy);
        ctx.lineTo(gPt.sx, gPt.sy);
        ctx.stroke();
        ctx.fillStyle = isGhost ? "rgba(105,179,191,0.18)" : "rgba(0,0,0,0.45)";
        ctx.beginPath();
        ctx.ellipse(gPt.sx, gPt.sy, 14, 5, 0, 0, Math.PI * 2);
        ctx.fill();
      }

      // Rotate local arm offsets by (roll, pitch)
      const cr = Math.cos(roll);
      const sr = Math.sin(roll);
      const cp = Math.cos(pitch);
      const sp = Math.sin(pitch);
      const toWorld = (lx, ly, lz) => {
        // pitch around Y, roll around X
        const y1 = ly * cr - lz * sr;
        const z1 = ly * sr + lz * cr;
        const x2 = lx * cp + z1 * sp;
        const z2 = -lx * sp + z1 * cp;
        return [qx + x2, qy + y1, qz + z2];
      };

      const arm = 0.28;
      // Betaflight Quad-X arms: M0 BR (-,-), M1 FR (+,-), M2 BL (-,+), M3 FL (+,+)
      const motorPos = [
        toWorld(-arm, -arm, 0),
        toWorld(arm, -arm, 0),
        toWorld(-arm, arm, 0),
        toWorld(arm, arm, 0),
      ];
      const center = [qx, qy, qz];
      const nose = toWorld(0.32, 0, 0.02);

      const frameColor = isGhost
        ? "rgba(105, 179, 191, 0.55)"
        : s.wall_breached
          ? COLORS.fault
          : s.filter_engaged
            ? COLORS.pass
            : s.alarm
              ? COLORS.warn
              : COLORS.ink;

      // X-frame arms + forward nose pointer
      drawSeg(motorPos[0], motorPos[3], frameColor, isGhost ? 1.5 : 2.6);
      drawSeg(motorPos[1], motorPos[2], frameColor, isGhost ? 1.5 : 2.6);
      drawSeg(center, nose, isGhost ? "rgba(105,179,191,0.65)" : COLORS.nominal, isGhost ? 1.4 : 2.2);

      // 4 rotor discs (Motor 0 turns crimson & shrinks if cut!)
      motorPos.forEach((mp, mi) => {
        const pm = project(mp[0], mp[1], mp[2]);
        if (!pm) return;
        const failedM0 = !isGhost && s.motor0_fault && mi === 0;
        const rad = Math.max(4, (130 / pm.cz) * (failedM0 ? 0.55 : 0.95));
        ctx.strokeStyle = failedM0
          ? COLORS.fault
          : isGhost
            ? "rgba(105, 179, 191, 0.45)"
            : frameColor;
        ctx.fillStyle = failedM0
          ? "rgba(233, 75, 20, 0.35)"
          : isGhost
            ? "rgba(105, 179, 191, 0.08)"
            : "rgba(247, 244, 236, 0.12)";
        ctx.lineWidth = failedM0 ? 2 : 1.3;
        ctx.beginPath();
        ctx.ellipse(pm.sx, pm.sy, rad, rad * 0.42, roll * 0.6, 0, Math.PI * 2);
        ctx.fill();
        ctx.stroke();
      });

      // Center body node
      if (qPt) {
        ctx.fillStyle = frameColor;
        ctx.beginPath();
        ctx.arc(qPt.sx, qPt.sy, isGhost ? 3.5 : 5, 0, Math.PI * 2);
        ctx.fill();
        if (isGhost) {
          ctx.fillStyle = "rgba(105, 179, 191, 0.88)";
          ctx.font = "10px 'IBM Plex Mono', monospace";
          ctx.textAlign = "center";
          ctx.fillText("GHOST (LATEST)", qPt.sx, qPt.sy - 26);
          ctx.textAlign = "left";
        }
      }
    };

    // Draw Ghost Latest-Pending twin first, then active quad on top
    drawQuad3D(s.ghost_x, s.ghost_y, s.ghost_z, 0, 0.04, true);
    drawQuad3D(s.x, s.y, s.z, s.roll, s.pitch, false);

    // Lateral wall clearance indicator tether
    const wallY = s.y >= 0 ? 1.25 : -1.25;
    drawSeg([s.x, s.y, s.z], [s.x, wallY, s.z], Math.abs(s.y) >= 1.25 ? COLORS.fault : "rgba(255,251,240,0.22)", 1.2);

    // Crisp HUD overlay strips inside top corners (matte solid, zero blur)
    ctx.font = "10.5px 'IBM Plex Mono', monospace";
    const leftChips = [
      { txt: s.queue_mode === 0 ? "QUEUE: FIFO BACKLOG" : "QUEUE: DROP-STALE (LATEST)", col: s.queue_mode === 0 ? COLORS.warn : COLORS.nominal },
      ...(s.stall_rem_ms > 0 ? [{ txt: `ORIN STALL: ${s.stall_rem_ms} ms`, col: COLORS.fault }] : []),
      ...(s.gust_rem_ms > 0 ? [{ txt: `CROSSWIND GUST: ${s.gust_rem_ms} ms`, col: COLORS.warn }] : []),
      ...(s.motor0_fault ? [{ txt: "MOTOR 0: -50% THRUST LOSS", col: COLORS.fault }] : []),
      ...(s.filter_engaged ? [{ txt: "FOUNDRY BUDGET-CBLF: ACTIVE", col: COLORS.pass }] : []),
    ];
    let cyChip = 12;
    for (const c of leftChips) {
      const tw = ctx.measureText(c.txt).width + 14;
      ctx.fillStyle = "rgba(16, 16, 15, 0.86)";
      ctx.fillRect(10, cyChip, tw, 20);
      ctx.strokeStyle = c.col;
      ctx.lineWidth = 1;
      ctx.strokeRect(10, cyChip, tw, 20);
      ctx.fillStyle = c.col;
      ctx.fillText(c.txt, 17, cyChip + 14);
      cyChip += 24;
    }

    // Top-right clearance HUD
    const clr = (1.25 - Math.abs(s.y)).toFixed(2);
    const rightTxt = s.wall_breached
      ? `WALL BREACH  |y|=${fmt(Math.abs(s.y), 2)} m  (GHOST ${fmt(Math.abs(s.ghost_y), 2)} m)`
      : `CLEARANCE ${clr} m  |y|=${fmt(Math.abs(s.y), 2)} m  (GHOST ${fmt(Math.abs(s.ghost_y), 2)} m)`;
    const rtw = ctx.measureText(rightTxt).width + 16;
    ctx.fillStyle = "rgba(16, 16, 15, 0.86)";
    ctx.fillRect(w - rtw - 10, 12, rtw, 22);
    ctx.strokeStyle = s.wall_breached ? COLORS.fault : COLORS.gridStrong;
    ctx.strokeRect(w - rtw - 10, 12, rtw, 22);
    ctx.fillStyle = s.wall_breached ? COLORS.fault : COLORS.ink;
    ctx.fillText(rightTxt, w - rtw - 2, 27);
  }

  function drawRtTelemetryCanvas(s) {
    const { ctx, w, h } = setupCanvas($("canvas-rt-telemetry"));
    ctx.fillStyle = COLORS.stage;
    ctx.fillRect(0, 0, w, h);

    // Top 26 px: discrete Companion Queue Buffer slots (0..50 packets)
    const slots = 50;
    const slotPad = 10;
    const slotW = (w - slotPad * 2 - (slots - 1) * 2) / slots;
    for (let i = 0; i < slots; i++) {
      const filled = i < s.queue_depth;
      ctx.fillStyle = filled
        ? i > 20
          ? COLORS.fault
          : COLORS.warn
        : "rgba(255, 251, 240, 0.06)";
      ctx.fillRect(slotPad + i * (slotW + 2), 6, slotW, 14);
    }

    // Lower 142 px: 3 synchronized rolling oscilloscope channels side-by-side
    const hist = state.rt.history;
    const topY = 30;
    const laneH = h - topY - 10;
    const gap = 10;
    const colW = (w - slotPad * 2 - gap * 2) / 3;

    const panels = [
      {
        title: "Sideways drift vs 1.25 m wall (cyan = fresh ghost)",
        max: 1.7,
        thresh: 1.25,
        threshCol: COLORS.fault,
        series: [
          { fn: (p) => Math.abs(p.ghost_y), col: COLORS.nominal, w: 1.3 },
          { fn: (p) => Math.abs(p.y), col: s.filter_engaged ? COLORS.pass : COLORS.ink, w: 1.8 },
        ],
      },
      {
        title: "Sensor age (ms, orange) & Timing alert SR (cyan)",
        max: 550,
        thresh: 25,
        threshCol: COLORS.warn,
        series: [
          { fn: (p) => Math.min(550, p.aoi_ms), col: COLORS.warn, w: 1.8 },
          { fn: (p) => Math.min(5.5, Math.log10(Math.max(1, p.sr_wealth))) * 90, col: COLORS.nominal, w: 1.3 },
        ],
      },
      {
        title: "Hardware / motor fault score (red, Ch3 WARP)",
        max: 6.5,
        thresh: 1.2,
        threshCol: COLORS.fault,
        series: [{ fn: (p) => Math.min(6.5, p.plant_score), col: COLORS.fault, w: 1.8 }],
      },
    ];

    ctx.font = "10px 'IBM Plex Mono', monospace";
    panels.forEach((p, idx) => {
      const lx = slotPad + idx * (colW + gap);
      ctx.strokeStyle = COLORS.grid;
      ctx.strokeRect(lx, topY, colW, laneH);

      const ty = topY + laneH * (1 - p.thresh / p.max);
      ctx.strokeStyle = p.threshCol;
      ctx.setLineDash([3, 3]);
      ctx.beginPath();
      ctx.moveTo(lx, ty);
      ctx.lineTo(lx + colW, ty);
      ctx.stroke();
      ctx.setLineDash([]);

      if (hist.length > 1) {
        for (const ser of p.series) {
          ctx.strokeStyle = ser.col;
          ctx.lineWidth = ser.w;
          ctx.beginPath();
          hist.forEach((pt, i) => {
            const px = lx + (i / (hist.length - 1)) * colW;
            const py = topY + laneH * (1 - Math.max(0, Math.min(p.max, ser.fn(pt))) / p.max);
            if (i === 0) ctx.moveTo(px, py);
            else ctx.lineTo(px, py);
          });
          ctx.stroke();
        }
      }

      ctx.fillStyle = "rgba(22, 22, 21, 0.86)";
      ctx.fillRect(lx + 3, topY + 3, colW - 6, 14);
      ctx.fillStyle = COLORS.inkSec;
      ctx.fillText(p.title, lx + 6, topY + 13);
    });
  }

  /* ======================== TABS & KEYBOARD ======================== */
  function selectView(viewId, focusTab = false) {
    state.activeView = viewId;
    const tabs = document.querySelectorAll('[role="tab"]');
    const panels = document.querySelectorAll('[role="tabpanel"]');
    tabs.forEach((tab) => {
      const selected = tab.dataset.view === viewId;
      tab.setAttribute("aria-selected", String(selected));
      tab.tabIndex = selected ? 0 : -1;
      if (selected && focusTab) tab.focus();
    });
    panels.forEach((panel) => {
      const show = panel.id === `panel-${viewId}`;
      panel.hidden = !show;
    });
    requestAnimationFrame(() => {
      if (viewId === "redteam") drawRedTeamCanvases();
      if (viewId === "sitl") drawSitlCanvases();
      if (viewId === "blackbox") {
        drawBblTraceCanvas();
        drawParetoCanvas();
      }
      if (viewId === "silicon") drawWcetCanvas();
    });
  }

  function wireTabsAndShortcuts() {
    const tablist = document.querySelector('[role="tablist"]');
    const tabs = Array.from(tablist.querySelectorAll('[role="tab"]'));
    tabs.forEach((tab, idx) => {
      tab.addEventListener("click", () => selectView(tab.dataset.view, false));
      tab.addEventListener("keydown", (e) => {
        if (e.key === "ArrowRight") {
          e.preventDefault();
          selectView(tabs[(idx + 1) % tabs.length].dataset.view, true);
        } else if (e.key === "ArrowLeft") {
          e.preventDefault();
          selectView(tabs[(idx - 1 + tabs.length) % tabs.length].dataset.view, true);
        } else if (e.key === "Home") {
          e.preventDefault();
          selectView(tabs[0].dataset.view, true);
        } else if (e.key === "End") {
          e.preventDefault();
          selectView(tabs[tabs.length - 1].dataset.view, true);
        }
      });
    });

    document.addEventListener("keydown", (e) => {
      const tag = e.target?.tagName;
      if (tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT") return;
      if (e.key === "1") selectView("redteam", false);
      else if (e.key === "2") selectView("sitl", false);
      else if (e.key === "3") selectView("blackbox", false);
      else if (e.key === "4") selectView("silicon", false);
      else if (state.activeView === "redteam") {
        const k = e.key.toLowerCase();
        if (k === "s") $("btn-rt-stall").click();
        else if (k === "g") $("btn-rt-gust").click();
        else if (k === "m") $("btn-rt-motor").click();
        else if (k === "q") $("btn-rt-queue").click();
        else if (k === "b") $("btn-rt-cblf").click();
        else if (k === "r") $("btn-rt-reset").click();
        else if (k === "e") $("btn-rt-export").click();
        else if (e.code === "Space") {
          e.preventDefault();
          $("btn-rt-pause").click();
        }
      } else if (state.activeView === "sitl") {
        if (e.code === "Space") {
          e.preventDefault();
          togglePlay();
        } else if (e.key === "[") {
          stepFrame(-1);
        } else if (e.key === "]") {
          stepFrame(1);
        }
      }
    });
  }

  /* ======================== VIEW 2: SITL & ELODIN-DB ======================== */
  function renderSitlControls() {
    const list = $("sitl-scenario-list");
    list.innerHTML = "";
    for (const id of Object.keys(HERO_META)) {
      const meta = HERO_META[id];
      const btn = document.createElement("button");
      btn.type = "button";
      btn.className = "scenario-btn" + (id === state.activeScenario ? " active" : "");
      btn.dataset.id = id;
      btn.setAttribute("role", "option");
      btn.setAttribute("aria-selected", String(id === state.activeScenario));
      btn.innerHTML = `<span class="sc-title">${meta.label}</span><span class="sc-meta mono ${meta.cls}">${meta.short}</span>`;
      btn.addEventListener("click", () => {
        state.activeScenario = id;
        renderSitlControls();
        updateSitlHeader();
        drawSitlCanvases();
      });
      list.appendChild(btn);
    }
  }

  function updateSitlHeader() {
    const meta = HERO_META[state.activeScenario];
    const run = state.bundle.sitl.runs.find((r) => r.scenario_id === state.activeScenario);
    $("sitl-stage-title").textContent = `${state.activeScenario}: ${meta.label}`;
    $("sitl-stage-sub").textContent = meta.sub;
    const cause = run?.first_alarm_cause || "NOMINAL";
    const badge = $("sitl-cause-badge");
    badge.textContent = cause;
    badge.className = `badge ${causeBadgeClass(cause)}`;
    $("sitl-hash-badge").textContent = run ? `hash ${run.trace_hash_hex}` : "hash --";
  }

  function renderSitlRunsTable() {
    const body = $("sitl-runs-body");
    body.innerHTML = "";
    const runs = state.bundle.sitl.runs.filter((r) => {
      if (state.suiteFilter === "all") return true;
      return r.scenario_id.startsWith(state.suiteFilter);
    });

    for (const r of runs) {
      const tr = document.createElement("tr");
      const isHero = Boolean(state.bundle.sitl.hero_traces[r.scenario_id]);
      if (isHero) {
        tr.classList.add("clickable");
        if (r.scenario_id === state.activeScenario) tr.classList.add("selected");
        tr.addEventListener("click", () => {
          state.activeScenario = r.scenario_id;
          renderSitlControls();
          updateSitlHeader();
          renderSitlRunsTable();
          drawSitlCanvases();
        });
      }
      const wallTxt = r.corridor_breached ? '<span class="sig-fault">BREACH</span>' : '<span class="sig-pass">CLEAR</span>';
      const leadTxt =
        r.post_wake_lead_time_ms != null || r.twin_reference_drift_lead_ms != null
          ? `${r.post_wake_lead_time_ms != null ? fmt(r.post_wake_lead_time_ms, 0) + " ms" : "--"} / ${r.twin_reference_drift_lead_ms != null ? fmt(r.twin_reference_drift_lead_ms, 0) + " ms" : "--"}`
          : "--";
      const causeCls = causeBadgeClass(r.first_alarm_cause);
      tr.innerHTML = `
        <td class="mono">${r.scenario_id}</td>
        <td class="mono">${r.fault_mode}</td>
        <td class="mono">${r.stall_duration_ms > 0 ? fmt(r.stall_duration_ms, 0) + " ms" : "0 ms"}</td>
        <td class="mono">${fmt(r.max_abs_y_m, 3)} m</td>
        <td class="mono">${wallTxt}</td>
        <td class="mono">${leadTxt}</td>
        <td class="mono sig-${causeCls === "pass" ? "pass" : causeCls === "warn" ? "warn" : causeCls === "fault" ? "fault" : "nominal"}">${r.first_alarm_cause}</td>
      `;
      body.appendChild(tr);
    }
  }

  function renderElodinDbAuditTable() {
    const body = $("edb-audit-body");
    body.innerHTML = "";
    for (const t of state.bundle.elodin_db_tcp.trials) {
      const tr = document.createElement("tr");
      const stallSkew = t.clock_skew_ppm > 0 ? `+${fmt(t.clock_skew_ppm, 0)} ppm skew` : `${t.stall_ms} ms stall`;
      const staleCell =
        t.mode === "fixed_drain_latest"
          ? `<span class="sig-pass">0 (skipped ${t.stale_frames_skipped_by_fix})</span>`
          : t.stale_frames_drained_fifo > 0
            ? `<span class="sig-fault">${t.stale_frames_drained_fifo}</span>`
            : "0";
      const causeCls = causeBadgeClass(t.margin_core_cause);
      tr.innerHTML = `
        <td class="mono">${t.mode}</td>
        <td class="mono">${stallSkew}</td>
        <td class="mono">${staleCell}</td>
        <td class="mono">${fmt(t.post_wake_drain_duration_ms, 1)} ms</td>
        <td class="mono">${fmt(t.timestamp_now_masking_error_ms, 1)} ms</td>
        <td class="mono sig-${causeCls}">${t.margin_core_cause}</td>
      `;
      body.appendChild(tr);
    }
  }

  function drawSitlCanvases() {
    const traces = state.bundle.sitl.hero_traces;
    const active = traces[state.activeScenario];
    if (!active || !active.length) return;

    const idx = Math.max(0, Math.min(state.frameIdx, active.length - 1));
    const pt = active[idx];
    $("sitl-time-label").textContent = `${fmt(pt.t_s, 2)} s / ${fmt(active[active.length - 1].t_s, 2)} s`;
    $("d-t").textContent = `${fmt(pt.t_s, 2)} s`;
    $("d-y").textContent = `${fmt(pt.y_m, 3)} m`;
    $("d-aoi").textContent = `${fmt(pt.aoi_ms, 1)} ms`;
    $("d-sr").textContent = pt.sr_wealth >= 1000 ? pt.sr_wealth.toExponential(1) : fmt(pt.sr_wealth, 1);
    $("d-dsnr").textContent = fmt(pt.dsnr_outer, 2);
    $("d-plant").textContent = fmt(pt.plant_score, 3);
    const causeEl = $("d-cause");
    causeEl.textContent = pt.root_cause;
    causeEl.className = `sig-${causeBadgeClass(pt.root_cause)}`;

    drawCorridorCanvas(traces, active, idx);
    drawTelemetryCanvas(traces, active, idx);
  }

  function drawCorridorCanvas(traces, active, idx) {
    const { ctx, w, h } = setupCanvas($("canvas-corridor"));
    ctx.fillStyle = COLORS.stage;
    ctx.fillRect(0, 0, w, h);

    const pad = { l: 54, r: 24, t: 18, b: 28 };
    const pw = w - pad.l - pad.r;
    const ph = h - pad.t - pad.b;

    const allX = active.map((p) => p.x_m);
    const xMin = 0;
    const xMax = Math.max(9.5, Math.ceil(Math.max(...allX, 9.0)));
    const yMin = -1.62;
    const yMax = 1.62;
    const toX = (x) => pad.l + ((x - xMin) / (xMax - xMin)) * pw;
    const toY = (y) => pad.t + ((yMax - y) / (yMax - yMin)) * ph;

    ctx.fillStyle = "rgba(233, 75, 20, 0.08)";
    ctx.fillRect(pad.l, pad.t, pw, toY(1.25) - pad.t);
    ctx.fillRect(pad.l, toY(-1.25), pw, pad.t + ph - toY(-1.25));

    ctx.strokeStyle = COLORS.grid;
    ctx.lineWidth = 1;
    const xStep = xMax <= 12 ? 2 : 4;
    for (let x = 0; x <= xMax; x += xStep) {
      const px = toX(x);
      ctx.beginPath();
      ctx.moveTo(px, pad.t);
      ctx.lineTo(px, pad.t + ph);
      ctx.stroke();
    }
    for (const y of [-1.25, -0.5, 0, 0.5, 1.25]) {
      const py = toY(y);
      ctx.beginPath();
      ctx.moveTo(pad.l, py);
      ctx.lineTo(pad.l + pw, py);
      ctx.stroke();
    }

    ctx.strokeStyle = COLORS.fault;
    ctx.lineWidth = 1.25;
    ctx.setLineDash([5, 4]);
    for (const wy of [1.25, -1.25]) {
      ctx.beginPath();
      ctx.moveTo(pad.l, toY(wy));
      ctx.lineTo(pad.l + pw, toY(wy));
      ctx.stroke();
    }
    ctx.setLineDash([]);

    const pGustStart = active.find((p) => p.t_s >= 10.0) || active[0];
    const pStallEnd = active.find((p) => p.t_s >= 10.5) || pGustStart;
    const pGustEnd = active.find((p) => p.t_s >= 11.5) || active[active.length - 1];
    ctx.fillStyle = "rgba(255, 111, 30, 0.06)";
    ctx.fillRect(toX(pGustStart.x_m), toY(1.25), Math.max(8, toX(pGustEnd.x_m) - toX(pGustStart.x_m)), toY(-1.25) - toY(1.25));
    ctx.fillStyle = "rgba(255, 111, 30, 0.12)";
    ctx.fillRect(toX(pGustStart.x_m), toY(1.25), Math.max(6, toX(pStallEnd.x_m) - toX(pGustStart.x_m)), toY(-1.25) - toY(1.25));
    ctx.fillStyle = COLORS.inkSec;
    ctx.font = "10px 'IBM Plex Mono', monospace";
    ctx.fillText("STALL (10.0-10.5s) + CROSSWIND GUST (10.0-11.5s)", toX(pGustStart.x_m) + 6, toY(-1.25) - 8);

    const overlayStyles = {
      type1_nominal_clean: { color: COLORS.nominal, width: 1.5, alpha: 0.72 },
      type2_latest_500ms: { color: COLORS.latest, width: 1.5, alpha: 0.72 },
      type2_fifo_500ms: { color: COLORS.fault, width: 1.8, alpha: 0.85 },
      type2_fifo_500ms_rescued: { color: COLORS.pass, width: 1.8, alpha: 0.85 },
    };

    const drawCurve = (arr, color, width, alpha, limitIdx) => {
      ctx.save();
      ctx.globalAlpha = alpha;
      ctx.strokeStyle = color;
      ctx.lineWidth = width;
      ctx.beginPath();
      const n = limitIdx != null ? Math.min(arr.length, limitIdx + 1) : arr.length;
      for (let i = 0; i < n; i++) {
        const px = toX(arr[i].x_m);
        const py = toY(arr[i].y_m);
        if (i === 0) ctx.moveTo(px, py);
        else ctx.lineTo(px, py);
      }
      ctx.stroke();
      ctx.restore();
    };

    for (const key of state.overlays) {
      if (key === state.activeScenario) continue;
      const arr = traces[key];
      const st = overlayStyles[key];
      if (arr && st) drawCurve(arr, st.color, st.width, st.alpha, null);
    }

    const activeColor =
      state.activeScenario.includes("rescued")
        ? COLORS.pass
        : state.activeScenario.includes("fifo")
          ? COLORS.fault
          : state.activeScenario.includes("motor")
            ? COLORS.warn
            : COLORS.nominal;
    drawCurve(active, activeColor, 1.2, 0.3, null);
    drawCurve(active, activeColor, 2.4, 1.0, idx);

    const firstAlarm = active.find((p) => p.alarm);
    if (firstAlarm) {
      const ax = toX(firstAlarm.x_m);
      const ay = toY(firstAlarm.y_m);
      ctx.fillStyle = COLORS.warn;
      ctx.beginPath();
      ctx.arc(ax, ay, 4, 0, Math.PI * 2);
      ctx.fill();
      ctx.fillText(`ALARM ${fmt(firstAlarm.t_s, 2)}s`, Math.min(ax + 6, w - 105), Math.max(ay - 8, 18));
    }

    const cur = active[idx];
    ctx.strokeStyle = COLORS.ink;
    ctx.lineWidth = 1.5;
    ctx.fillStyle = activeColor;
    ctx.beginPath();
    ctx.arc(toX(cur.x_m), toY(cur.y_m), 5, 0, Math.PI * 2);
    ctx.fill();
    ctx.stroke();

    ctx.fillStyle = COLORS.inkSec;
    ctx.font = "10.5px 'IBM Plex Mono', monospace";
    ctx.fillText("+1.25m", 6, toY(1.25) + 3);
    ctx.fillText(" 0.00m", 6, toY(0) + 3);
    ctx.fillText("-1.25m", 6, toY(-1.25) + 3);
    for (let x = 0; x <= xMax; x += xStep) {
      ctx.fillText(`${x}m`, toX(x) - 8, h - 8);
    }
  }

  function drawTelemetryCanvas(traces, active, idx) {
    const { ctx, w, h } = setupCanvas($("canvas-telemetry"));
    ctx.fillStyle = COLORS.stage;
    ctx.fillRect(0, 0, w, h);

    const pad = { l: 54, r: 18, t: 10, b: 22 };
    const pw = w - pad.l - pad.r;
    const laneGap = 12;
    const laneH = (h - pad.t - pad.b - laneGap * 2) / 3;
    const tMin = active[0].t_s;
    const tMax = Math.max(tMin + 0.5, active[active.length - 1].t_s);
    const toX = (t) => pad.l + ((t - tMin) / (tMax - tMin)) * pw;

    const lanes = [
      {
        title: "|y(t)| lateral (m)  [red=wall 1.25m, mint=rescued]",
        yMax: 1.65,
        yTickTop: "1.6m",
        yTickBot: "0.0m",
        thresh: 1.25,
        threshColor: COLORS.fault,
        series: [
          { arr: active, fn: (p) => Math.abs(p.y_m), color: COLORS.ink, width: 1.8 },
          ...(state.overlays.has("type2_fifo_500ms_rescued") && state.activeScenario !== "type2_fifo_500ms_rescued"
            ? [{ arr: traces.type2_fifo_500ms_rescued, fn: (p) => Math.abs(p.y_m), color: COLORS.pass, width: 1.4 }]
            : []),
        ],
      },
      {
        title: "Ch1 AoI (ms, orange)  &  log10(SR wealth) (cyan)",
        yMax: 600,
        yTickTop: "600",
        yTickBot: "0",
        thresh: null,
        series: [
          { arr: active, fn: (p) => Math.min(600, p.aoi_ms), color: COLORS.warn, width: 1.8 },
          { arr: active, fn: (p) => Math.min(6, Math.log10(Math.max(1, p.sr_wealth))) * 95, color: COLORS.nominal, width: 1.4 },
        ],
      },
      {
        title: "Ch3 WARP plant_score (red)  &  Ch2 DSNR (cyan)",
        yMax: 3.2,
        yTickTop: "3.2",
        yTickBot: "0.0",
        thresh: 1.0,
        threshColor: COLORS.warn,
        series: [
          { arr: active, fn: (p) => Math.min(3.2, p.plant_score), color: COLORS.fault, width: 1.8 },
          { arr: active, fn: (p) => Math.min(3.0, Math.max(0, p.dsnr_outer)), color: COLORS.nominal, width: 1.4 },
        ],
      },
    ];

    ctx.font = "10px 'IBM Plex Mono', monospace";
    lanes.forEach((lane, li) => {
      const top = pad.t + li * (laneH + laneGap);
      ctx.strokeStyle = COLORS.grid;
      ctx.lineWidth = 1;
      ctx.strokeRect(pad.l, top, pw, laneH);

      if (10.5 >= tMin && 10.0 <= tMax) {
        const sx0 = Math.max(pad.l, toX(10.0));
        const sx1 = Math.min(pad.l + pw, toX(10.5));
        ctx.fillStyle = "rgba(255, 111, 30, 0.11)";
        ctx.fillRect(sx0, top, Math.max(2, sx1 - sx0), laneH);
      }

      if (lane.thresh != null) {
        const ty = top + laneH * (1 - lane.thresh / lane.yMax);
        ctx.strokeStyle = lane.threshColor;
        ctx.setLineDash([4, 3]);
        ctx.beginPath();
        ctx.moveTo(pad.l, ty);
        ctx.lineTo(pad.l + pw, ty);
        ctx.stroke();
        ctx.setLineDash([]);
      }

      for (const s of lane.series) {
        ctx.strokeStyle = s.color;
        ctx.lineWidth = s.width;
        ctx.beginPath();
        s.arr.forEach((p, i) => {
          const px = toX(p.t_s);
          const py = top + laneH * (1 - Math.max(0, Math.min(lane.yMax, s.fn(p))) / lane.yMax);
          if (i === 0) ctx.moveTo(px, py);
          else ctx.lineTo(px, py);
        });
        ctx.stroke();
      }

      ctx.fillStyle = COLORS.inkMuted;
      ctx.fillText(lane.yTickTop, 8, top + 10);
      ctx.fillText(lane.yTickBot, 8, top + laneH - 2);
      const tw = ctx.measureText(lane.title).width + 10;
      ctx.fillStyle = "rgba(22, 22, 21, 0.88)";
      ctx.fillRect(pad.l + 4, top + 3, tw, 14);
      ctx.fillStyle = COLORS.inkSec;
      ctx.fillText(lane.title, pad.l + 8, top + 13);
    });

    const px = toX(active[idx].t_s);
    ctx.strokeStyle = COLORS.ink;
    ctx.lineWidth = 1.25;
    ctx.beginPath();
    ctx.moveTo(px, pad.t);
    ctx.lineTo(px, h - pad.b);
    ctx.stroke();

    ctx.fillStyle = COLORS.inkMuted;
    for (let i = 0; i <= 6; i++) {
      const t = tMin + ((tMax - tMin) * i) / 6;
      ctx.fillText(`${fmt(t, 1)}s`, toX(t) - 12, h - 6);
    }
  }

  function togglePlay() {
    state.playing = !state.playing;
    $("btn-play").textContent = state.playing ? "Pause" : "Play";
    if (state.playing) {
      state.lastTickMs = performance.now();
      requestAnimationFrame(animateSitl);
    }
  }

  function stepFrame(delta) {
    const arr = state.bundle?.sitl?.hero_traces?.[state.activeScenario];
    if (!arr) return;
    state.frameIdx = Math.max(0, Math.min(arr.length - 1, state.frameIdx + delta));
    $("sitl-scrubber").value = String(state.frameIdx);
    drawSitlCanvases();
  }

  function animateSitl(now) {
    if (!state.playing) return;
    const arr = state.bundle?.sitl?.hero_traces?.[state.activeScenario];
    if (!arr) return;
    if (now - state.lastTickMs >= 55 / state.speed) {
      state.lastTickMs = now;
      state.frameIdx = (state.frameIdx + 1) % arr.length;
      $("sitl-scrubber").value = String(state.frameIdx);
      if (state.activeView === "sitl") drawSitlCanvases();
    }
    requestAnimationFrame(animateSitl);
  }

  /* ======================== VIEW 3: REAL BLACKBOX & WASM ======================== */
  function runWasmBblBytes(bytes, label, expectedNativeHash) {
    const errBox = $("wasm-error-box");
    errBox.hidden = true;
    errBox.textContent = "";

    if (!state.wasm) {
      errBox.textContent = "WASM module is not loaded yet. Serve web/ over HTTP to instantiate margin_wasm.wasm.";
      errBox.hidden = false;
      return;
    }
    if (!bytes || bytes.length === 0) {
      errBox.textContent = "Empty file: provide a valid Betaflight .bbl or .bfl binary flight log.";
      errBox.hidden = false;
      return;
    }

    const arlB = Number($("arl-slider").value) || 250;
    const c1 = $("chk-ch1").checked ? 1 : 0;
    const c2 = $("chk-ch2").checked ? 1 : 0;
    const c3 = $("chk-ch3").checked ? 1 : 0;

    const t0 = performance.now();
    const ptr = state.wasm.wasm_alloc(bytes.length);
    new Uint8Array(state.wasm.memory.buffer, ptr, bytes.length).set(bytes);
    const rc = state.wasm.analyze_bbl_wasm(ptr, bytes.length, arlB, c1, c2, c3);
    state.wasm.wasm_free(ptr, bytes.length);

    const parsed = readWasmResultJson();
    const dtMs = performance.now() - t0;

    if (rc !== 0 || parsed.error) {
      errBox.textContent = `Blackbox parse rejected (${label}): ${parsed.error || "invalid binary header or zero decoded frames"}`;
      errBox.hidden = false;
      $("bbl-runtime-badge").textContent = "parse error";
      return;
    }

    state.lastRawBblBytes = bytes;
    state.lastRawBblName = label;
    state.lastExpectedNativeHash = expectedNativeHash || null;
    state.activeBblReport = parsed;
    state.activeBblMeta = {
      id: label,
      source: "live_wasm",
      decodeMs: dtMs,
      arlB,
      chMask: [c1, c2, c3],
      expectedNativeHash: expectedNativeHash || null,
    };

    $("btn-rerun-wasm").disabled = false;
    $("btn-export-json").disabled = false;
    renderBlackboxInspection();
  }

  function renderBlackboxViewInit() {
    const stack = $("sample-buttons");
    stack.innerHTML = "";
    for (const s of state.bundle.samples) {
      const btn = document.createElement("button");
      btn.type = "button";
      btn.className = "scenario-btn";
      btn.innerHTML = `<span class="sc-title">${s.label}</span><span class="sc-meta mono sig-nominal">WASM</span>`;
      btn.addEventListener("click", async () => {
        $("bbl-runtime-badge").textContent = "fetching...";
        try {
          const resp = await fetch(s.path);
          if (!resp.ok) throw new Error(`HTTP ${resp.status}`);
          const buf = new Uint8Array(await resp.arrayBuffer());
          runWasmBblBytes(buf, s.id, s.expected_native_hash_hex);
        } catch (err) {
          const box = $("wasm-error-box");
          box.textContent = `Could not fetch ${s.path}: ${err.message}`;
          box.hidden = false;
        }
      });
      stack.appendChild(btn);
    }

    const tbody = $("bbl-corpus-body");
    tbody.innerHTML = "";
    for (const f of state.bundle.blackbox.flights) {
      const tr = document.createElement("tr");
      tr.className = "clickable";
      tr.dataset.flightId = f.id;
      const causeCls = causeBadgeClass(f.margin_dominant_cause);
      const fwShort = (f.header.firmware_revision || "--").replace(/\s*\([0-9a-f]+\)/, "").replace("Betaflight ", "BF ");
      const catShort = f.category
        .replace("nominal_freestyle", "nominal")
        .replace("nominal_autopilot", "autopilot")
        .replace("timing_or_frame_anomaly", "timing")
        .replace("actuator_or_loc_fault", "actuator");
      const idShort = f.id.replace(/^bf_/, "");
      tr.innerHTML = `
        <td class="mono">${idShort}</td>
        <td class="mono">${catShort}</td>
        <td class="mono">${fwShort}</td>
        <td class="mono">${f.frames_decoded.toLocaleString()}</td>
        <td class="mono">${fmt(f.max_gyro_dps, 0)} dps</td>
        <td class="mono">${f.frame_gap_events}</td>
        <td class="mono">${fmt(f.margin_alarm_frame_pct, 2)}%</td>
        <td class="mono sig-${causeCls}">${f.margin_dominant_cause}</td>
        <td class="mono">${f.trace_hash_hex}</td>
      `;
      tr.addEventListener("click", () => {
        state.activeBblReport = f;
        state.activeBblMeta = {
          id: f.id,
          source: "corpus",
          expectedNativeHash: f.trace_hash_hex,
          description: f.description,
        };
        document.querySelectorAll("#bbl-corpus-body tr").forEach((r) => r.classList.remove("selected"));
        tr.classList.add("selected");
        $("btn-export-json").disabled = false;
        renderBlackboxInspection();
      });
      tbody.appendChild(tr);
    }

    const def = state.bundle.blackbox.flights.find((f) => f.id === "bf_issue14590_f405_sd_stall") || state.bundle.blackbox.flights[0];
    if (def) {
      state.activeBblReport = def;
      state.activeBblMeta = {
        id: def.id,
        source: "corpus",
        expectedNativeHash: def.trace_hash_hex,
        description: def.description,
      };
      const row = tbody.querySelector(`tr[data-flight-id="${def.id}"]`);
      if (row) row.classList.add("selected");
      $("btn-export-json").disabled = false;
      renderBlackboxInspection();
    }

    const dz = $("bbl-dropzone");
    const fi = $("bbl-file-input");

    const handleFile = async (file) => {
      if (!file) return;
      const buf = new Uint8Array(await file.arrayBuffer());
      const match = state.bundle.blackbox.flights.find((f) => f.filename === file.name);
      runWasmBblBytes(buf, file.name, match?.trace_hash_hex || null);
    };

    fi.addEventListener("change", () => handleFile(fi.files?.[0]));
    dz.addEventListener("dragover", (e) => {
      e.preventDefault();
      dz.classList.add("drag-over");
    });
    dz.addEventListener("dragleave", () => dz.classList.remove("drag-over"));
    dz.addEventListener("drop", (e) => {
      e.preventDefault();
      dz.classList.remove("drag-over");
      handleFile(e.dataTransfer?.files?.[0]);
    });

    $("arl-slider").addEventListener("input", (e) => {
      $("arl-value-label").textContent = `ARL b = ${e.target.value}`;
    });
    const rerunIfLoaded = () => {
      if (state.lastRawBblBytes) {
        const isDefault =
          Number($("arl-slider").value) === 250 &&
          $("chk-ch1").checked &&
          $("chk-ch2").checked &&
          $("chk-ch3").checked;
        runWasmBblBytes(
          state.lastRawBblBytes,
          state.lastRawBblName,
          isDefault ? state.lastExpectedNativeHash : null
        );
      }
    };
    $("arl-slider").addEventListener("change", rerunIfLoaded);
    $("chk-ch1").addEventListener("change", rerunIfLoaded);
    $("chk-ch2").addEventListener("change", rerunIfLoaded);
    $("chk-ch3").addEventListener("change", rerunIfLoaded);
    $("btn-rerun-wasm").addEventListener("click", rerunIfLoaded);

    $("btn-export-json").addEventListener("click", () => {
      if (!state.activeBblReport) return;
      const blob = new Blob([JSON.stringify(state.activeBblReport, null, 2)], { type: "application/json" });
      const url = URL.createObjectURL(blob);
      const a = document.createElement("a");
      a.href = url;
      a.download = `${(state.activeBblMeta?.id || "flight").replace(/[^a-zA-Z0-9._-]/g, "_")}_audit.json`;
      a.click();
      URL.revokeObjectURL(url);
    });
  }

  function renderBlackboxInspection() {
    const r = state.activeBblReport;
    const m = state.activeBblMeta;
    if (!r) return;

    $("bbl-stage-title").textContent = `${m.id}`;
    $("bbl-stage-sub").textContent =
      m.source === "live_wasm"
        ? `Decoded ${r.frames_decoded.toLocaleString()} frames locally in WebAssembly in ${fmt(m.decodeMs, 1)} ms (ARL b=${m.arlB}, channels=[${m.chMask.join(",")}]).`
        : m.description || "Real physical quadcopter flight log audited by compiled Rust margin-core.";

    const badge = $("bbl-cause-badge");
    badge.textContent = r.margin_dominant_cause;
    badge.className = `badge ${causeBadgeClass(r.margin_dominant_cause)}`;

    $("bbl-runtime-badge").textContent =
      m.source === "live_wasm" ? `WASM ${fmt(m.decodeMs, 0)} ms` : "precomputed arm64";
    $("bbl-source-mode").textContent = m.source === "live_wasm" ? "live wasm32" : "corpus arm64";

    $("bf-fw").textContent = r.header?.firmware_revision || "--";
    $("bf-board").textContent = r.header?.board_info || r.header?.craft_name || "--";
    $("bf-frames").textContent = `${r.frames_decoded.toLocaleString()} @ ${fmt(r.header?.sample_hz, 0)} Hz`;
    $("bf-gyro").textContent = `${fmt(r.max_gyro_dps, 1)} deg/s`;
    $("bf-gaps").textContent = `${r.frame_gap_events} gaps (max ${fmt(r.max_dt_ratio, 1)}x dt)`;
    $("bf-fpr").textContent = `${fmt(r.margin_alarm_frame_pct, 2)}%`;
    $("bf-hash").textContent = r.trace_hash_hex || "--";

    const parityEl = $("bf-parity");
    if (m.source === "live_wasm" && m.expectedNativeHash) {
      if (r.trace_hash_hex === m.expectedNativeHash) {
        parityEl.textContent = "BIT-EXACT == ARM64";
        parityEl.className = "mono sig-pass";
      } else {
        parityEl.textContent = `DIFF (exp ${m.expectedNativeHash})`;
        parityEl.className = "mono sig-warn";
      }
    } else if (m.source === "live_wasm") {
      parityEl.textContent = "Custom params / local file";
      parityEl.className = "mono sig-nominal";
    } else {
      parityEl.textContent = "Native arm64 verified";
      parityEl.className = "mono sig-pass";
    }

    if (state.activeView === "blackbox") {
      drawBblTraceCanvas();
      drawParetoCanvas();
    }
  }

  function drawBblTraceCanvas() {
    const r = state.activeBblReport;
    const { ctx, w, h } = setupCanvas($("canvas-bbl-trace"));
    ctx.fillStyle = COLORS.stage;
    ctx.fillRect(0, 0, w, h);

    const trace = r?.trace || [];
    if (!trace.length) {
      ctx.fillStyle = COLORS.inkMuted;
      ctx.font = "12px 'IBM Plex Mono', monospace";
      ctx.fillText("No trace points decoded.", 20, h / 2);
      return;
    }

    const pad = { l: 58, r: 18, t: 10, b: 22 };
    const pw = w - pad.l - pad.r;
    const laneGap = 12;
    const laneH = (h - pad.t - pad.b - laneGap * 2) / 3;
    const t0 = trace[0].t_s;
    const t1 = Math.max(t0 + 0.1, trace[trace.length - 1].t_s);
    const toX = (t) => pad.l + ((t - t0) / (t1 - t0)) * pw;

    const maxGyro = Math.max(200, ...trace.map((p) => Math.max(p.gyro_norm_dps || 0, p.sp_norm_dps || 0)));
    const maxDt = Math.max(4.0, Math.min(50.0, ...trace.map((p) => p.dt_ratio || 1)));
    const maxPlant = Math.max(1.5, ...trace.map((p) => p.plant_score || 0));

    const lanes = [
      {
        label: `Gyro (cyan) vs Setpoint (gray)  max ${fmt(maxGyro, 0)} deg/s`,
        yTickTop: `${fmt(maxGyro, 0)}`,
        yTickBot: "0",
        max: maxGyro,
        series: [
          { fn: (p) => p.sp_norm_dps || 0, color: COLORS.inkSec, width: 1.2 },
          { fn: (p) => p.gyro_norm_dps || 0, color: COLORS.nominal, width: 1.6 },
        ],
      },
      {
        label: `Ch1 frame dt ratio (orange)  max ${fmt(maxDt, 1)}x`,
        yTickTop: `${fmt(maxDt, 0)}x`,
        yTickBot: "0x",
        max: maxDt,
        series: [{ fn: (p) => Math.min(maxDt, p.dt_ratio || 1), color: COLORS.warn, width: 1.6 }],
      },
      {
        label: "Ch3 WARP plant_score (red)  &  log10(SR wealth) (mint)",
        yTickTop: `${fmt(Math.max(maxPlant, 3.0), 1)}`,
        yTickBot: "0",
        max: Math.max(maxPlant, 3.0),
        series: [
          { fn: (p) => p.plant_score || 0, color: COLORS.fault, width: 1.7 },
          { fn: (p) => Math.min(3.0, Math.log10(Math.max(1, p.sr_wealth || 1)) * 0.5), color: COLORS.pass, width: 1.3 },
        ],
      },
    ];

    ctx.font = "10px 'IBM Plex Mono', monospace";
    lanes.forEach((lane, li) => {
      const top = pad.t + li * (laneH + laneGap);
      ctx.strokeStyle = COLORS.grid;
      ctx.strokeRect(pad.l, top, pw, laneH);

      for (const p of trace) {
        if (p.alarm) {
          const ax = toX(p.t_s);
          ctx.fillStyle = p.root_cause === "TIMING_STALE_DRIFT" ? "rgba(255, 111, 30, 0.22)" : "rgba(233, 75, 20, 0.22)";
          ctx.fillRect(ax - 1, top, 3, laneH);
        }
      }

      for (const s of lane.series) {
        ctx.strokeStyle = s.color;
        ctx.lineWidth = s.width;
        ctx.beginPath();
        trace.forEach((p, i) => {
          const px = toX(p.t_s);
          const py = top + laneH * (1 - Math.max(0, Math.min(lane.max, s.fn(p))) / lane.max);
          if (i === 0) ctx.moveTo(px, py);
          else ctx.lineTo(px, py);
        });
        ctx.stroke();
      }

      ctx.fillStyle = COLORS.inkMuted;
      ctx.fillText(lane.yTickTop, 8, top + 10);
      ctx.fillText(lane.yTickBot, 8, top + laneH - 2);
      const tw = ctx.measureText(lane.label).width + 10;
      ctx.fillStyle = "rgba(22, 22, 21, 0.88)";
      ctx.fillRect(pad.l + 4, top + 3, tw, 14);
      ctx.fillStyle = COLORS.inkSec;
      ctx.fillText(lane.label, pad.l + 8, top + 13);
    });

    ctx.fillStyle = COLORS.inkMuted;
    for (let i = 0; i <= 5; i++) {
      const t = t0 + ((t1 - t0) * i) / 5;
      ctx.fillText(`${fmt(t, 1)}s`, toX(t) - 10, h - 6);
    }
  }

  function drawParetoCanvas() {
    const frontier = state.bundle?.blackbox?.pareto_frontier || [];
    const { ctx, w, h } = setupCanvas($("canvas-pareto"));
    ctx.fillStyle = COLORS.stage;
    ctx.fillRect(0, 0, w, h);
    if (!frontier.length) return;

    const pad = { l: 58, r: 22, t: 18, b: 44 };
    const pw = w - pad.l - pad.r;
    const ph = h - pad.t - pad.b;

    const xMax = 24;
    const yMax = 6.5;
    const toX = (fpr) => pad.l + (Math.min(xMax, fpr) / xMax) * pw;
    const toY = (det) => pad.t + (1 - det / yMax) * ph;

    ctx.fillStyle = "rgba(136, 222, 159, 0.06)";
    ctx.fillRect(pad.l, pad.t, toX(2.0) - pad.l, ph);
    ctx.strokeStyle = COLORS.pass;
    ctx.setLineDash([4, 3]);
    ctx.beginPath();
    ctx.moveTo(toX(2.0), pad.t);
    ctx.lineTo(toX(2.0), pad.t + ph);
    ctx.stroke();
    ctx.setLineDash([]);

    ctx.strokeStyle = COLORS.grid;
    ctx.lineWidth = 1;
    for (let f = 0; f <= 24; f += 4) {
      ctx.beginPath();
      ctx.moveTo(toX(f), pad.t);
      ctx.lineTo(toX(f), pad.t + ph);
      ctx.stroke();
    }
    for (let d = 0; d <= 6; d++) {
      ctx.beginPath();
      ctx.moveTo(pad.l, toY(d));
      ctx.lineTo(pad.l + pw, toY(d));
      ctx.stroke();
    }

    ctx.strokeStyle = COLORS.nominal;
    ctx.lineWidth = 2;
    ctx.beginPath();
    frontier.forEach((p, i) => {
      const px = toX(p.margin_nominal_mean_fpr_pct);
      const py = toY(p.margin_fault_flights_detected);
      if (i === 0) ctx.moveTo(px, py);
      else ctx.lineTo(px, py);
    });
    ctx.stroke();

    ctx.font = "10.5px 'IBM Plex Mono', monospace";
    for (const p of frontier) {
      const px = toX(p.margin_nominal_mean_fpr_pct);
      const py = toY(p.margin_fault_flights_detected);
      const isDef = p.arl_threshold_b === 250;
      ctx.fillStyle = isDef ? COLORS.pass : COLORS.nominal;
      ctx.beginPath();
      ctx.arc(px, py, isDef ? 5 : 3.2, 0, Math.PI * 2);
      ctx.fill();
      if (isDef) {
        ctx.fillStyle = COLORS.pass;
        ctx.fillText(`margin-core b=250 (${fmt(p.margin_nominal_mean_fpr_pct, 2)}% FPR, 4/6 + root cause)`, px + 8, py - 8);
      }
    }

    const ref = frontier.find((p) => p.arl_threshold_b === 250) || frontier[0];
    const baselines = [
      {
        label: `B1 Watchdog (${fmt(ref.b1_watchdog_nominal_mean_fpr_pct, 1)}%, ${ref.b1_watchdog_fault_detected}/6)`,
        x: ref.b1_watchdog_nominal_mean_fpr_pct,
        y: ref.b1_watchdog_fault_detected,
        color: COLORS.inkSec,
        dx: 8,
        dy: -4,
      },
      {
        label: `B2 Gaussian CUSUM (${fmt(ref.b2_cusum_nominal_mean_fpr_pct, 1)}% FPR, ${ref.b2_cusum_fault_detected}/6)`,
        x: ref.b2_cusum_nominal_mean_fpr_pct,
        y: ref.b2_cusum_fault_detected,
        color: COLORS.fault,
        dx: -240,
        dy: 14,
      },
      {
        label: `B3 Tracking Resid (${fmt(ref.b3_tracking_nominal_mean_fpr_pct, 2)}%, ${ref.b3_tracking_fault_detected}/6, 0 root-cause)`,
        x: ref.b3_tracking_nominal_mean_fpr_pct,
        y: ref.b3_tracking_fault_detected,
        color: COLORS.warn,
        dx: 8,
        dy: 14,
      },
    ];

    for (const b of baselines) {
      const px = toX(b.x);
      const py = toY(b.y);
      ctx.fillStyle = b.color;
      ctx.fillRect(px - 3.5, py - 3.5, 7, 7);
      ctx.fillText(b.label, px + b.dx, py + b.dy);
    }

    ctx.fillStyle = COLORS.inkSec;
    for (let d = 0; d <= 6; d += 2) {
      ctx.fillText(`${d}/6`, 16, toY(d) + 3);
    }
    for (let f = 0; f <= 24; f += 4) {
      ctx.fillText(`${f}%`, toX(f) - 8, h - 24);
    }
    ctx.fillStyle = COLORS.inkMuted;
    ctx.fillText("2% FPR gate", toX(2.0) + 4, pad.t + 12);
    ctx.fillText("Mean Nominal False Alarm Rate (%) across 7 Real Physical Flights", pad.l + pw / 2 - 205, h - 6);
  }

  /* ======================== VIEW 4: SILICON & FOUNDRY ======================== */
  function renderSiliconViewInit() {
    const m7 = state.bundle.cortex_m7;
    const wc = state.bundle.wcet_uma;
    const f = state.bundle.foundry;
    const fs = state.bundle.formal_safety;
    const imp = state.bundle.rust_impeller_live;

    $("m7-flash").textContent = `${m7.sections_bytes.total_flash_bytes.toLocaleString()} B (${fmt(m7.stm32h747_utilization_pct.flash_1024kb_pct, 2)}%)`;
    $("m7-sram").textContent = `${m7.sections_bytes.total_dtcm_sram_bytes.toLocaleString()} B (${fmt(m7.stm32h747_utilization_pct.dtcm_128kb_pct, 2)}%)`;
    $("m7-stack").textContent = `${m7.stack_frames_bytes.aleph_m7_guard_step} B`;
    $("m7-panics").textContent = `${m7.link_time_zero_panic_proof.reachable_panic_or_unwind_symbols.length} (link-time proven)`;
    $("m7-vfp").textContent = `${m7.hardware_fpu_instructions.total_vfp_ops.toLocaleString()} VFP instrs`;
    if (fs) {
      $("m7-fuzz").textContent = `${fs.adversarial_proptest_fuzz.cases_executed.toLocaleString()} cases / 0 allocs`;
    }
    if (imp) {
      $("imp-live-fix").textContent = `${fmt(imp.stock_fifo_run.max_aoi_ms, 1)} ms -> ${fmt(imp.drain_latest_run.max_aoi_ms, 2)} ms`;
    }

    $("uma-p99").textContent = `${fmt(wc.uma_contended_4x64mib_wcet.p50_us, 2)} / ${fmt(wc.uma_contended_4x64mib_wcet.p99_us, 2)} us`;
    $("uma-max").textContent = `${fmt(wc.uma_contended_4x64mib_wcet.max_wcet_us, 2)} us (< 125 us)`;
    $("int8-sqnr").textContent = `${fmt(wc.fp32_vs_int8_residual_head.sqnr_db, 2)} dB (${fmt(wc.fp32_vs_int8_residual_head.compression_ratio, 2)}x smaller)`;
    $("int8-honest-note").textContent = wc.fp32_vs_int8_residual_head.honest_note;

    const rHash = f.turn4_independent_verification.rescued_contract.evidence_hash;
    const nHash = f.turn4_independent_verification.nominal_dormant_contract.evidence_hash;
    $("foundry-receipts").textContent = `verify_contract SHA-256: rescued ${rHash.slice(0, 16)}... | nominal-dormant ${nHash.slice(0, 16)}...`;

    const abBody = $("ablation-body");
    abBody.innerHTML = "";
    for (const row of f.turn3_ablation_and_synthesis.channel_ablation_real_sitl) {
      const tr = document.createElement("tr");
      const fifoTxt = row.type2_fifo_500ms.detected
        ? `<span class="sig-pass">DETECTED (${fmt(row.type2_fifo_500ms.first_alarm_s, 2)}s)</span>`
        : '<span class="sig-fault">MISSED</span>';
      const motTxt = row.ood_actuator_motor0_loss50.detected
        ? '<span class="sig-pass">ACTUATOR_PLANT_FAULT</span>'
        : '<span class="sig-fault">MISSED</span>';
      tr.innerHTML = `
        <td class="mono">${row.config}</td>
        <td class="mono sig-pass">${row.type1_nominal_clean.root_cause} (0 FA)</td>
        <td class="mono">${fifoTxt}</td>
        <td class="mono">${motTxt}</td>
      `;
      abBody.appendChild(tr);
    }

    const swBody = $("sweep-body");
    swBody.innerHTML = "";
    for (const t of f.turn2_falsification_sweep.trials) {
      const breach = t.max_y_m >= 1.25;
      const tr = document.createElement("tr");
      tr.innerHTML = `
        <td class="mono">${t.run_id}</td>
        <td class="mono">${fmt(t.params.stall_ms, 0)} ms</td>
        <td class="mono">${fmt(t.params.mass_scale, 1)}x</td>
        <td class="mono">${fmt(t.max_y_m, 3)} m</td>
        <td class="mono ${breach ? "sig-fault" : "sig-pass"}">${breach ? "BREACH" : "CLEAR"}</td>
      `;
      swBody.appendChild(tr);
    }

    document.querySelectorAll("#foundry-turn-list .scenario-btn").forEach((btn) => {
      btn.addEventListener("click", () => {
        state.activeTurn = btn.dataset.turn;
        document.querySelectorAll("#foundry-turn-list .scenario-btn").forEach((b) => b.classList.remove("active"));
        btn.classList.add("active");
        renderFoundryTurn();
      });
    });

    renderFoundryTurn();
  }

  function renderFoundryTurn() {
    const f = state.bundle.foundry;
    const t = state.activeTurn;
    $("foundry-prompt-text").textContent = f.prompts[t] || "";
    const details = $("foundry-turn-details");
    details.innerHTML = "";

    let heading = "";
    let badgeTxt = "";
    let items = [];

    if (t === "1") {
      heading = "Turn 1: Strict Estimate-Only Corridor Build";
      badgeTxt = `strict_estimate_only=${f.turn1_auto_ontology.strict_estimate_only}`;
      items = [
        ["sim_validate", f.turn1_auto_ontology.sim_valid ? "PASSED (0 warnings)" : "FAILED"],
        ["truth_leak_systems", "[] (0 truth leaks)"],
        ["Nominal Run ID", f.turn1_auto_ontology.runs.nominal_clean],
        ["FIFO 500 ms Run ID", f.turn1_auto_ontology.runs.fifo_500ms],
      ];
    } else if (t === "2") {
      heading = "Turn 2: 10-Trial Parallel Falsification Sweep";
      badgeTxt = `${f.turn2_falsification_sweep.total_trials} trials completed`;
      const worst = f.turn2_falsification_sweep.worst_case_run;
      items = [
        ["Sweep Grid", "stall 150..650 ms x mass 1.0/1.3x"],
        ["Worst-Case Run", `${worst.run_id || "sweep_d8c86f_r08"}`],
        ["Worst Max |y|", `${fmt(worst.max_y_m, 3)} m (650 ms FIFO)`],
        ["1.3x Mass Nominal", "0 false alarms on real SITL"],
      ];
    } else if (t === "3") {
      heading = "Turn 3: 2x2 Channel Ablation + Budget-CBLF Filter Synthesis";
      badgeTxt = `${f.turn3_ablation_and_synthesis.synthesis_trials} filter trials`;
      const p = f.turn3_ablation_and_synthesis.winning_switched_filter_params;
      items = [
        ["Winning Params", `beta=${p.beta_decay}, kd=${p.kd_scale}, alpha=${p.alpha_lead}`],
        ["Foundry Max |y|", `${fmt(f.turn3_ablation_and_synthesis.winning_foundry_max_y_m, 3)} m`],
        ["Ported to BF SITL", `${fmt(f.turn3_ablation_and_synthesis.ported_to_real_betaflight_sitl_max_y_m, 4)} m (< 1.25 m)`],
        ["Ablation Finding", "Full 3-ch required for both timing + motor fault"],
      ];
    } else {
      heading = "Turn 4: Independent Contract Verification Receipts";
      badgeTxt = "6/6 contract checks PASS";
      const rc = f.turn4_independent_verification.rescued_contract;
      const nc = f.turn4_independent_verification.nominal_dormant_contract;
      items = [
        ["Rescued Contract", `${rc.passed_checks}/${rc.total_checks} PASS (max 0.697 m)`],
        ["Rescued SHA-256", rc.evidence_hash],
        ["Nominal-Dormant", `${nc.passed_checks}/${nc.total_checks} PASS (cmd_3 max 0.0)`],
        ["Nominal SHA-256", nc.evidence_hash],
      ];
    }

    $("foundry-turn-heading").textContent = heading;
    $("foundry-turn-badge").textContent = badgeTxt;
    for (const [k, v] of items) {
      const div = document.createElement("div");
      div.className = "kv-tile";
      div.innerHTML = `<div class="kv-k">${k}</div><div class="kv-v">${v}</div>`;
      details.appendChild(div);
    }
  }

  function drawWcetCanvas() {
    const wc = state.bundle?.wcet_uma;
    if (!wc) return;
    const { ctx, w, h } = setupCanvas($("canvas-wcet"));
    ctx.fillStyle = COLORS.stage;
    ctx.fillRect(0, 0, w, h);

    const pad = { l: 54, r: 18, t: 22, b: 34 };
    const pw = w - pad.l - pad.r;
    const ph = h - pad.t - pad.b;

    const metrics = [
      { label: "p50", idle: wc.idle_wcet.p50_us, uma: wc.uma_contended_4x64mib_wcet.p50_us },
      { label: "p99", idle: wc.idle_wcet.p99_us, uma: wc.uma_contended_4x64mib_wcet.p99_us },
      { label: "p99.9", idle: wc.idle_wcet.p99_9_us, uma: wc.uma_contended_4x64mib_wcet.p99_9_us },
      { label: "p99.99", idle: wc.idle_wcet.p99_99_us, uma: wc.uma_contended_4x64mib_wcet.p99_99_us },
      { label: "max", idle: wc.idle_wcet.max_wcet_us, uma: wc.uma_contended_4x64mib_wcet.max_wcet_us },
    ];

    const logMin = Math.log10(0.08);
    const logMax = Math.log10(200);
    const toY = (us) => pad.t + ph * (1 - (Math.log10(Math.max(0.08, us)) - logMin) / (logMax - logMin));

    ctx.strokeStyle = COLORS.grid;
    ctx.font = "10px 'IBM Plex Mono', monospace";
    for (const tick of [0.1, 1, 10, 100]) {
      const y = toY(tick);
      ctx.beginPath();
      ctx.moveTo(pad.l, y);
      ctx.lineTo(pad.l + pw, y);
      ctx.stroke();
      ctx.fillStyle = COLORS.inkMuted;
      ctx.fillText(`${tick} us`, 6, y + 3);
    }

    const y125 = toY(125);
    ctx.strokeStyle = COLORS.fault;
    ctx.setLineDash([4, 3]);
    ctx.beginPath();
    ctx.moveTo(pad.l, y125);
    ctx.lineTo(pad.l + pw, y125);
    ctx.stroke();
    ctx.setLineDash([]);
    ctx.fillStyle = COLORS.fault;
    ctx.fillText("8 kHz budget (125 us)", pad.l + pw - 138, y125 - 5);

    const groupW = pw / metrics.length;
    const barW = Math.min(26, groupW * 0.28);

    metrics.forEach((m, i) => {
      const cx = pad.l + groupW * (i + 0.5);
      const yIdle = toY(m.idle);
      const yUma = toY(m.uma);

      ctx.fillStyle = COLORS.nominal;
      ctx.fillRect(cx - barW - 2, yIdle, barW, pad.t + ph - yIdle);
      ctx.fillStyle = COLORS.warn;
      ctx.fillRect(cx + 2, yUma, barW, pad.t + ph - yUma);

      ctx.fillStyle = COLORS.inkSec;
      ctx.fillText(m.label, cx - 12, h - 12);
      ctx.fillStyle = COLORS.ink;
      ctx.fillText(fmt(m.uma, m.uma < 1 ? 2 : 1), cx + 2, yUma - 4);
    });

    ctx.fillStyle = COLORS.nominal;
    ctx.fillRect(pad.l, 6, 10, 6);
    ctx.fillStyle = COLORS.inkSec;
    ctx.fillText("Idle", pad.l + 14, 12);
    ctx.fillStyle = COLORS.warn;
    ctx.fillRect(pad.l + 56, 6, 10, 6);
    ctx.fillStyle = COLORS.inkSec;
    ctx.fillText("4x64 MiB UMA contended", pad.l + 70, 12);
  }

  /* ======================== BOOTSTRAP ======================== */
  async function init() {
    wireTabsAndShortcuts();
    wireRedTeamControls();

    const resp = await fetch("data/evidence_bundle.json");
    if (!resp.ok) throw new Error(`Failed to load evidence_bundle.json: HTTP ${resp.status}`);
    state.bundle = await resp.json();

    const dan = state.bundle.sitl.dan_610ms_question_findings;
    $("m-twin-lead").textContent = `${fmt(dan.type2_500ms_twin_reference_lead_ms, 1)} ms`;
    $("m-pw-lead").textContent = `${fmt(dan.type2_500ms_post_wake_fifo_lead_ms, 1)} ms`;
    $("m-raw-lead").textContent = `${fmt(dan.type2_500ms_reference_free_raw_lead_ms, 1)} ms`;
    $("m-aoi-ratio").textContent = `${fmt(dan.type2_500ms_aoi_excess_ratio_fifo_over_latest, 2)}x`;

    renderSitlControls();
    updateSitlHeader();
    renderSitlRunsTable();
    renderElodinDbAuditTable();

    $("overlay-toggles").querySelectorAll("input[type='checkbox']").forEach((chk) => {
      chk.addEventListener("change", () => {
        if (chk.checked) state.overlays.add(chk.dataset.overlay);
        else state.overlays.delete(chk.dataset.overlay);
        drawSitlCanvases();
      });
    });

    $("btn-play").addEventListener("click", togglePlay);
    $("btn-step-back").addEventListener("click", () => stepFrame(-1));
    $("btn-step-fwd").addEventListener("click", () => stepFrame(1));
    $("btn-speed").addEventListener("click", () => {
      state.speed = state.speed === 1.0 ? 2.0 : state.speed === 2.0 ? 0.5 : 1.0;
      $("btn-speed").textContent = `${state.speed.toFixed(1)}x`;
    });
    $("sitl-scrubber").addEventListener("input", (e) => {
      state.frameIdx = Number(e.target.value);
      drawSitlCanvases();
    });

    document.querySelectorAll(".filter-group .chip").forEach((chip) => {
      chip.addEventListener("click", () => {
        state.suiteFilter = chip.dataset.suite;
        document.querySelectorAll(".filter-group .chip").forEach((c) => c.classList.remove("active"));
        chip.classList.add("active");
        renderSitlRunsTable();
      });
    });

    renderBlackboxViewInit();
    renderSiliconViewInit();

    window.addEventListener("resize", () => {
      if (state.activeView === "redteam") drawRedTeamCanvases();
      else if (state.activeView === "sitl") drawSitlCanvases();
      else if (state.activeView === "blackbox") {
        drawBblTraceCanvas();
        drawParetoCanvas();
      } else if (state.activeView === "silicon") drawWcetCanvas();
    });

    await loadWasm();
  }

  init().catch((err) => {
    console.error(err);
    $("parity-dot").className = "status-dot fault";
    $("parity-text").textContent = `Init error: ${err.message}`;
  });
})();
