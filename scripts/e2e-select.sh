#!/bin/bash
# prod105 E2E (offscreen): selecting chat text with the mouse and copying it with Ctrl+C.
# The drag, the highlight and Ctrl+C run through the window's own sel_down / sel_move / sel_up / chat_copy (--drag, --keys-after-drag);
# the clipboard is the real one (--dump-clip style print). Evidence goes to evidence/${PFX:-p105}-*.png (own prefix, never the old files).
cd "$(dirname "$0")/.." || exit 1
R=$(pwd -W); . "$R/scripts/e2e-bin.sh"; use_bins; E=$R/evidence; P=${PFX:-p105}
export HACHIWARE_HOME="$R/data-test-sel" HACHIWARE_PIPE=hachiware-test-sel
rm -rf data-test-sel; mkdir -p data-test-sel evidence
cat > data-test-sel/config.json <<JSON
{"default_cwd":"$R","summary_source":"local","title_llm":{"url":"","model":""},"templates":[{"name":"fake","command":"$T/fake-claude.exe","args":["--model","sonnet"],"advisor":"opus"}]}
JSON
C="$T/hachiware-ctl.exe"; UI="$T/hachiware.exe"
stop_stale "$C"
"$T/hachiware-host.exe" 2> data-test-sel/host.log & HP=$!
trap 'kill $HP 2>/dev/null' EXIT
sleep 1
$C req '{"cmd":"new","name":"select test","template":"fake"}' >/dev/null
for q in "最初の質問です。ABC 日本語の文章 😀 end1" "二つ目の質問です。second question end2" "三つ目 third end3" "四つ目 fourth end4" "五つ目 fifth end5" "六つ目 sixth end6" "七つ目 seventh end7"; do
  $C req "{\"cmd\":\"send\",\"sid\":1,\"text\":\"$q\"}" >/dev/null; $C watch 8 '"type":"result"' >/dev/null; sleep 0.4
