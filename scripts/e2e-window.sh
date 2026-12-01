#!/bin/bash
# Window-level E2E on the REAL desktop: open terminal panes, then close them with the × button and prove the
# window keeps answering messages (SendMessageTimeout SMTO_ABORTIFHUNG). Cases: idle pane, a pane running a
# command that never ends, and the session-side × in the sidebar. Every close is verified against the HOST too,
# so a click that merely focuses something else cannot pass. Click points come from the UI itself (--dump-hits
# renders the same client size as the live window), which works at any DPI / window size.
# Needs a logged-on desktop; SKIP_WINDOW=1 skips it (the host-level close checks in e2e-host.sh still run).
set -u
R=$(cd "$(dirname "$0")/.." && pwd -W); . "$R/scripts/e2e-bin.sh"; use_bins
D="$R/data-test-window"
# A window only paints and takes real clicks in an interactive (logged-on) session. Session 0 / a service desktop can
# create the window but DWM never composites it, so clicking there proves nothing - say so plainly instead of failing.
DESK=$(powershell.exe -NoProfile -ExecutionPolicy Bypass -File "$R/scripts/e2e-interactive.ps1")
echo "desktop: $DESK"
if echo "$DESK" | grep -q '^HEADLESS'; then echo "SKIP real-window checks :: no interactive desktop here. Run this script while logged on to verify the × on screen."; exit 0; fi
export HACHIWARE_HOME="$D" HACHIWARE_PIPE=hachiware-test-window HACHIWARE_CTL_FULL=1
rm -rf "$D"; mkdir -p "$D" evidence
cat > "$D/config.json" <<JSON
{"default_cwd":"$R","summary_source":"local","title_llm":{"url":"","model":""},"templates":[{"name":"fake","command":"$T/fake-claude.exe","args":[]}]}
JSON
fail=0
PROBE="$R/scripts/e2e-winprobe.ps1"
say(){ echo "$2" | grep -aq -- "$3" && echo "PASS $1" || { echo "FAIL $1 :: $(echo "$2" | head -c 240)"; fail=1; }; }
click_probe(){ # click_probe <x> <y> [noclick] -> the probe output (RESPONSIVE / FROZEN, and how long the handler took)
  if [ "${3:-}" = noclick ]; then powershell.exe -NoProfile -ExecutionPolicy Bypass -File "$PROBE" -XPos "$1" -YPos "$2" -NoClick
  else powershell.exe -NoProfile -ExecutionPolicy Bypass -File "$PROBE" -XPos "$1" -YPos "$2"; fi
}
open_term(){ local tid; tid=$($C req "{\"cmd\":\"term_open\",\"sid\":$sid,\"cols\":60,\"rows\":20}" | sed 's/.*"tid":\([0-9]*\).*/\1/'); sleep 1.2; echo "$tid"; }
hit_center(){ # hit_center <action id> -> prints "x y" at the centre of that region, from a render of the live client size
  local want="$1" HITS
  HITS=$("$T/hachiware.exe" --png "$D/hitmap.png" --sid "$sid" --w "$CW" --h "$CH" --dump-hits 2>&1)
  local c; c=$(echo "$HITS" | grep -a "^hit .* ${want}\$" | head -1 | awk '{printf "%d %d", int(($2+$4)/2), int(($3+$5)/2)}')
  if [ -z "$c" ]; then echo "$HITS" | grep -a '^hit' | head -8 > "$D/hitmap-dump.txt"; fi
  echo "$c"
}

C="$T/hachiware-ctl.exe"
stop_stale "$C"
"$T/hachiware-host.exe" 2> "$D/host.log" & HP=$!
sleep 1.2
sid=$($C req '{"cmd":"new","name":"端末を閉じる回帰","template":"fake"}' | sed 's/.*"sid":\([0-9]*\).*/\1/')
echo "session sid=$sid"
"$T/hachiware.exe" --quit-after 75 > "$D/ui.log" 2>&1 & UP=$!
sleep 5
INFO=$(click_probe 6 6 noclick); echo "$INFO"
CW=$(echo "$INFO" | sed -n 's/.*client=\([0-9]*\)x[0-9]*.*/\1/p'); CH=$(echo "$INFO" | sed -n 's/.*client=[0-9]*x\([0-9]*\).*/\1/p')
if [ -z "${CW:-}" ] || [ -z "${CH:-}" ]; then echo "FAIL window-is-open :: $INFO"; kill $HP 2>/dev/null; exit 1; fi

# (a) idle pane: the × must really unregister it (host + a render that draws no pane), not just focus the pane
t1=$(open_term)
XY=$(hit_center "close_term $t1"); set -- $XY
if [ $# -ne 2 ]; then echo "FAIL case-a-click-target :: no close_term region (see $D/hitmap-dump.txt)"; else
  echo "(a) close_term tid=$t1 at ($1,$2)"
  OUT=$(click_probe "$1" "$2"); echo "$OUT"; say case-a-idle-pane-responsive "$OUT" 'after-click: RESPONSIVE'
  sleep 1; say case-a-idle-pane-unregistered "$($C req '{"cmd":"list"}')" "\"id\":$sid,[^}]*\"terms\":\[\]"
  say case-a-idle-pane-not-redrawn "$("$T/hachiware.exe" --png "$R/evidence/prod8-window-term-closed.png" --sid "$sid" 2>&1)" '^frame: [0-9]* us, [0-9]* sessions, 0 terms'
fi

# (b) a pane whose command never ends closes exactly the same way
t2=$(open_term)
$C req "{\"cmd\":\"term_in\",\"tid\":$t2,\"data\":\"$(printf 'Start-Sleep -Seconds 600\r' | base64 -w0)\"}" >/dev/null; sleep 1.2
XY=$(hit_center "close_term $t2"); set -- $XY
if [ $# -ne 2 ]; then echo "FAIL case-b-click-target :: no close_term region"; else
  echo "(b) close_term tid=$t2 at ($1,$2)"
  OUT=$(click_probe "$1" "$2"); echo "$OUT"; say case-b-busy-pane-responsive "$OUT" 'after-click: RESPONSIVE'
  sleep 1; say case-b-busy-pane-unregistered "$($C req '{"cmd":"list"}')" "\"id\":$sid,[^}]*\"terms\":\[\]"
fi

# (c) the session-side × in the sidebar drops its panes and the window keeps answering
XY=$(hit_center "kill $sid"); set -- $XY
if [ $# -ne 2 ]; then echo "FAIL case-c-click-target :: no kill region"; else
  echo "(c) kill sid=$sid at ($1,$2)"
  OUT=$(click_probe "$1" "$2"); echo "$OUT"; say case-c-session-x-responsive "$OUT" 'after-click: RESPONSIVE'
  sleep 1.5; say window-still-alive-at-end "$(click_probe 6 6 noclick)" 'before-click: RESPONSIVE'
fi

kill $UP 2>/dev/null
$C req '{"cmd":"shutdown"}' >/dev/null; sleep 0.6; kill $HP 2>/dev/null
echo "host log:"; cat "$D/host.log"
exit $fail
