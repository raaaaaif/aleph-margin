#!/usr/bin/env python3
"""Deterministic anti-slop linter for prose, UI copy, CSS, prompts, and video captions."""

from __future__ import annotations

import re
import sys
from pathlib import Path

BANNED_PROSE_PATTERNS: list[tuple[str, re.Pattern[str]]] = [
    ("em_dash", re.compile(r"\u2014")),
    ("spaced_en_dash", re.compile(r"\s\u2013\s")),
    (
        "ai_buzzword",
        re.compile(
            r"\b(delve|tapestry|supercharge|testament|cutting[- ]edge|revolutionize|"
            r"game[- ]changer|holistic|seamless(?:ly)?|unlock(?:ing|s)?|"
            r"plain[- ]english|natural[- ]english)\b",
            re.IGNORECASE,
        ),
    ),
    ("not_just_but", re.compile(r"\bnot\s+just\b[^.\n]{1,80}\bbut\s+(?:also\s+)?\b", re.IGNORECASE)),
    ("in_todays", re.compile(r"\bin\s+today'?s\b", re.IGNORECASE)),
    ("first_person_plural", re.compile(r"\b(we|our|ours)\b", re.IGNORECASE)),
]

BANNED_CSS_PATTERNS: list[tuple[str, re.Pattern[str]]] = [
    ("glassmorphism_blur", re.compile(r"backdrop-filter\s*:\s*blur", re.IGNORECASE)),
    ("purple_hex", re.compile(r"#(?:7c3aed|8b5cf6|a855f7|9333ea|6366f1|ec4899|d946ef)", re.IGNORECASE)),
    ("neon_glow_gradient", re.compile(r"linear-gradient\([^)]*(?:purple|violet|magenta|fuchsia|pink)", re.IGNORECASE)),
]

TEXT_EXTS = {".md", ".txt", ".html", ".js"}
CSS_EXTS = {".css"}
SKIP_DIRS = {".git", "target", "node_modules", ".venv", "pkg", "blackbox_corpus", "evidence", "betaflight", "saved_dbs"}
SKIP_FILES = {"DESIGN.md", "deslop_lint.py"}


def strip_code_fences(text: str) -> str:
    return re.sub(r"```.*?```", "", text, flags=re.DOTALL)


def lint_file(path: Path, check_plural: bool = False) -> list[str]:
    issues: list[str] = []
    raw = path.read_text(encoding="utf-8", errors="ignore")
    if path.suffix in CSS_EXTS:
        for idx, line in enumerate(raw.splitlines(), 1):
            for name, pat in BANNED_CSS_PATTERNS:
                if pat.search(line):
                    issues.append(f"{path}:{idx}: [{name}] {line.strip()[:100]}")
        return issues

    cleaned = strip_code_fences(raw) if path.suffix == ".md" else raw
    for idx, line in enumerate(cleaned.splitlines(), 1):
        # Skip markdown quote lines that cite external text or URLs
        if line.lstrip().startswith(">") or "http://" in line or "https://" in line:
            pass
        for name, pat in BANNED_PROSE_PATTERNS:
            if name == "first_person_plural" and not check_plural:
                continue
            if pat.search(line):
                issues.append(f"{path}:{idx}: [{name}] {line.strip()[:100]}")
    return issues


def main(argv: list[str]) -> int:
    positional = [a for a in argv[1:] if not a.startswith("--")]
    root = Path(positional[0]).resolve() if positional else Path(__file__).resolve().parent.parent
    check_plural = "--strict-solo" in argv
    all_issues: list[str] = []

    for path in sorted(root.rglob("*")):
        if not path.is_file():
            continue
        if any(part in SKIP_DIRS for part in path.parts):
            continue
        if path.name in SKIP_FILES:
            continue
        if path.suffix in TEXT_EXTS or path.suffix in CSS_EXTS:
            # Enforce solo "I" voice on README, prompts, and web copy
            solo = check_plural or path.name == "README.md" or "web" in path.parts
            all_issues.extend(lint_file(path, check_plural=solo))

    if all_issues:
        print(f"DESLOP LINT FAILED ({len(all_issues)} issue(s)):")
        for issue in all_issues:
            print(" ", issue)
        return 1
    print(f"DESLOP LINT PASSED: 0 violations under {root}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv))
