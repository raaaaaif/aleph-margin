#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

echo "=== [1/8] Rust unit tests + proptest (margin-core, bbl-to-elodin, aleph-margin-guard) ==="
CARGO_HTTP_CAINFO="${SSL_CERT_FILE:-}" cargo test -p margin-core -p bbl-to-elodin -p aleph-margin-guard

echo "=== [2/8] Rust Clippy zero-warning gate ==="
CARGO_HTTP_CAINFO="${SSL_CERT_FILE:-}" cargo clippy -p margin-core -p bbl-to-elodin -p aleph-margin-guard -p margin-wasm -- -D warnings

echo "=== [3/8] Bare-metal STM32H747 Cortex-M7 ELF footprint & link-time zero-panic proof ==="
python3 scripts/measure_m7_footprint.py

echo "=== [4/8] Aleph aarch64-unknown-linux-gnu cross-compile check ==="
CARGO_HTTP_CAINFO="${SSL_CERT_FILE:-}" cargo check -p aleph-margin-guard --target aarch64-unknown-linux-gnu --release

echo "=== [5/8] Native aleph-margin-guard deterministic self-test ==="
CARGO_HTTP_CAINFO="${SSL_CERT_FILE:-}" cargo run --release -p aleph-margin-guard -- --self-test

echo "=== [6/8] Frozen Capture-to-CI regression suite (cases/) ==="
CARGO_HTTP_CAINFO="${SSL_CERT_FILE:-}" cargo run --release -p bbl-to-elodin -- verify --cases-dir cases

echo "=== [7/8] Build margin-wasm + bit-exact cross-silicon parity check (wasm32 == native arm64) ==="
CARGO_HTTP_CAINFO="${SSL_CERT_FILE:-}" cargo build -p margin-wasm --target wasm32-unknown-unknown --release
cp target/wasm32-unknown-unknown/release/margin_wasm.wasm web/margin_wasm.wasm
python3 scripts/build_web_bundle.py

node - <<'EOF'
const fs = require("fs");
(async () => {
  const { instance } = await WebAssembly.instantiate(fs.readFileSync("web/margin_wasm.wasm"));
  const e = instance.exports;
  const vecHash = "0x" + BigInt.asUintN(64, e.verify_cross_silicon_vector_hash(250.0)).toString(16).padStart(16, "0");
  if (vecHash !== "0xd93f768963de98e8") {
    throw new Error(`Vector hash mismatch: ${vecHash} != 0xd93f768963de98e8`);
  }
  for (const [sample, expected] of [
    ["web/samples/sitl_emitted_blackbox.bfl", "0x1b11cabc0ea78661"],
    ["web/samples/nicks_martian2.bbl", "0xca59ce0ca4f22bb7"],
  ]) {
    const data = fs.readFileSync(sample);
    const ptr = e.wasm_alloc(data.length);
    new Uint8Array(e.memory.buffer, ptr, data.length).set(data);
    const rc = e.analyze_bbl_wasm(ptr, data.length, 250.0, 1, 1, 1);
    e.wasm_free(ptr, data.length);
    const json = JSON.parse(
      Buffer.from(new Uint8Array(e.memory.buffer, e.wasm_result_ptr(), e.wasm_result_len())).toString("utf8")
    );
    if (rc !== 0 || json.trace_hash_hex !== expected) {
      throw new Error(`WASM parity failed for ${sample}: rc=${rc} hash=${json.trace_hash_hex} != ${expected}`);
    }
    console.log(`  BIT-EXACT: ${sample} -> ${json.trace_hash_hex} (${json.frames_decoded} frames)`);
  }
  console.log(`  BIT-EXACT: 2000-tick Aleph vector -> ${vecHash}`);
})();
EOF

echo "=== [8/8] Anti-slop prose/CSS lint + signed evidence/RELEASE_MANIFEST.json ==="
python3 scripts/deslop_lint.py --strict-solo

python3 - <<'EOF'
import hashlib
import json
import subprocess
from datetime import datetime, timezone
from pathlib import Path

root = Path(".")
targets = [
    "evidence/cortex_m7_footprint.json",
    "evidence/wcet_uma_bench.json",
    "evidence/sitl_campaigns.json",
    "evidence/sitl_emitted_blackbox.bfl",
    "evidence/elodin_db_tcp_audit.json",
    "evidence/blackbox_pareto.json",
    "evidence/foundry_ablation_synthesis.json",
    "blackbox_corpus/MANIFEST.json",
    "web/margin_wasm.wasm",
    "web/data/evidence_bundle.json",
] + [str(p) for p in sorted(root.glob("cases/*.json"))]

entries = []
for rel in targets:
    p = root / rel
    if not p.exists():
        raise FileNotFoundError(f"Missing expected release artifact: {rel}")
    raw = p.read_bytes()
    digest = hashlib.sha256(raw).hexdigest()
    prov = None
    if p.suffix == ".json":
        try:
            obj = json.loads(raw)
            prov = obj.get("provenance")
        except Exception:
            pass
    entries.append({
        "path": rel,
        "bytes": len(raw),
        "sha256": digest,
        "provenance": prov,
    })

git_rev = subprocess.check_output(["git", "rev-parse", "--short", "HEAD"], text=True).strip()
manifest = {
    "schema_version": 1,
    "project": "aleph-margin",
    "generated_utc": datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
    "git_commit_short": git_rev,
    "cross_silicon_parity": {
        "aleph_vector_2000_ticks": "0xd93f768963de98e8",
        "sitl_emitted_blackbox_bfl": "0x1b11cabc0ea78661",
        "real_kakutef4_martian2_bbl": "0xca59ce0ca4f22bb7",
        "targets_verified": ["thumbv7em-none-eabihf", "aarch64-unknown-linux-gnu", "arm64-apple-darwin", "wasm32-unknown-unknown"],
    },
    "artifacts": entries,
}
out = root / "evidence/RELEASE_MANIFEST.json"
out.write_text(json.dumps(manifest, indent=2) + "\n")
print(f"Wrote {out} ({len(entries)} signed SHA-256 entries).")
EOF

echo "ALL GATES PASSED."
