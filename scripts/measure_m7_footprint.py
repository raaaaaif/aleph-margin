#!/usr/bin/env python3
"""Build bare-metal ARM Cortex-M7 (thumbv7em-none-eabihf, STM32H747) ELF and extract
exact Flash (.text + .rodata), DTCM (.data + .bss), per-function stack frame depth,
hardware FPv5-D16 FPU instruction counts, and link-time zero-panic proof.
"""

from __future__ import annotations

import json
import os
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
M7_DIR = ROOT / "crates" / "margin-m7-check"
OUT_JSON = ROOT / "evidence" / "cortex_m7_footprint.json"


def run(cmd: list[str], env: dict[str, str] | None = None) -> str:
    res = subprocess.run(cmd, cwd=ROOT, env=env, check=True, text=True, capture_output=True)
    return res.stdout


def parse_stack_frames(disasm: str) -> dict[str, int]:
    """Conservatively estimate static stack frame size per function from ARM Thumb-2 prologues."""
    frames: dict[str, int] = {}
    cur_fn: str | None = None
    in_prologue = False
    insn_seen = 0
    for line in disasm.splitlines():
        m_fn = re.match(r"^[0-9a-f]+\s+<([^>]+)>:", line)
        if m_fn:
            cur_fn = m_fn.group(1)
            frames[cur_fn] = 0
            in_prologue = True
            insn_seen = 0
            continue
        if not cur_fn or not in_prologue:
            continue
        if insn_seen > 14:
            in_prologue = False
            continue
        parts = line.split("\t")
        if len(parts) < 2:
            continue
        insn_seen += 1
        op = parts[1].strip()
        operands = parts[2].strip() if len(parts) > 2 else ""
        if op.startswith("push"):
            regs = operands.strip("{}").split(",")
            frames[cur_fn] += 4 * len([r for r in regs if r.strip()])
        elif op.startswith("vpush"):
            regs = operands.strip("{}").split(",")
            for r in regs:
                r = r.strip()
                if r.startswith("d"):
                    frames[cur_fn] += 8
                elif r.startswith("s"):
                    frames[cur_fn] += 4
        elif op in ("sub", "sub.w", "subw") and operands.startswith("sp"):
            m_imm = re.search(r"#(0x[0-9a-f]+|\d+)", operands)
            if m_imm:
                frames[cur_fn] += int(m_imm.group(1), 0)
        elif op.startswith("str") and "[sp, #-" in operands:
            frames[cur_fn] += 4
    return frames


