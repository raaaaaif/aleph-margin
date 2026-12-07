#!/usr/bin/env bash
# First-boot Aleph HITL acceptance script for `aleph-margin-guard`.
# Run on a live Jetson Orin NX Aleph carrier after `nixos-rebuild switch --flake .#aleph`.
# Checks elodin-db connectivity, systemd unit health, EMC sysfs readability, and non-zero telemetry flow.

set -euo pipefail

DB_HOST="${ELODIN_DB_HOST:-127.0.0.1}"
DB_PORT="${ELODIN_DB_PORT:-2240}"
UNIT_NAME="${MARGIN_UNIT:-margin-guard.service}"

echo "=== Aleph-Margin HITL Smoke Test ==="
echo "Target elodin-db: ${DB_HOST}:${DB_PORT}"

echo "[1/5] Checking systemd unit status (${UNIT_NAME})..."
if command -v systemctl >/dev/null 2>&1; then
    systemctl is-active --quiet elodin-db.service && echo "  elodin-db.service: active" || echo "  WARN: elodin-db.service not active"
    systemctl is-active --quiet "${UNIT_NAME}" && echo "  ${UNIT_NAME}: active" || echo "  WARN: ${UNIT_NAME} not active"
else
    echo "  SKIP: systemctl not present on host (non-NixOS environment)"
fi

echo "[2/5] Checking TCP reachability of elodin-db (${DB_HOST}:${DB_PORT})..."
if command -v nc >/dev/null 2>&1; then
    nc -z -w 2 "${DB_HOST}" "${DB_PORT}" && echo "  TCP port ${DB_PORT}: open" || { echo "  FAIL: cannot connect to ${DB_HOST}:${DB_PORT}"; exit 1; }
else
    echo "  SKIP: nc not installed"
fi

echo "[3/5] Checking Jetson Orin EMC memory-clock sysfs node..."
EMC_FOUND=0
for p in \
    /sys/kernel/debug/bpmp/debug/clk/emc/rate \
    /sys/kernel/debug/clk/emc/clk_rate \
    /sys/class/devfreq/17000000.ga10b/cur_freq; do
    if [ -r "$p" ]; then
        VAL=$(cat "$p")
        echo "  EMC/devfreq node readable: $p = $VAL Hz"
        EMC_FOUND=1
        break
    fi
done
if [ "$EMC_FOUND" -eq 0 ]; then
    echo "  NOTE: Orin BPMP EMC sysfs node not mounted (fallback EMC=none active)"
fi

echo "[4/5] Running aleph-margin-guard self-check (10 s offline determinism + live probe)..."
if command -v aleph-margin-guard >/dev/null 2>&1; then
    aleph-margin-guard --self-test --db-addr "${DB_HOST}:${DB_PORT}"
elif [ -x "./target/release/aleph-margin-guard" ]; then
    ./target/release/aleph-margin-guard --self-test --db-addr "${DB_HOST}:${DB_PORT}"
else
    echo "  FAIL: aleph-margin-guard binary not found on PATH or ./target/release/"
    exit 1
fi

echo "[5/5] Checking RT scheduling priority on active guard daemon..."
if command -v chrt >/dev/null 2>&1 && pgrep -x aleph-margin-guard >/dev/null 2>&1; then
    PID=$(pgrep -x aleph-margin-guard | head -n 1)
    chrt -p "$PID"
else
    echo "  NOTE: daemon not running under RT Linux scheduler on this host"
fi

echo "=== HITL Smoke Test Complete ==="
