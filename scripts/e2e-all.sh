#!/bin/bash
# One entry point for the E2E suite. Every script also runs standalone, and each covers opening AND closing a terminal.
#   e2e-host.sh   protocol level, deterministic fake-claude            (~2 min)
#   e2e-ui.sh     offscreen UI renders incl. "closed pane is not redrawn"  (~1.5 min)
#   e2e-window.sh REAL window: click the x on an idle pane, a busy pane, the sidebar; proves the window stays RESPONSIVE (~1 min, needs a logged-on desktop; SKIP_WINDOW=1 skips)
#   e2e-real.sh   real Claude Code round trip incl. a real terminal close (~3 min, uses a little Pro quota; REAL=1 runs it)
cd "$(dirname "$0")/.." || exit 1
fail=0
mkdir -p data-e2e-out
echo "=== e2e-host ==="; bash scripts/e2e-host.sh > data-e2e-out/host.txt 2>&1 || fail=1; grep -aE '^(PASS|FAIL)' data-e2e-out/host.txt | tail -6
echo "=== e2e-remote ==="; bash scripts/e2e-remote.sh > data-e2e-out/remote.txt 2>&1 || fail=1; grep -aE "^(PASS|FAIL|ALL|SOME)" data-e2e-out/remote.txt | tail -3
echo "=== e2e-ui ==="; bash scripts/e2e-ui.sh > data-e2e-out/ui.txt 2>&1 || fail=1; grep -aE '^(PASS|FAIL)|frame:' data-e2e-out/ui.txt | tail -6
echo "=== e2e-board ==="; bash scripts/e2e-board.sh > data-e2e-out/board.txt 2>&1 || fail=1; grep -aE "^(PASS|FAIL)|board e2e" data-e2e-out/board.txt | tail -4
if [ "${SKIP_WINDOW:-0}" = "1" ]; then echo "SKIP e2e-window (SKIP_WINDOW=1)"; else echo "=== e2e-window (real window) ==="; bash scripts/e2e-window.sh > data-e2e-out/window.txt 2>&1 || fail=1; grep -aE '^(PASS|FAIL)' data-e2e-out/window.txt; fi
if [ "${REAL:-0}" = "1" ]; then echo "=== e2e-real (uses Pro quota) ==="; bash scripts/e2e-real.sh > data-e2e-out/real.txt 2>&1 || fail=1; grep -aE '^(PASS|FAIL)' data-e2e-out/real.txt; else echo "SKIP e2e-real (set REAL=1 to run it)"; fi
echo "suite: $([ $fail -eq 0 ] && echo ALL-PASS || echo HAS-FAIL)"
exit $fail
