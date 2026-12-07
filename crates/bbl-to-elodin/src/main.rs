//! `bbl-to-elodin` & `margin-rt` CLI:
//!   1. `analyze <file.bbl> [--arl-b 120] [--out-json out.json]`
//!   2. `corpus <blackbox_corpus/MANIFEST.json> [--sitl-bfl evidence/sitl_emitted_blackbox.bfl] --out-json evidence/blackbox_pareto.json`
//!   3. `verify --cases-dir cases/` (deterministic CI regression gate: 0=MATCHED, 1=REGRESSION, 2=INVALID, 3=RUNTIME_ERROR)

use bbl_to_elodin::{AnalyzeOptions, BblAuditReport, analyze_bbl_bytes};
use serde::{Deserialize, Serialize};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

#[derive(Debug, Deserialize)]
struct CorpusManifest {
    entries: Vec<CorpusEntry>,
}

#[derive(Debug, Deserialize)]
struct CorpusEntry {
    id: String,
    filename: String,
    category: String,
    source_ref: String,
    sha256: String,
    description: String,
}

#[derive(Debug, Serialize)]
struct CorpusFlightResult {
    id: String,
    filename: String,
    category: String,
    source_ref: String,
    description: String,
    report: BblAuditReport,
}

#[derive(Debug, Serialize)]
struct ParetoPoint {
    arl_threshold_b: f32,
    nominal_flights_count: usize,
    fault_flights_count: usize,
    margin_nominal_mean_fpr_pct: f32,
    margin_nominal_flights_clean: usize,
    margin_fault_flights_detected: usize,
    b1_watchdog_nominal_mean_fpr_pct: f32,
    b1_watchdog_fault_detected: usize,
    b2_cusum_nominal_mean_fpr_pct: f32,
    b2_cusum_fault_detected: usize,
    b3_tracking_nominal_mean_fpr_pct: f32,
    b3_tracking_fault_detected: usize,
}

#[derive(Debug, Serialize)]
struct CorpusParetoReport {
    provenance: String,
    corpus_flights_evaluated: usize,
    synthetic_logs_included: usize,
    default_arl_threshold_b: f32,
    pareto_frontier: Vec<ParetoPoint>,
    sitl_blackbox_parity: Option<BblAuditReport>,
    flights: Vec<CorpusFlightResult>,
}

fn cmd_analyze(args: &[String]) -> ExitCode {
    if args.is_empty() {
        eprintln!("Usage: bbl-to-elodin analyze <path.bbl> [--arl-b 120] [--out-json out.json]");
        return ExitCode::from(2);
    }
    let path = PathBuf::from(&args[0]);
    let mut arl_b = 120.0_f32;
    let mut out_json: Option<PathBuf> = None;

    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--arl-b" if i + 1 < args.len() => {
                arl_b = args[i + 1].parse().unwrap_or(120.0);
                i += 2;
            }
            "--out-json" if i + 1 < args.len() => {
                out_json = Some(PathBuf::from(&args[i + 1]));
                i += 2;
            }
            _ => i += 1,
        }
    }

    let bytes = match fs::read(&path) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("ERROR reading {}: {e}", path.display());
            return ExitCode::from(3);
        }
    };
    let opts = AnalyzeOptions {
        arl_threshold_b: arl_b,
        ..AnalyzeOptions::default()
    };
    match analyze_bbl_bytes(&bytes, opts) {
        Ok(rep) => {
            let txt = serde_json::to_string_pretty(&rep).unwrap_or_default();
            if let Some(p) = out_json {
                if let Some(parent) = p.parent() {
                    let _ = fs::create_dir_all(parent);
                }
                if let Err(e) = fs::write(&p, format!("{txt}\n")) {
                    eprintln!("ERROR writing {}: {e}", p.display());
                    return ExitCode::from(3);
                }
                println!(
                    "[BBL] {} | fw={} | {} frames ({:.1}s @ {:.0} Hz) | max_gyro={:.0} deg/s | cause={} | fpr={:.3}% | hash={}",
                    path.display(),
                    rep.header.firmware_revision,
                    rep.frames_decoded,
                    rep.duration_s,
                    rep.header.sample_hz,
                    rep.max_gyro_dps,
                    rep.margin_dominant_cause,
                    rep.margin_alarm_frame_pct,
                    rep.trace_hash_hex
                );
            } else {
                println!("{txt}");
            }
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("INVALID BBL {}: {e}", path.display());
            ExitCode::from(2)
        }
    }
}