def main() -> int:
    env = os.environ.copy()
    env["RUSTFLAGS"] = "-C target-cpu=cortex-m7"
    if "SSL_CERT_FILE" in env:
        env["CARGO_HTTP_CAINFO"] = env["SSL_CERT_FILE"]

    run(
        [
            "cargo",
            "build",
            "--manifest-path",
            str(M7_DIR / "Cargo.toml"),
            "--target",
            "thumbv7em-none-eabihf",
            "--release",
            "--offline",
        ],
        env=env,
    )

    sysroot = Path(run(["rustc", "--print", "sysroot"]).strip())
    host_triple = run(["rustc", "-vV"]).splitlines()
    host = next(l.split(":", 1)[1].strip() for l in host_triple if l.startswith("host:"))
    bin_dir = sysroot / "lib" / "rustlib" / host / "bin"

    lib_a = M7_DIR / "target" / "thumbv7em-none-eabihf" / "release" / "libmargin_m7_check.a"
    elf = M7_DIR / "target" / "thumbv7em-none-eabihf" / "release" / "aleph_m7_guard.elf"

    run(
        [
            str(bin_dir / "rust-lld"),
            "-flavor",
            "gnu",
            "-T",
            str(M7_DIR / "stm32h747.ld"),
            "--gc-sections",
            "-u",
            "aleph_m7_guard_init",
            "-u",
            "aleph_m7_guard_step",
            "-u",
            "aleph_m7_guard_trace_hash",
            "-u",
            "aleph_m7_guard_struct_bytes",
            "-o",
            str(elf),
            str(lib_a),
        ]
    )

    sysv = run([str(bin_dir / "llvm-size"), "--format=sysv", str(elf)])
    sections: dict[str, int] = {}
    for line in sysv.splitlines():
        m = re.match(r"^(\.[a-zA-Z0-9_]+)\s+(\d+)\s+(\d+)", line.strip())
        if m:
            sections[m.group(1)] = int(m.group(2))

    nm_out = run([str(bin_dir / "llvm-nm"), "-C", str(elf)])
    panic_syms = [
        line.strip()
        for line in nm_out.splitlines()
        if any(k in line.lower() for k in ("panic", "unwind"))
    ]

    disasm = run([str(bin_dir / "llvm-objdump"), "-d", "--mcpu=cortex-m7", str(elf)])
    frames = parse_stack_frames(disasm)

    fpu_counts: dict[str, int] = {}
    for m in re.finditer(r"\t(v(?:fma|fms|mla|mls|mul|add|sub|div|sqrt|abs|cmp|cvt|ldr|str|mov)[.a-z0-9]*)", disasm):
        op = m.group(1)
        fpu_counts[op] = fpu_counts.get(op, 0) + 1

    text_b = sections.get(".text", 0)
    rodata_b = sections.get(".rodata", 0)
    data_b = sections.get(".data", 0)
    bss_b = sections.get(".bss", 0)
    flash_b = text_b + rodata_b + data_b
    dtcm_b = data_b + bss_b

    step_stack = frames.get("aleph_m7_guard_step", -1)
    init_stack = frames.get("aleph_m7_guard_init", -1)
    max_fn_stack_name, max_fn_stack_bytes = max(frames.items(), key=lambda kv: kv[1]) if frames else ("", 0)

    report = {
        "provenance": "cortex_m7_static_verified",
        "target_triple": "thumbv7em-none-eabihf",
        "target_cpu": "cortex-m7 (STM32H747XI, FPv5-D16)",
        "compiler_profile": "release (opt-level=s, lto=true, codegen-units=1, panic=abort, --gc-sections)",
        "sections_bytes": {
            "text": text_b,
            "rodata": rodata_b,
            "data": data_b,
            "bss": bss_b,
            "total_flash_bytes": flash_b,
            "total_dtcm_sram_bytes": dtcm_b,
        },
        "stm32h747_utilization_pct": {
            "flash_1024kb_pct": round(100.0 * flash_b / (1024 * 1024), 4),
            "dtcm_128kb_pct": round(100.0 * dtcm_b / (128 * 1024), 4),
        },
        "link_time_zero_panic_proof": {
            "reachable_panic_or_unwind_symbols": panic_syms,
            "zero_panics_verified": len(panic_syms) == 0,
        },
        "stack_frames_bytes": {
            "aleph_m7_guard_step": step_stack,
            "aleph_m7_guard_init": init_stack,
            "largest_function_name": max_fn_stack_name,
            "largest_function_bytes": max_fn_stack_bytes,
            "all_entry_and_top": dict(sorted(frames.items(), key=lambda kv: kv[1], reverse=True)[:10]),
        },
        "hardware_fpu_instructions": {
            "total_vfp_ops": sum(fpu_counts.values()),
            "top_ops": dict(sorted(fpu_counts.items(), key=lambda kv: kv[1], reverse=True)[:12]),
        },
    }

    OUT_JSON.parent.mkdir(parents=True, exist_ok=True)
    OUT_JSON.write_text(json.dumps(report, indent=2) + "\n")
    print(json.dumps(report, indent=2))

    if not report["link_time_zero_panic_proof"]["zero_panics_verified"]:
        print("ERROR: reachable panic symbols found in bare-metal M7 ELF!", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
