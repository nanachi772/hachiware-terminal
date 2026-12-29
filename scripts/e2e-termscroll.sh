#!/bin/bash
# prod144 E2E (offscreen): the mouse wheel on a terminal pane (history, back to the bottom, selection, programs that take the mouse).
# --wheel-at / "wheel:N" run the window's own term_wheel; --tdrag / --tkeys as in e2e-termsel.sh. Real shell, real clipboard.
cd "$(dirname "$0")/.." || exit 1
R=$(pwd -W); . "$R/scripts/e2e-bin.sh"; use_bins; E=$R/evidence; P=${PFX:-p144}; D=$R/data-test-tscroll
export HACHIWARE_HOME="$D" HACHIWARE_PIPE=hachiware-test-tscroll
rm -rf data-test-tscroll; mkdir -p data-test-tscroll evidence
cat > data-test-tscroll/config.json <<JSON
{"default_cwd":"$R","summary_source":"local","title_llm":{"url":"","model":""},"templates":[{"name":"fake","command":"$T/fake-claude.exe","args":["--model","sonnet"],"advisor":"opus"}]}
JSON
C="$T/hachiware-ctl.exe"; UI="$T/hachiware.exe"
stop_stale "$C"
# the host is started through PowerShell, which clears an inherited "ignore Ctrl+C" flag first (see e2e-termsel.sh)
cat > data-test-tscroll/host.ps1 <<PS
Add-Type -Namespace W -Name K -MemberDefinition '[DllImport("kernel32.dll")] public static extern bool SetConsoleCtrlHandler(System.IntPtr h, bool add);'
[W.K]::SetConsoleCtrlHandler([System.IntPtr]::Zero, \$false) | Out-Null
Start-Process -FilePath '$T/hachiware-host.exe' -NoNewWindow -Wait -RedirectStandardError '$D/host.log'
PS
powershell.exe -NoProfile -ExecutionPolicy Bypass -File data-test-tscroll/host.ps1 </dev/null >data-test-tscroll/ps.log 2>&1 &
trap '$C req "{\"cmd\":\"term_close\",\"tid\":$TID}" >/dev/null 2>&1; $C req "{\"cmd\":\"shutdown\"}" >/dev/null 2>&1' EXIT
for i in $(seq 40); do $C status >/dev/null 2>&1 && break; sleep 0.5; done
$C req '{"cmd":"new","name":"termscroll","template":"fake"}' >/dev/null
TID=$($C req '{"cmd":"term_open","sid":1,"cols":60,"rows":22}' | sed 's/.*"tid":\([0-9]*\).*/\1/'); sleep 3
tin(){ $C req "{\"cmd\":\"term_in\",\"tid\":$TID,\"data\":\"$(printf '%s\r' "$1" | base64 -w0)\"}" >/dev/null; sleep ${2:-2}; }
fail=0
run(){ $UI --png "$E/$P-$1.png" --sid 1 "${@:2}" 2>&1; }
pass(){ echo "PASS $1"; }; bad(){ echo "FAIL $1 :: $(echo "$2" | grep -a '^[tw]' | head -c 600)"; fail=1; }
clip(){ echo "$1" | grep -a '^tdrag-clip=' | sed 's/^tdrag-clip=//'; }
atbottom(){ echo "$1" | grep -a "$2" | tail -1 | sed 's/.*offset=\([0-9]*\) total=\([0-9]*\) len=\([0-9]*\).*/\1 \2 \3/' | { read o t l; [ -n "$l" ] && [ $((o + l)) = "$t" ]; }; }