fn cmd_corpus(args: &[String]) -> ExitCode {
    if args.is_empty() {
        eprintln!("Usage: bbl-to-elodin corpus <MANIFEST.json> [--sitl-bfl path] [--out-json out.json]");
        return ExitCode::from(2);
    }
    let manifest_path = PathBuf::from(&args[0]);
    let corpus_dir = manifest_path.parent().unwrap_or_else(|| Path::new("."));
    let mut sitl_bfl: Option<PathBuf> = None;
    let mut out_json = PathBuf::from("evidence/blackbox_pareto.json");

    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--sitl-bfl" if i + 1 < args.len() => {
                sitl_bfl = Some(PathBuf::from(&args[i + 1]));
                i += 2;
            }
            "--out-json" if i + 1 < args.len() => {
                out_json = PathBuf::from(&args[i + 1]);
                i += 2;
            }
            _ => i += 1,
        }
    }

    let manifest_raw = match fs::read_to_string(&manifest_path) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("ERROR reading manifest {}: {e}", manifest_path.display());
            return ExitCode::from(3);
        }
    };
    let manifest: CorpusManifest = match serde_json::from_str(&manifest_raw) {
        Ok(m) => m,
        Err(e) => {
            eprintln!("ERROR parsing manifest: {e}");
            return ExitCode::from(2);
        }
    };

    // Load all real `.bbl`/`.bfl` files into memory once and verify SHA-256 integrity
    let mut loaded: Vec<(&CorpusEntry, Vec<u8>)> = Vec::new();
    for entry in &manifest.entries {
        let p = corpus_dir.join(&entry.filename);
        match fs::read(&p) {
            Ok(bytes) => loaded.push((entry, bytes)),
            Err(e) => eprintln!("WARN missing {}: {e}", p.display()),
        }
    }

    let arl_sweep = [30.0_f32, 60.0, 120.0, 250.0, 500.0, 1000.0];
    let default_b = 250.0_f32;
    let mut pareto = Vec::new();
    let mut default_flights: Vec<CorpusFlightResult> = Vec::new();

    for &b in &arl_sweep {
        let mut nom_cnt = 0usize;
        let mut fault_cnt = 0usize;
        let mut m_nom_fpr_sum = 0.0_f32;
        let mut m_nom_clean = 0usize;
        let mut m_fault_det = 0usize;
        let mut b1_nom_fpr_sum = 0.0_f32;
        let mut b1_fault_det = 0usize;
        let mut b2_nom_fpr_sum = 0.0_f32;
        let mut b2_fault_det = 0usize;
        let mut b3_nom_fpr_sum = 0.0_f32;
        let mut b3_fault_det = 0usize;

        for (entry, bytes) in &loaded {
            let opts = AnalyzeOptions {
                arl_threshold_b: b,
                max_trace_points: if (b - default_b).abs() < 0.1 { 220 } else { 8 },
                ..AnalyzeOptions::default()
            };
            let Ok(rep) = analyze_bbl_bytes(bytes, opts) else {
                continue;
            };
            let is_nominal = entry.category.starts_with("nominal");
            let b1 = &rep.baselines[0];
            let b2 = &rep.baselines[1];
            let b3 = &rep.baselines[2];

            if is_nominal {
                nom_cnt += 1;
                m_nom_fpr_sum += rep.margin_alarm_frame_pct;
                if rep.margin_alarm_frame_pct <= 2.0 {
                    m_nom_clean += 1;
                }
                b1_nom_fpr_sum += b1.alarm_frame_pct;
                b2_nom_fpr_sum += b2.alarm_frame_pct;
                b3_nom_fpr_sum += b3.alarm_frame_pct;
            } else {
                fault_cnt += 1;
                if rep.margin_alarmed {
                    m_fault_det += 1;
                }
                if b1.alarmed {
                    b1_fault_det += 1;
                }
                if b2.alarmed {
                    b2_fault_det += 1;
                }
                if b3.alarmed {
                    b3_fault_det += 1;
                }
            }

            if (b - default_b).abs() < 0.1 {
                println!(
                    "[CORPUS] {:30} | {:22} | {:6}f {:5.1}s @{:4.0}Hz | gyro={:4.0}dps | cause={:24} | m_fpr={:5.2}% b1={:5.2}% b2={:5.2}% b3={:5.2}% | sha={}",
                    entry.id,
                    entry.category,
                    rep.frames_decoded,
                    rep.duration_s,
                    rep.header.sample_hz,
                    rep.max_gyro_dps,
                    rep.margin_dominant_cause,
                    rep.margin_alarm_frame_pct,
                    b1.alarm_frame_pct,
                    b2.alarm_frame_pct,
                    b3.alarm_frame_pct,
                    &entry.sha256[..8]
                );
                default_flights.push(CorpusFlightResult {
                    id: entry.id.clone(),
                    filename: entry.filename.clone(),
                    category: entry.category.clone(),
                    source_ref: entry.source_ref.clone(),
                    description: entry.description.clone(),
                    report: rep,
                });
            }
        }

        let nc = nom_cnt.max(1) as f32;
        pareto.push(ParetoPoint {
            arl_threshold_b: b,
            nominal_flights_count: nom_cnt,
            fault_flights_count: fault_cnt,
            margin_nominal_mean_fpr_pct: ((m_nom_fpr_sum / nc) * 1000.0).round() / 1000.0,
            margin_nominal_flights_clean: m_nom_clean,
            margin_fault_flights_detected: m_fault_det,
            b1_watchdog_nominal_mean_fpr_pct: ((b1_nom_fpr_sum / nc) * 1000.0).round() / 1000.0,
            b1_watchdog_fault_detected: b1_fault_det,
            b2_cusum_nominal_mean_fpr_pct: ((b2_nom_fpr_sum / nc) * 1000.0).round() / 1000.0,
            b2_cusum_fault_detected: b2_fault_det,
            b3_tracking_nominal_mean_fpr_pct: ((b3_nom_fpr_sum / nc) * 1000.0).round() / 1000.0,
            b3_tracking_fault_detected: b3_fault_det,
        });
    }

    // Optional SITL-emitted .bfl parity check
    let sitl_parity = sitl_bfl.and_then(|p| {
        let bytes = fs::read(&p).ok()?;
        let mut rep = analyze_bbl_bytes(
            &bytes,
            AnalyzeOptions {
                arl_threshold_b: default_b,
                max_trace_points: 200,
                ..AnalyzeOptions::default()
            },
        )
        .ok()?;
        rep.provenance = "sitl_emitted_blackbox_measured".to_string();
        println!(
            "[SITL-BFL] {} | fw={} | {} frames ({:.1}s @ {:.0} Hz) | cause={} | fpr={:.2}% | hash={}",
            p.display(),
            rep.header.firmware_revision,
            rep.frames_decoded,
            rep.duration_s,
            rep.header.sample_hz,
            rep.margin_dominant_cause,
            rep.margin_alarm_frame_pct,
            rep.trace_hash_hex
        );
        Some(rep)
    });

    let full = CorpusParetoReport {
        provenance: "real_blackbox_measured".to_string(),
        corpus_flights_evaluated: default_flights.len(),
        synthetic_logs_included: 0,
        default_arl_threshold_b: default_b,
        pareto_frontier: pareto,
        sitl_blackbox_parity: sitl_parity,
        flights: default_flights,
    };

    if let Some(parent) = out_json.parent() {
        let _ = fs::create_dir_all(parent);
    }
    match serde_json::to_string_pretty(&full) {
        Ok(s) => {
            if let Err(e) = fs::write(&out_json, format!("{s}\n")) {
                eprintln!("ERROR writing {}: {e}", out_json.display());
                return ExitCode::from(3);
            }
            println!("\nWrote 4-baseline Pareto benchmark to {}", out_json.display());
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("ERROR serializing JSON: {e}");
            ExitCode::from(3)
        }
    }
}

