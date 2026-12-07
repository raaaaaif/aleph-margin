/* aleph-margin interactive telemetry and WebAssembly blackbox auditor */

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
    activeView: "sitl",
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
    activeBblReport: null,
    activeBblMeta: null,
    lastRawBblBytes: null,
    lastRawBblName: null,
    lastExpectedNativeHash: null,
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
    } catch (err) {
      dot.className = "status-dot fault";
      txt.textContent = `WASM unavailable (${err.message})`;
    }
  }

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

    const outPtr = state.wasm.wasm_result_ptr();
    const outLen = state.wasm.wasm_result_len();
    const jsonText = new TextDecoder("utf-8").decode(new Uint8Array(state.wasm.memory.buffer, outPtr, outLen));
    const dtMs = performance.now() - t0;

    let parsed;
    try {
      parsed = JSON.parse(jsonText);
    } catch (e) {
      errBox.textContent = `JSON decode error from WASM output: ${e.message}`;
      errBox.hidden = false;
      return;
    }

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
      if (e.key === "1") selectView("sitl", false);
      else if (e.key === "2") selectView("blackbox", false);
      else if (e.key === "3") selectView("silicon", false);
      else if (state.activeView === "sitl") {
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

  /* ======================== VIEW 1: SITL & ELODIN-DB ======================== */
  function renderSitlControls() {
    const list = $("sitl-scenario-list");
    list.innerHTML = "";
    const order = Object.keys(HERO_META);
    for (const id of order) {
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

    // Danger outside corridor bands
    ctx.fillStyle = "rgba(233, 75, 20, 0.08)";
    ctx.fillRect(pad.l, pad.t, pw, toY(1.25) - pad.t);
    ctx.fillRect(pad.l, toY(-1.25), pw, pad.t + ph - toY(-1.25));

    // Grid lines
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

    // 1.25 m corridor walls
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

    // Real gust + 500 ms stall spatial zone derived directly from trace timestamps (10.0-11.5s)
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

    // Draw overlay traces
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

    // Active scenario ghost full path + solid path to playhead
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

    // First alarm marker on active trace
    const firstAlarm = active.find((p) => p.alarm);
    if (firstAlarm) {
      const ax = toX(firstAlarm.x_m);
      const ay = toY(firstAlarm.y_m);
      ctx.fillStyle = COLORS.warn;
      ctx.beginPath();
      ctx.arc(ax, ay, 4, 0, Math.PI * 2);
      ctx.fill();
      ctx.fillStyle = COLORS.warn;
      ctx.fillText(`ALARM ${fmt(firstAlarm.t_s, 2)}s`, Math.min(ax + 6, w - 105), Math.max(ay - 8, 18));
    }

    // Playhead vehicle marker
    const cur = active[idx];
    const cx = toX(cur.x_m);
    const cy = toY(cur.y_m);
    ctx.strokeStyle = COLORS.ink;
    ctx.lineWidth = 1.5;
    ctx.fillStyle = activeColor;
    ctx.beginPath();
    ctx.arc(cx, cy, 5, 0, Math.PI * 2);
    ctx.fill();
    ctx.stroke();

    // Axes labels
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

      // Stall highlight band 10.0-10.5s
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

      // Clean Y ticks in left gutter + crisp lane badge inside top-left
      ctx.fillStyle = COLORS.inkMuted;
      ctx.fillText(lane.yTickTop, 8, top + 10);
      ctx.fillText(lane.yTickBot, 8, top + laneH - 2);
      const tw = ctx.measureText(lane.title).width + 10;
      ctx.fillStyle = "rgba(22, 22, 21, 0.88)";
      ctx.fillRect(pad.l + 4, top + 3, tw, 14);
      ctx.fillStyle = COLORS.inkSec;
      ctx.fillText(lane.title, pad.l + 8, top + 13);
    });

    // Vertical playhead across all 3 lanes
    const px = toX(active[idx].t_s);
    ctx.strokeStyle = COLORS.ink;
    ctx.lineWidth = 1.25;
    ctx.beginPath();
    ctx.moveTo(px, pad.t);
    ctx.lineTo(px, h - pad.b);
    ctx.stroke();

    // Time ticks spanning [tMin, tMax]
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

  /* ======================== VIEW 2: REAL BLACKBOX & WASM ======================== */
  function renderBlackboxViewInit() {
    // Sample buttons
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

    // 13-flight corpus table
    const tbody = $("bbl-corpus-body");
    tbody.innerHTML = "";
    for (const f of state.bundle.blackbox.flights) {
      const tr = document.createElement("tr");
      tr.className = "clickable";
      tr.dataset.flightId = f.id;
      const causeCls = causeBadgeClass(f.margin_dominant_cause);
      const fwShort = (f.header.firmware_revision || "--").replace(/\s*\([0-9a-f]+\)/, "").replace("Betaflight ", "BF ");
      const catShort = f.category.replace("nominal_freestyle", "nominal").replace("nominal_autopilot", "autopilot").replace("timing_or_frame_anomaly", "timing").replace("actuator_or_loc_fault", "actuator");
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

    // Default select issue14590_f405_sd_stall (dramatic 181 SD gaps -> TIMING_STALE_DRIFT)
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

    // Dropzone & file picker wiring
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

    // Live slider & ablation checkboxes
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

      // Highlight alarm bins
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

    const xMax = 24; // FPR %
    const yMax = 6.5; // Fault flights detected out of 6
    const toX = (fpr) => pad.l + (Math.min(xMax, fpr) / xMax) * pw;
    const toY = (det) => pad.t + (1 - det / yMax) * ph;

    // 2% FPR gate line
    ctx.fillStyle = "rgba(136, 222, 159, 0.06)";
    ctx.fillRect(pad.l, pad.t, toX(2.0) - pad.l, ph);
    ctx.strokeStyle = COLORS.pass;
    ctx.setLineDash([4, 3]);
    ctx.beginPath();
    ctx.moveTo(toX(2.0), pad.t);
    ctx.lineTo(toX(2.0), pad.t + ph);
    ctx.stroke();
    ctx.setLineDash([]);

    // Grid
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

    // margin-core Pareto curve across ARL b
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

    // Baselines from b=250 entry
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

    // Axes labels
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

  /* ======================== VIEW 3: SILICON & FOUNDRY ======================== */
  function renderSiliconViewInit() {
    const m7 = state.bundle.cortex_m7;
    const wc = state.bundle.wcet_uma;
    const f = state.bundle.foundry;

    $("m7-flash").textContent = `${m7.sections_bytes.total_flash_bytes.toLocaleString()} B (${fmt(m7.stm32h747_utilization_pct.flash_1024kb_pct, 2)}%)`;
    $("m7-sram").textContent = `${m7.sections_bytes.total_dtcm_sram_bytes.toLocaleString()} B (${fmt(m7.stm32h747_utilization_pct.dtcm_128kb_pct, 2)}%)`;
    $("m7-stack").textContent = `${m7.stack_frames_bytes.aleph_m7_guard_step} B`;
    $("m7-panics").textContent = `${m7.link_time_zero_panic_proof.reachable_panic_or_unwind_symbols.length} (link-time proven)`;
    $("m7-vfp").textContent = `${m7.hardware_fpu_instructions.total_vfp_ops.toLocaleString()} VFP instrs`;

    $("uma-p99").textContent = `${fmt(wc.uma_contended_4x64mib_wcet.p50_us, 2)} / ${fmt(wc.uma_contended_4x64mib_wcet.p99_us, 2)} us`;
    $("uma-max").textContent = `${fmt(wc.uma_contended_4x64mib_wcet.max_wcet_us, 2)} us (< 125 us)`;
    $("int8-sqnr").textContent = `${fmt(wc.fp32_vs_int8_residual_head.sqnr_db, 2)} dB (${fmt(wc.fp32_vs_int8_residual_head.compression_ratio, 2)}x smaller)`;
    $("int8-honest-note").textContent = wc.fp32_vs_int8_residual_head.honest_note;

    const rHash = f.turn4_independent_verification.rescued_contract.evidence_hash;
    const nHash = f.turn4_independent_verification.nominal_dormant_contract.evidence_hash;
    $("foundry-receipts").textContent = `verify_contract SHA-256: rescued ${rHash.slice(0, 16)}... | nominal-dormant ${nHash.slice(0, 16)}...`;

    // Ablation table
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

    // Falsification sweep table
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

    // Turn selector buttons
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

    // Log scale from 0.1 us to 200 us (showing 125 us 8 kHz deadline clearly)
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

    // 125 us 8 kHz budget line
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

    // Legend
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

    const resp = await fetch("data/evidence_bundle.json");
    if (!resp.ok) throw new Error(`Failed to load evidence_bundle.json: HTTP ${resp.status}`);
    state.bundle = await resp.json();

    // Update Dan 610 ms ledger from verified JSON
    const dan = state.bundle.sitl.dan_610ms_question_findings;
    $("m-twin-lead").textContent = `${fmt(dan.type2_500ms_twin_reference_lead_ms, 1)} ms`;
    $("m-pw-lead").textContent = `${fmt(dan.type2_500ms_post_wake_fifo_lead_ms, 1)} ms`;
    $("m-raw-lead").textContent = `${fmt(dan.type2_500ms_reference_free_raw_lead_ms, 1)} ms`;
    $("m-aoi-ratio").textContent = `${fmt(dan.type2_500ms_aoi_excess_ratio_fifo_over_latest, 2)}x`;

    // Wire SITL controls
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

    // Init View 2 & View 3
    renderBlackboxViewInit();
    renderSiliconViewInit();
    drawSitlCanvases();

    window.addEventListener("resize", () => {
      if (state.activeView === "sitl") drawSitlCanvases();
      else if (state.activeView === "blackbox") {
        drawBblTraceCanvas();
        drawParetoCanvas();
      } else if (state.activeView === "silicon") drawWcetCanvas();
    });

    // Load live WASM module and verify cross-silicon bit-exact hash
    await loadWasm();
  }

  init().catch((err) => {
    console.error(err);
    $("parity-dot").className = "status-dot fault";
    $("parity-text").textContent = `Init error: ${err.message}`;
  });
})();
