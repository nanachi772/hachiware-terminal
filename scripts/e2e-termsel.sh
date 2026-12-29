#!/bin/bash
# prod143 E2E (offscreen): selecting text on the live terminal screen and copying it; Ctrl+C without a selection still interrupts.
# --tdrag runs the window's own click_at + term_sel_*; --tkeys runs term_copy_key / term_char and sends to the real shell. The clipboard is the real one.
cd "$(dirname "$0")/.." || exit 1
R=$(pwd -W); . "$R/scripts/e2e-bin.sh"; use_bins; E=$R/evidence; P=${PFX:-p143}; D=$R/data-test-tsel
export HACHIWARE_HOME="$D" HACHIWARE_PIPE=hachiware-test-tsel
rm -rf data-test-tsel; mkdir -p data-test-tsel evidence
cat > data-test-tsel/config.json <<JSON
{"default_cwd":"$R","summary_source":"local","title_llm":{"url":"","model":""},"templates":[{"name":"fake","command":"$T/fake-claude.exe","args":["--model","sonnet"],"advisor":"opus"}]}
JSON
C="$T/hachiware-ctl.exe"; UI="$T/hachiware.exe"
stop_stale "$C"
# A tool / CI shell may hand down the "ignore Ctrl+C" flag, which every process below inherits and no interrupt would then work:
# start the host through PowerShell, which clears the flag first (the real app, started from Explorer, never has it).
cat > data-test-tsel/host.ps1 <<PS
Add-Type -Namespace W -Name K -MemberDefinition '[DllImport("kernel32.dll")] public static extern bool SetConsoleCtrlHandler(System.IntPtr h, bool add);'
[W.K]::SetConsoleCtrlHandler([System.IntPtr]::Zero, \$false) | Out-Null
Start-Process -FilePath '$T/hachiware-host.exe' -NoNewWindow -Wait -RedirectStandardError '$D/host.log'
PS
powershell.exe -NoProfile -ExecutionPolicy Bypass -File data-test-tsel/host.ps1 </dev/null >data-test-tsel/ps.log 2>&1 &
trap '$C req "{\"cmd\":\"term_close\",\"tid\":$TID}" >/dev/null 2>&1; $C req "{\"cmd\":\"shutdown\"}" >/dev/null 2>&1' EXIT
for i in $(seq 40); do $C status >/dev/null 2>&1 && break; sleep 0.5; done
$C req '{"cmd":"new","name":"termsel","template":"fake"}' >/dev/null
TID=$($C req '{"cmd":"term_open","sid":1,"cols":60,"rows":22}' | sed 's/.*"tid":\([0-9]*\).*/\1/'); sleep 3
tin(){ $C req "{\"cmd\":\"term_in\",\"tid\":$TID,\"data\":\"$(printf '%s\r' "$1" | base64 -w0)\"}" >/dev/null; sleep ${2:-2}; }
fail=0
chk(){ if echo "$2" | grep -q -- "$3"; then echo "PASS $1"; else echo "FAIL $1 :: $(echo "$2" | grep -a '^t' | head -c 500)"; fail=1; fi; }
run(){ $UI --png "$E/$P-$1.png" --sid 1 "${@:2}" 2>&1; }
tin "cls; echo 'alpha 日本語のテキスト omega   '; echo 'second line   '" 3
A=$(run 0-plain --dump-tareas | grep -a '^tarea' | head -1); echo "$A"
f(){ echo "$A" | sed "s/.* $1=\([0-9.]*\).*/\1/"; }
X=$(f x); Y=$(f y); XR=$(f r); H=$(f ch); H=${H%.*}
ROW0=$((Y + H / 2)); ROW1=$((Y + H + H / 2)); DRAG=$((X + 1)),$ROW0,$((XR - 2)),$ROW1
WANT='alpha 日本語のテキスト omega\\nsecond line'
O=$(run 1-selected --tdrag $DRAG); chk drag-selects "$O" 'selected=true'; chk text-trimmed-two-rows "$O" "^tdrag-text=$WANT\$"
O=$(run 2-copied --clip-text stale --tdrag $DRAG --tkeys "Ctrl+C"); chk ctrl-c-copies "$O" "^tdrag-clip=$WANT\$"; chk ctrl-c-sends-nothing "$O" 'tkeys Ctrl+C: sent="" selected=false'
O=$(run 3-backwards --clip-text stale --tdrag $((XR - 2)),$ROW1,$((X + 1)),$ROW0 --tkeys "Ctrl+Shift+C"); chk ctrl-shift-c-backwards "$O" "^tdrag-clip=$WANT\$"; chk ctrl-shift-c-sends-nothing "$O" 'sent=""'
O=$(run 4-click --clip-text keep --tdrag $((X + 40)),$ROW0,$((X + 40)),$ROW0 --tkeys "Ctrl+Shift+C"); chk click-selects-nothing "$O" 'selected=false'; chk click-keeps-clipboard "$O" '^tdrag-clip=keep$'
# the interrupt, both ways: a loop that appends to a file while it runs
tin "cls; echo 'keep running'; while(1){ Add-Content '$D/ticks.txt' x; sleep -m 200 }" 3
n(){ wc -l < "$D/ticks.txt" 2>/dev/null || echo 0; }
O=$(run 5-running-copy --tdrag $((X + 1)),$ROW0,$((XR - 2)),$ROW0 --tkeys "Ctrl+C;repeat:Ctrl+C"); chk copy-while-running "$O" '^tdrag-clip=keep running$'
sleep 1; N1=$(n); sleep 2; N2=$(n)
[ "$N2" -gt "$N1" ] && echo "PASS copy-did-not-interrupt ($N1 -> $N2)" || { echo "FAIL copy-did-not-interrupt ($N1 -> $N2)"; fail=1; }
O=$(run 6-interrupt --tdrag $((X + 40)),$ROW0,$((X + 40)),$ROW0 --tkeys "Ctrl+C"); chk no-selection-sends-interrupt "$O" 'sent="\\u{3}"'
sleep 2; N3=$(n); sleep 2; N4=$(n)
[ "$N3" = "$N4" ] && echo "PASS interrupt-stopped-the-loop ($N3)" || { echo "FAIL interrupt-stopped-the-loop ($N3 -> $N4)"; fail=1; }
python -I - "$E/$P-0-plain.png" "$E/$P-1-selected.png" "$E/$P-2-copied.png" $X $Y $XR $H <<'PY' && echo "PASS highlight-painted-then-gone" || { echo "FAIL highlight-painted-then-gone"; fail=1; }
import sys
from PIL import Image, ImageChops
a,b,c=(Image.open(p).convert('RGB') for p in sys.argv[1:4]); x,y,r,h=map(int,sys.argv[4:8])
box=(x,y,r,y+2*h-2)  # the focused pane's cursor outline starts 1px above row 2
assert ImageChops.difference(a.crop(box),b.crop(box)).getbbox(), "no highlight"
assert ImageChops.difference(a.crop(box),c.crop(box)).getbbox() is None, "highlight still there after the copy"
PY
[ $fail = 0 ] && echo "ALL PASS" || echo "SOME FAIL"; exit $fail