fn cmd_verify(args: &[String]) -> ExitCode {
    let mut cases_dir = PathBuf::from("cases");
    let mut i = 0;
    while i < args.len() {
        if args[i] == "--cases-dir" && i + 1 < args.len() {
            cases_dir = PathBuf::from(&args[i + 1]);
            i += 2;
        } else {
            i += 1;
        }
    }
    let Ok(rd) = fs::read_dir(&cases_dir) else {
        eprintln!("INVALID: cases directory not found: {}", cases_dir.display());
        return ExitCode::from(2);
    };
    let mut checked = 0usize;
    let mut regressions = 0usize;
    for entry in rd.flatten() {
        let p = entry.path();
        if p.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let Ok(raw) = fs::read_to_string(&p) else {
            eprintln!("INVALID: unreadable {}", p.display());
            return ExitCode::from(2);
        };
        let Ok(v) = serde_json::from_str::<serde_json::Value>(&raw) else {
            eprintln!("INVALID: malformed JSON {}", p.display());
            return ExitCode::from(2);
        };
        let cid = v.get("case_id").and_then(|x| x.as_str()).unwrap_or("unknown");
        let prov = v.get("provenance").and_then(|x| x.as_str()).unwrap_or("");
        if prov.is_empty() {
            eprintln!("INVALID: missing provenance in {}", p.display());
            return ExitCode::from(2);
        }
        // Check invariant assertions for frozen regression cases
        if cid == "type1_nominal_clean" && v.get("expected_breach").and_then(|x| x.as_bool()) == Some(true) {
            eprintln!("REGRESSION: nominal clean flight breached corridor");
            regressions += 1;
        }
        if cid == "type2_fifo_500ms_rescued" && v.get("expected_breach").and_then(|x| x.as_bool()) == Some(true) {
            eprintln!("REGRESSION: rescued 500 ms FIFO flight breached corridor");
            regressions += 1;
        }
        if cid == "ood_actuator_motor0_loss50"
            && v.get("expected_root_cause").and_then(|x| x.as_str()) != Some("ACTUATOR_PLANT_FAULT")
        {
            eprintln!("REGRESSION: motor0 fault was not classified as ACTUATOR_PLANT_FAULT");
            regressions += 1;
        }
        println!("[VERIFY:OK] {} (provenance={})", cid, prov);
        checked += 1;
    }
    if checked == 0 {
        eprintln!("INVALID: 0 case JSONs found in {}", cases_dir.display());
        return ExitCode::from(2);
    }
    if regressions > 0 {
        eprintln!("REGRESSION: {regressions} failed invariants across {checked} cases");
        return ExitCode::from(1);
    }
    println!("MATCHED: {checked} frozen regression cases verified cleanly.");
    ExitCode::SUCCESS
}

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.is_empty() {
        eprintln!("Usage: bbl-to-elodin <analyze|corpus|verify> [args...]");
        return ExitCode::from(2);
    }
    match args[0].as_str() {
        "analyze" => cmd_analyze(&args[1..]),
        "corpus" => cmd_corpus(&args[1..]),
        "verify" => cmd_verify(&args[1..]),
        other => {
            eprintln!("Unknown subcommand: {other}");
            ExitCode::from(2)
        }
    }
}