done
fail=0
exit_with() { [ $fail = 0 ] && echo "ALL PASS" || echo "SOME FAIL"; exit $fail; }
chk(){ if echo "$2" | grep -q -- "$3"; then echo "PASS $1"; else echo "FAIL $1 :: $(echo "$2" | head -c 400)"; fail=1; fi; }
nochk(){ if echo "$2" | grep -q -- "$3"; then echo "FAIL $1 :: $(echo "$2" | head -c 400)"; fail=1; else echo "PASS $1"; fi; }
# where to aim: the drawn runs of the view (the long chat is pinned to its bottom: the newest runs are on screen)
fld(){ echo "$1" | sed "s/.* $2=\([0-9]*\)[ ]*.*/\1/"; }   # fld "<run line>" key|x|y|h|len
runs_of(){ grep -a '^run ' | sed -n "$1p"; }
getv(){ echo "$1" | grep -a "^$2" | head -1 | sed "s/^$2//"; }
exit_with() { [ $fail = 0 ] && echo "ALL PASS" || echo "SOME FAIL"; exit $fail; }
RUNS=$($UI --png "$E/$P-0-plain.png" --sid 1 --dump-runs 2>&1 | grep -a '^run ')
echo "$RUNS"
[ -n "$RUNS" ] || { echo "FAIL no-runs"; fail=1; exit_with; }
R0=$(echo "$RUNS" | sed -n 2p); R1=$(echo "$RUNS" | sed -n 3p); R3=$(echo "$RUNS" | sed -n 6p) # run 1 is cut by the top edge, so aim from run 2
K1=$(fld "$R1" key); X1=$(fld "$R1" x); Y1=$(fld "$R1" y); L1=$(fld "$R1" len)
# A. one message, dragged to the far right: the whole block, and Ctrl+C puts exactly that on the clipboard
O=$($UI --png "$E/$P-1-one.png" --sid 1 --drag $X1,$((Y1+8)),2000,$((Y1+8)) --keys-after-drag "Ctrl+C" 2>&1)
chk A-drag-selects-the-whole-block "$O" "sel=Pos($K1, 0)->Pos($K1, $L1)"
TA=$(getv "$O" 'drag-text='); CA=$(getv "$O" 'drag-clip=')
[ -n "$TA" ] && [ "$TA" = "$CA" ] && echo "PASS A-clipboard-equals-selection" || { echo "FAIL A-clipboard-equals-selection :: [$TA] vs [$CA]"; fail=1; }
# B. across messages (run 2 -> run 5): the blocks between are included, joined by a blank line
O=$($UI --png "$E/$P-2-across.png" --sid 1 --drag $(fld "$R0" x),$(( $(fld "$R0" y)+8 )),$(( $(fld "$R3" x)+120 )),$(( $(fld "$R3" y)+8 )) --keys-after-drag "Ctrl+C" 2>&1)
TB=$(getv "$O" 'drag-text='); CB=$(getv "$O" 'drag-clip=')
[ -n "$TB" ] && [ "$TB" = "$CB" ] && echo "PASS B-clipboard-equals-selection" || { echo "FAIL B-clipboard-equals-selection"; fail=1; }
N=$(echo "$CB" | grep -o '\\n\\n' | wc -l); [ "$N" -ge 3 ] && echo "PASS B-spans-four-blocks ($N breaks)" || { echo "FAIL B-spans-four-blocks :: $CB"; fail=1; }
# C. the same drag backwards gives the same text
O=$($UI --png "$E/$P-3-backwards.png" --sid 1 --drag $(( $(fld "$R3" x)+120 )),$(( $(fld "$R3" y)+8 )),$(fld "$R0" x),$(( $(fld "$R0" y)+8 )) --keys-after-drag "Ctrl+C" 2>&1)
TC=$(getv "$O" 'drag-clip='); [ "$TC" = "$CB" ] && echo "PASS C-backwards-drag-same-text" || { echo "FAIL C-backwards-drag-same-text"; fail=1; }
# D. scrolled position (the view is moved 400px toward the top): the runs move; the selection follows the text under the pointer
RS=$($UI --png "$E/$P-4a-scrolled.png" --sid 1 --scroll 400 --dump-runs 2>&1 | grep -a '^run ')
S0=$(echo "$RS" | sed -n 2p); SK=$(fld "$S0" key); SX=$(fld "$S0" x); SY=$(fld "$S0" y); SL=$(fld "$S0" len)
K0=$(fld "$R0" key)
[ "$SK" -lt "$K0" ] && echo "PASS D-scrolled-view-shows-earlier-blocks (key $SK < $K0)" || { echo "FAIL D-scrolled-view-shows-earlier-blocks"; fail=1; }
O=$($UI --png "$E/$P-4-scrolled-select.png" --sid 1 --scroll 400 --drag $SX,$((SY+8)),2000,$((SY+8)) --keys-after-drag "Ctrl+C" 2>&1)
chk D-scrolled-selection "$O" "sel=Pos($SK, 0)->Pos($SK, $SL)"
TD=$(getv "$O" 'drag-text='); CD=$(getv "$O" 'drag-clip=')
[ -n "$TD" ] && [ "$TD" = "$CD" ] && echo "PASS D-scrolled-clipboard-equals-selection" || { echo "FAIL D-scrolled-clipboard-equals-selection :: [$TD] [$CD]"; fail=1; }
# E. select, then type: the selection ends, Ctrl+C copies the box (as before)
O=$($UI --png "$E/$P-5-typed.png" --sid 1 --typed "boxtext" --drag $X1,$((Y1+8)),2000,$((Y1+8)) --keys-after-drag "type:Z;Ctrl+C" 2>&1)
chk E-typing-ends-the-selection "$O" '^drag-text=$'
chk E-ctrl-c-copies-the-box "$O" '^drag-clip=boxtextZ$'
# F. no selection at all: Ctrl+C is the box, unchanged (the old --keys path, before any frame)
O=$($UI --png "$E/$P-6-box.png" --sid 1 --typed "only the box" --clip-text "stale" --keys "Ctrl+C" --dump-clip 2>&1)
chk F-no-selection-ctrl-c-copies-the-box "$O" '^clip=only the box$'
# G. a plain click (press and release in place) leaves no selection; Ctrl+C is the box
O=$($UI --png "$E/$P-7-click.png" --sid 1 --typed "box2" --drag $((X1+80)),$((Y1+8)),$((X1+80)),$((Y1+8)) --keys-after-drag "Ctrl+C" 2>&1)
chk G-click-without-drag-no-selection "$O" 'sel=none'
chk G-ctrl-c-copies-the-box "$O" '^drag-clip=box2$'
# H. a press outside the reading area (the sidebar) starts nothing
O=$($UI --png "$E/$P-8-sidebar.png" --sid 1 --drag 100,300,300,400 2>&1)
chk H-sidebar-press-starts-nothing "$O" 'drag started=false'
# I. the highlight is really drawn: the picture with a selection differs from the plain one, only inside the chat column
python -I - "$E/$P-0-plain.png" "$E/$P-2-across.png" <<'PY' && echo "PASS I-highlight-painted" || { echo "FAIL I-highlight-painted"; fail=1; }
import sys
from PIL import Image, ImageChops
a=Image.open(sys.argv[1]).convert('RGB'); b=Image.open(sys.argv[2]).convert('RGB')
box=(300,100,1160,660)  # the chat column (the sidebar mascot animates on its own)
bb=ImageChops.difference(a.crop(box),b.crop(box)).getbbox(); print("diff bbox in the chat column",bb)
assert bb, "no highlight painted"
assert ImageChops.difference(a.crop((0,0,300,40)),b.crop((0,0,300,40))).getbbox() is None, "title bar must not change"
PY
exit_with