tin "cls; 1..300 | ForEach-Object { 'row ' + \$_ }" 4
A=$(run 0-bottom --dump-tareas | grep -a '^tarea' | head -1); echo "$A"
f(){ echo "$A" | sed "s/.* $1=\([0-9.]*\).*/\1/"; }
X=$(f x); Y=$(f y); XR=$(f r); H=$(f ch); H=${H%.*}
PX=$((X + 40)); PY=$((Y + H / 2)); DRAG=$((X + 1)),$PY,$((XR - 2)),$PY
O=$(run 1-newest --clip-text stale --tdrag $DRAG --tkeys "Ctrl+C"); TOP=$(clip "$O"); N=${TOP#row }
[ "$TOP" != "$N" ] && [ "$N" -gt 200 ] && pass "bottom-view-top-row ($TOP)" || bad bottom-view-top-row "$O"
O=$(run 2-scrolled --clip-text stale --wheel-at $PX,$PY,10 --tdrag $DRAG --tkeys "Ctrl+C;wheel:-100")
[ "$(clip "$O")" = "row $((N - 30))" ] && pass "wheel-up-shows-30-rows-back ($(clip "$O"))" || bad wheel-up-shows-30-rows-back "$O"
atbottom "$O" '^wheel -100' && pass wheel-down-returns-to-bottom || bad wheel-down-returns-to-bottom "$O"
O=$(run 3-oldest --clip-text stale --wheel-at $PX,$PY,500 --tdrag $((X + 1)),$PY,$((XR - 2)),$((PY + 3 * H)) --tkeys "Ctrl+C")
clip "$O" | grep -q 'row 1\\n' && pass "oldest-output-reachable ($(clip "$O"))" || bad oldest-output-reachable "$O"
O=$(run 4-select-then-wheel --clip-text stale --tdrag $DRAG --tkeys "wheel:5;Ctrl+C")
[ "$(clip "$O")" = "$TOP" ] && pass copy-after-wheel-is-the-selected-text || bad copy-after-wheel-is-the-selected-text "$O"
# selected at 30 rows back, then 6 rows toward the bottom: that row is out of view, so the picture equals a plain view 24 rows back
O=$(run 5-band --wheel-at $PX,$PY,10 --tdrag $DRAG --tkeys "wheel:-2")
run 5-plain --wheel-at $PX,$PY,8 --tdrag $PX,$PY,$PX,$PY >/dev/null   # a click redraws the frame after the wheel
python -I -c '
import sys
from PIL import Image, ImageChops
a,b=(Image.open(p).convert("RGB") for p in sys.argv[1:3]); x,y,r,h=map(int,sys.argv[3:7])
assert ImageChops.difference(a.crop((x,y,r,y+h-2)),b.crop((x,y,r,y+h-2))).getbbox() is None, "band stayed on the screen row"
' "$E/$P-5-band.png" "$E/$P-5-plain.png" $X $Y $XR $H && pass band-leaves-with-its-row || bad band-leaves-with-its-row "$O"
# 2 notches up = 6 rows: a band selected on row 0 must now sit on row 6 and nowhere else (colour read at the textless right edge)
O=$(run 5-moved --tdrag $DRAG --tkeys "wheel:2")
python -I -c '
import sys
from PIL import Image
a=Image.open(sys.argv[1]).convert("RGB"); r,y,h=map(int,sys.argv[2:5])
row=lambda i:a.getpixel((r-4,y+i*h+h//2))
assert row(6)!=row(0) and row(0)==row(5)==row(7), [row(i) for i in (0,5,6,7)]
' "$E/$P-5-moved.png" $XR $Y $H && pass band-moves-with-its-row || bad band-moves-with-its-row "$O"
O=$(run 6-type --wheel-at $PX,$PY,10 --tdrag $PX,$PY,$PX,$PY --tkeys "type: ")
atbottom "$O" '^tkeys type' && pass typing-returns-to-bottom || bad typing-returns-to-bottom "$O"
O=$(run 7-chat --wheel-at 500,300,2); echo "$O" | grep -q '^wheel 2: chat scroll=120' && pass wheel-over-chat-scrolls-chat || bad wheel-over-chat-scrolls-chat "$O"
# programs that take the screen or the mouse, through the real ConPTY: what they read from stdin is logged to a file
cat > data-test-tscroll/app.js <<'JS'
const fs=require('fs'); const [mode,log]=process.argv.slice(2);
process.stdin.setRawMode(true); process.stdout.write(mode==='mouse'?'\x1b[?1000h\x1b[?1006h':'\x1b[?1049h');
process.stdin.on('data',d=>{fs.appendFileSync(log,JSON.stringify(d.toString())+'\n'); if(d.toString()==='q'){process.stdout.write('\x1b[?1000l\x1b[?1006l\x1b[?1049l'); process.exit(0);}});
JS
tin " " 1
for MODE in mouse alt; do
  [ $MODE = mouse ] && WANT='\[<64;' || WANT='\[A'
  tin "cls; node '$D/app.js' $MODE '$D/$MODE.log'" 3
  O=$(run 8-$MODE --wheel-at $PX,$PY,1); sleep 1
  echo "$O" | grep -a '^wheel' | grep -q "$WANT" && pass "$MODE-wheel-is-sent" || bad "$MODE-wheel-is-sent" "$O"
  grep -q "$WANT" "$D/$MODE.log" 2>/dev/null && pass "$MODE-program-receives-it ($(head -c 80 "$D/$MODE.log"))" || { echo "FAIL $MODE-program-receives-it :: $(head -c 200 "$D/$MODE.log" 2>/dev/null)"; fail=1; }
  $C req "{\"cmd\":\"term_in\",\"tid\":$TID,\"data\":\"$(printf q | base64 -w0)\"}" >/dev/null; sleep 1.5
done
[ $fail = 0 ] && echo "ALL PASS" || echo "SOME FAIL"; exit $fail
