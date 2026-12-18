#!/bin/bash
# prod59: Board mode E2E (offscreen). Host + fake-claude with one session per lane, then the real UI model rendered / clicked through
# the same hit_at + do_act the window uses (--click), with --dump-board printing the state after each step.
# Run with HACHIWARE_BIN=<dir with the built exes> (the prod59 build is target-dev43/release).
cd "$(dirname "$0")/.." || exit 1
R=$(pwd -W); . "$R/scripts/e2e-bin.sh"; use_bins; E=$R/evidence
export HACHIWARE_HOME="$R/data-test-board" HACHIWARE_PIPE=hachiware-test-board
rm -rf data-test-board; mkdir -p data-test-board evidence
FLP=${E2E_FLP:-18093}
cat > data-test-board/config.json <<JSON
{"default_cwd":"$R","summary_source":"local","title_llm":{"url":"http://127.0.0.1:$FLP","model":""},"templates":[{"name":"fake","command":"$T/fake-claude.exe","args":["--model","sonnet"],"advisor":"opus"}]}
JSON
C="$T/hachiware-ctl.exe"; UI="$T/hachiware.exe"
stop_stale "$C"
"$T/fake-llm.exe" $FLP & FL=$!; sleep 0.3
"$T/hachiware-host.exe" 2> data-test-board/host.log & HP=$!
sleep 1
fail=0
chk(){ if echo "$2" | grep -aq -- "$3"; then echo "PASS $1"; else echo "FAIL $1 :: $(echo "$2" | head -c 260)"; fail=1; fi; }
nochk(){ if echo "$2" | grep -aq -- "$3"; then echo "FAIL $1 :: $(echo "$2" | grep -a -- "$3" | head -c 200)"; fail=1; else echo "PASS $1"; fi; }
# prod137: the top icon cells (sidebar header row) must be pairwise disjoint, and no other top cell may contain an icon's centre.
top_hits_check(){ local out rc; out=$(printf '%s\n' "$1" | awk '
  $1=="hit" && $3>=40 && $5<=72 && $4<=280 { ll[n]=$2; tt[n]=$3; rr[n]=$4; bb[n]=$5; act[n]=$6; n++ }
  END {
    bad=0
    for(i=0;i<n;i++){ cx=(ll[i]+rr[i])/2; cy=(tt[i]+bb[i])/2
      for(j=0;j<n;j++) if(i!=j){
        if(ll[i]<rr[j] && ll[j]<rr[i] && tt[i]<bb[j] && tt[j]<bb[i]){ printf "overlap %s and %s\n", act[i], act[j]; bad=1 }
        if(cx>=ll[j] && cx<rr[j] && cy>=tt[j] && cy<bb[j]){ printf "centre of %s stolen by %s\n", act[i], act[j]; bad=1 }
      }
    }
    if(n<3){ printf "too few top hits (%d)\n", n; bad=1 }
    exit bad
  }'); rc=$?; if [ $rc -eq 0 ] && [ -z "$out" ]; then echo "PASS $2"; else echo "FAIL $2 :: $out"; fail=1; fi; }
hdr_hit(){ printf '%s\n' "$1" | awk -v a="$2" '$1=="hit" && $6==a && $3>=40 && $5<=72 && $4<=280 { print; exit }'; }
hdr_xy(){ hdr_hit "$1" "$2" | awk '{printf "%d,%d", int(($2+$4)/2), int(($3+$5)/2)}'; }
sid(){ sed 's/.*"sid":\([0-9]*\).*/\1/'; }
new(){ $C req "{\"cmd\":\"new\",\"name\":\"$1\",\"template\":\"fake\"}" | sid; }
snd(){ $C req "{\"cmd\":\"send\",\"sid\":$1,\"text\":\"$2\"}" >/dev/null; }
# one session per lane (the id is whatever the host hands out)
S_Q=$(new "キュー 未開始");                       # never sent anything
S_RUN=$(new "実行中 長い作業"); snd $S_RUN "hello veryslow"        # holds ~14 s
S_APR=$(new "承認待ち"); snd $S_APR "run a tool please"; $C watch 8 control_request >/dev/null
S_INP=$(new "インプット待ち"); snd $S_INP "hi"; sleep 1.2
S_LIM=$(new "制限で停止"); snd $S_LIM "limitstop"; sleep 1.2
S_ERR=$(new "エラーで終了"); snd $S_ERR "errstop"; sleep 1.2
S_DON=$(new "完了 確認前"); snd $S_DON "hi"; sleep 1.2; $C req "{\"cmd\":\"kill\",\"sid\":$S_DON}" >/dev/null; sleep 1.5
echo "sessions: q=$S_Q run=$S_RUN apr=$S_APR inp=$S_INP lim=$S_LIM err=$S_ERR done=$S_DON"
# -------- 1. the five lanes, by the real state of each session
B=$($UI --png "$E/ui-board-1-lanes.png" --board --dump-board 2>&1)
chk board-on "$B" '^board on=1 drawer=0 '
chk lane1-queue-holds-unstarted-and-limit "$B" "^board-col 1 キュー | $S_Q,$S_LIM\$"
chk lane2-running "$B" "^board-col 2 実行中 | $S_RUN\$"
chk lane3-approval "$B" "^board-col 3 承認待ち | $S_APR\$"
chk lane4-input-wait "$B" "^board-col 4 インプット待ち | $S_INP\$"
chk lane5-review-holds-done-and-error "$B" "^board-col 5 レビュー待ち | $S_ERR,$S_DON\$"
# -------- 2. the toggle: normal -> Board -> normal, by clicking the SAME point
N=$($UI --png "$E/p137-dot-normal.png" --sid $S_INP --dump-hits 2>&1)
top_hits_check "$N" "top-icons-do-not-overlap-dot-normal"
BT=$(hdr_hit "$N" board_toggle)
chk toggle-button-in-the-list-header "$BT" 'board_toggle'
chk dot-header-has-picker "$(hdr_hit "$N" agent_menu)" 'agent_menu$'
chk dot-header-has-archive "$(hdr_hit "$N" arch_open)" 'arch_open$'
chk dot-header-has-new "$(hdr_hit "$N" new)" ' new$'
CX=$(echo "$BT" | awk '{printf "%d", int(($2+$4)/2)}'); CY=$(echo "$BT" | awk '{printf "%d", int(($3+$5)/2)}')
X1=$($UI --png data-test-board/t1.png --sid $S_INP --click "$CX,$CY" --dump-board 2>&1)
chk board-centre-clicks-board-toggle "$X1" '^click .* -> board_toggle$'
chk click-enters-board "$X1" '^board on=1 drawer=0 '
BB=$($UI --png "$E/p137-dot-board.png" --board --dump-hits 2>&1)
top_hits_check "$BB" "top-icons-do-not-overlap-dot-board"
chk board-view-has-the-button-at-the-same-spot "$(hdr_hit "$BB" board_toggle)" "^hit $(echo "$BT" | cut -d' ' -f2-5) board_toggle\$"
X2=$($UI --png data-test-board/t3.png --board --click "$CX,$CY" --dump-board 2>&1)
chk board-view-centre-clicks-board-toggle "$X2" '^click .* -> board_toggle$'
chk second-click-returns "$X2" '^after click:'; chk second-click-board-off "$(echo "$X2" | grep -a '^board on=' | tail -1)" '^board on=0 '
# the other top icons resolve to themselves at their centres too (Board is proven by the click above)
AM=$($UI --png data-test-board/t-agent.png --sid $S_INP --click "$(hdr_xy "$N" agent_menu)" --settle 200 2>&1)
chk top-picker-centre-clicks-agent-menu "$AM" '^click .* -> agent_menu$'
AR=$($UI --png data-test-board/t-arch.png --sid $S_INP --click "$(hdr_xy "$N" arch_open)" --settle 200 2>&1)
chk top-archive-centre-clicks-arch-open "$AR" '^click .* -> arch_open$'
# -------- 2b. prod137: the non-dot look (--flat) also reaches Board, with the same cell in both views and disjoint top icons
FN=$($UI --png "$E/p137-flat-normal.png" --flat --sid $S_INP --dump-hits 2>&1)
top_hits_check "$FN" "top-icons-do-not-overlap-flat-normal"
chk flat-toggle-button-in-the-list-header "$(hdr_hit "$FN" board_toggle)" 'board_toggle$'
chk flat-header-has-picker "$(hdr_hit "$FN" agent_menu)" 'agent_menu$'
chk flat-header-has-orchestrator "$(hdr_hit "$FN" new_orch)" 'new_orch$'
chk flat-header-has-new "$(hdr_hit "$FN" new)" ' new$'
FC=$(hdr_xy "$FN" board_toggle)
FX1=$($UI --png data-test-board/t-flat1.png --flat --sid $S_INP --click "$FC" --dump-board 2>&1)
chk flat-click-centre-clicks-board-toggle "$FX1" '^click .* -> board_toggle$'
chk flat-click-enters-board "$FX1" '^board on=1 drawer=0 '
FB=$($UI --png "$E/p137-flat-board.png" --flat --board --dump-hits 2>&1)
top_hits_check "$FB" "top-icons-do-not-overlap-flat-board"
chk flat-board-view-same-spot "$(hdr_hit "$FB" board_toggle)" "^hit $(hdr_hit "$FN" board_toggle | cut -d' ' -f2-5) board_toggle\$"
FX2=$($UI --png data-test-board/t-flat2.png --flat --board --click "$FC" --dump-board 2>&1)
chk flat-board-centre-clicks-board-toggle "$FX2" '^click .* -> board_toggle$'
chk flat-second-click-returns "$(echo "$FX2" | grep -a '^board on=' | tail -1)" '^board on=0 '
# the normal view is still the sidebar + chat (no Board lanes)
nochk normal-view-has-no-lane-hits "$N" ' board_pick '
# the sidebar is folded in Board mode: no session card hits, no archive box
nochk board-folds-the-sidebar "$BB" ' select '
nochk board-has-no-archive-box "$BB" ' arch_open$'
# the mascot (cat) and settings door survive in Board mode
chk board-keeps-the-cat "$BB" ' mascot$'; chk board-keeps-settings "$BB" ' set_open$'
# -------- 3. card -> drawer (right side), content of that session, close by the x
chk cards-are-pickable "$BB" " board_pick $S_APR\$"
APR=$(echo "$BB" | grep -a " board_pick $S_APR\$" | head -1); AX=$(echo "$APR" | awk '{printf "%d", int(($2+$4)/2)}'); AY=$(echo "$APR" | awk '{printf "%d", int(($3+$5)/2)}')
D1=$($UI --png "$E/ui-board-2-drawer-approval.png" --board --click "$AX,$AY" --dump-board 2>&1)
chk pick-opens-the-drawer "$(echo "$D1" | grep -a '^board on=' | tail -1)" "^board on=1 drawer=1 cur=$S_APR "
D2=$($UI --png "$E/ui-board-2-drawer-approval.png" --board-open $S_APR --dump-hits --dump-board 2>&1)
chk drawer-close-x "$D2" ' board_close$'
chk drawer-shows-the-answer-buttons "$D2" ' answer$'
chk drawer-has-the-input "$D2" ' focus_chat$'
nochk drawer-has-no-terminal-button "$D2" ' open_term$'
# the drawer sits over the right edge (about 600 px of 1280) and takes the clicks over it
DR=$(echo "$D2" | grep -a ' board_close$' | head -1); DL=$(echo "$DR" | awk '{print $2}')
if [ "${DL:-0}" -gt 600 ] && [ "${DL:-0}" -lt 1280 ]; then echo "PASS drawer-close-is-on-the-right ($DL)"; else echo "FAIL drawer-close-is-on-the-right ($DL)"; fail=1; fi
CL=$(echo "$DR" | awk '{printf "%d,%d", int(($2+$4)/2), int(($3+$5)/2)}')
D3=$($UI --png data-test-board/t4.png --board-open $S_APR --click "$CL" --dump-board 2>&1)
chk x-closes-the-drawer "$(echo "$D3" | grep -a '^board on=' | tail -1)" "^board on=1 drawer=0 cur=$S_APR "
D4=$($UI --png data-test-board/t5.png --board-open $S_APR --board-esc --dump-board 2>&1)
chk esc-closes-the-drawer "$D4" '^board-esc closed=true'; chk esc-leaves-board-on "$(echo "$D4" | grep -a '^board on=')" '^board on=1 drawer=0 '
# -------- 4. outside click: on by default (prod85), off only when the setting says so
BH=$($UI --png data-test-board/t6.png --board-open $S_APR --dump-hits --dump-board 2>&1)
chk outside-close-default-on "$BH" ' outside_close=1 '
O1=$($UI --png data-test-board/t7.png --board-open $S_APR --click 150,520 --dump-board 2>&1)
chk outside-click-closes-by-default "$(echo "$O1" | grep -a '^board on=' | tail -1)" '^board on=1 drawer=0 '
$C req '{"cmd":"config_set","board_outside_close":false}' >/dev/null
O1b=$($UI --png data-test-board/t7b.png --board-open $S_APR --click 150,520 --dump-board 2>&1)
chk outside-click-keeps-drawer-when-off "$(echo "$O1b" | grep -a '^board on=' | tail -1)" '^board on=1 drawer=1 '
$C req '{"cmd":"config_set","board_outside_close":true}' >/dev/null
O2=$($UI --png data-test-board/t8.png --board-open $S_APR --click 150,520 --dump-board 2>&1)
chk outside-click-closes-when-on "$(echo "$O2" | grep -a '^board on=' | tail -1)" '^board on=1 drawer=0 '
O3=$($UI --png data-test-board/t9.png --board-open $S_APR --board-scroll 100 --click 150,520 --dump-board 2>&1)
chk outside-close-keeps-scroll-and-selection "$(echo "$O3" | grep -a '^board on=' | tail -1)" "^board on=1 drawer=0 cur=$S_APR scroll=100 "
# a click on the drawer itself never closes it, even with the setting on
O4=$($UI --png data-test-board/t10.png --board-open $S_APR --click 1000,500 --dump-board 2>&1)
chk click-inside-drawer-keeps-it "$(echo "$O4" | grep -a '^board on=' | tail -1)" '^board on=1 drawer=1 '
$C req '{"cmd":"config_set","board_outside_close":false}' >/dev/null
# the settings row that switches it
SET=$($UI --png "$E/ui-board-3-settings.png" --board --settings --dump-hits 2>&1)
chk settings-row-9 "$SET" ' set_row 8$'
SR=$(echo "$SET" | grep -a ' set_row 8$' | head -1); SC=$(echo "$SR" | awk '{printf "%d,%d", int(($2+$4)/2), int(($3+$5)/2)}')
# prod68: the row opens a list now; picking "オン" (row 1 of the list) is what saves
OL=$($UI --png data-test-board/t11l.png --board --settings --optpick 8 --dump-hits 2>&1); OC=$(echo "$OL" | grep -a ' pick_font 1$' | head -1 | awk '{printf "%d,%d", int(($2+$4)/2), int(($3+$5)/2)}')
$UI --png data-test-board/t11.png --board --settings --optpick 8 --click "$OC" >/dev/null 2>&1; sleep 0.5
chk settings-row-writes-the-host-config "$($C req '{"cmd":"config_get"}')" '"board_outside_close":true'
$C req '{"cmd":"config_set","board_outside_close":false}' >/dev/null
# -------- 5. the board scrolls sideways, and the drawer does not move it
W0=$($UI --png "$E/ui-board-4-scrolled.png" --board --board-wheel -2 --dump-board --dump-hits 2>&1)
chk board-overflows-the-window "$W0" ' max_scroll=120$'
chk wheel-scrolls-the-board "$(echo "$W0" | grep -a '^board on=')" ' scroll=120 '
W1=$($UI --png data-test-board/t12.png --board --board-wheel 3 --dump-board 2>&1)
chk wheel-clamps-at-the-start "$W1" ' scroll=0 '
W2=$($UI --png data-test-board/t12b.png --board --board-wheel -1 --dump-board 2>&1)
chk wheel-moves-by-notches "$W2" ' scroll=60 '
H0=$($UI --png data-test-board/t13.png --board --board-scroll 80 --dump-hits 2>&1 | grep -a " board_pick $S_INP\$")
H1=$($UI --png data-test-board/t14.png --board-open $S_APR --board-scroll 80 --dump-hits 2>&1 | grep -a " board_pick $S_INP\$")
if [ -n "$H0" ] && [ "$H0" = "$H1" ]; then echo "PASS drawer-does-not-move-the-lanes"; else echo "FAIL drawer-does-not-move-the-lanes :: [$H0] vs [$H1]"; fail=1; fi
# -------- 6. the lane tells the truth when states move: approve -> the approval card leaves its lane
$C req "{\"cmd\":\"answer\",\"sid\":$S_APR,\"request_id\":\"req_1\",\"allow\":true,\"input\":{}}" >/dev/null; $C watch 8 '"type":"result"' >/dev/null; sleep 1.2
M=$($UI --png data-test-board/t15.png --board --dump-board 2>&1)
chk answered-session-moves-to-input-wait "$M" "^board-col 4 インプット待ち | .*$S_APR"
nochk answered-session-left-approval-lane "$M" '^board-col 3 承認待ち | [0-9]'
# -------- 7. 確認済み: archives and removes (done + error), read-only opening does not remove
O5=$($UI --png data-test-board/t16.png --board-open $S_DON --dump-board 2>&1)
chk opening-a-review-card-keeps-it-in-the-lane "$O5" "^board-col 5 レビュー待ち | .*$S_DON"
RV=$($UI --png "$E/ui-board-5-review.png" --board --board-scroll 120 --dump-hits 2>&1)
chk review-cards-have-confirm "$RV" " board_done $S_DON\$"; chk error-card-has-confirm "$RV" " board_done $S_ERR\$"
nochk only-review-cards-have-confirm "$RV" " board_done $S_INP\$"
DN=$(echo "$RV" | grep -a " board_done $S_DON\$" | head -1); DX=$(echo "$DN" | awk '{printf "%d,%d", int(($2+$4)/2), int(($3+$5)/2)}')
$UI --png data-test-board/t17.png --board --board-scroll 120 --click "$DX" --settle 1500 --dump-board >/dev/null 2>&1; sleep 1
A=$($UI --png data-test-board/t18.png --board --dump-board 2>&1)
nochk confirmed-done-card-left-the-board "$A" "^board-col 5 レビュー待ち | .*$S_DON"
chk archive-keeps-the-record "$($C req '{"cmd":"archive","q":"","limit":0}')" '完了 確認前'
EN=$(echo "$RV" | grep -a " board_done $S_ERR\$" | head -1); EX=$(echo "$EN" | awk '{printf "%d,%d", int(($2+$4)/2), int(($3+$5)/2)}')
$UI --png data-test-board/t19.png --board --board-scroll 120 --click "$EX" --settle 4000 --dump-board >/dev/null 2>&1; sleep 1
A2=$($UI --png "$E/ui-board-6-after-confirm.png" --board --dump-board 2>&1)
nochk confirmed-error-card-left-the-board "$A2" "^board-col 5 レビュー待ち | .*$S_ERR"
chk archive-keeps-the-error-record "$($C req '{"cmd":"archive","q":"","limit":0}')" 'エラーで終了'
# the rest stay where they were
chk other-lanes-untouched "$A2" "^board-col 1 キュー | $S_Q,$S_LIM\$"
# -------- 7b. prod75: tilt scrolls the lanes like the wheel; the pin has NO width condition - it fixes at 1920 and 1280,
# pinned lanes get (width - drawer) and scroll there, and unpinning returns to the overlapping drawer
chk tilt-right-scrolls-the-lanes-right "$($UI --png data-test-board/p73a.png --board --w 800 --board-tilt 2 --dump-board 2>&1)" 'scroll=120 '
chk tilt-left-stops-at-the-left-edge "$($UI --png data-test-board/p73b.png --board --w 800 --board-tilt -3 --dump-board 2>&1)" 'scroll=0 '
chk tilt-matches-the-vertical-wheel "$($UI --png data-test-board/p73c.png --board --w 800 --board-wheel -2 --dump-board 2>&1)" 'scroll=120 '
# evidence: 1920 px wide, drawer fixed beside the lanes
PW=$($UI --png "$E/ui-board-7-pinned.png" --board --board-open $S_INP --board-pin --w 1920 --dump-board --dump-hits 2>&1)
chk pin-1920-fixed-lanes-get-width-minus-drawer "$(echo "$PW" | grep -a '^board pin=')" '^board pin=1 pinned=1 view_w=1320 max_scroll=80$'
chk pin-button-is-in-the-drawer-header "$PW" '^hit .* board_pin$'
nochk pinned-drawer-has-no-outside-click-eater "$(echo "$PW" | grep -a ' board_close$' | awk '$4-$2 > 1000')" 'board_close'
OVER19=$(echo "$PW" | grep -a ' board_pick ' | awk '$4 > 1321' | head -1)
if [ -z "$OVER19" ]; then echo "PASS pinned-1920-cards-stay-left-of-drawer"; else echo "FAIL pinned-1920-cards-stay-left-of-drawer :: $OVER19"; fail=1; fi
P19B=$($UI --png data-test-board/p75-1920-pinbtn.png --board --board-open $S_INP --w 1920 --dump-hits 2>&1)
P19H=$(echo "$P19B" | grep -a ' board_pin$' | head -1)
chk pin-button-at-1920 "$P19H" 'board_pin'
P19C=$(echo "$P19H" | awk '{printf "%d,%d", int(($2+$4)/2), int(($3+$5)/2)}')
chk pin-click-fixes-at-1920 "$($UI --png data-test-board/p75-1920-pinned-click.png --board --board-open $S_INP --w 1920 --click "$P19C" --dump-board 2>&1 | grep -a '^board pin=')" '^board pin=1 pinned=1 view_w=1320 max_scroll=80$'
# 1280: the user's narrow window pins too; the lanes scroll inside the 680 px that is left
P12B=$($UI --png data-test-board/p75-1280-pinbtn.png --board --board-open $S_INP --w 1280 --dump-hits 2>&1)
P12H=$(echo "$P12B" | grep -a ' board_pin$' | head -1)
chk pin-button-at-1280 "$P12H" 'board_pin'
P12C=$(echo "$P12H" | awk '{printf "%d,%d", int(($2+$4)/2), int(($3+$5)/2)}')
P12S=$($UI --png data-test-board/p75-1280-pinned.png --board --board-open $S_INP --w 1280 --click "$P12C" --dump-board --dump-hits 2>&1)
chk pin-click-fixes-at-1280 "$(echo "$P12S" | grep -a '^board pin=')" '^board pin=1 pinned=1 view_w=680 max_scroll=720$'
P12P=$($UI --png data-test-board/p75-1280-pinned-hits.png --board --board-open $S_INP --board-pin --w 1280 --dump-hits 2>&1)
OVER12=$(echo "$P12P" | grep -a ' board_pick ' | awk '$4 > 681' | head -1)
if [ -z "$OVER12" ]; then echo "PASS pinned-1280-cards-stay-left-of-drawer"; else echo "FAIL pinned-1280-cards-stay-left-of-drawer :: $OVER12"; fail=1; fi
chk pinned-1280-scrolls-in-the-view-width "$($UI --png data-test-board/p75-1280-pinned-wheel.png --board --board-open $S_INP --w 1280 --board-pin --board-wheel -2 --dump-board 2>&1 | grep -a '^board on=')" 'scroll=120 '
chk unpin-returns-to-overlap "$($UI --png data-test-board/p75-1280-unpinned.png --board --board-open $S_INP --w 1280 --board-pin --click "$P12C" --dump-board 2>&1 | grep -a '^board pin=')" '^board pin=0 pinned=0 view_w=1280 max_scroll=120$'
P12O=$($UI --png data-test-board/p75-1280-overlap.png --board --board-open $S_INP --w 1280 --dump-hits 2>&1)
OVER12O=$(echo "$P12O" | grep -a ' board_pick ' | awk '$4 > 700' | head -1)
if [ -n "$OVER12O" ]; then echo "PASS unpinned-1280-lanes-run-under-the-drawer"; else echo "FAIL unpinned-1280-lanes-run-under-the-drawer"; fail=1; fi
# pinned: outside click never closes (even with the setting on); Esc and 閉じる always close
$C req '{"cmd":"config_set","board_outside_close":true}' >/dev/null
chk pinned-outside-click-keeps-the-drawer "$($UI --png data-test-board/p75-1280-outside.png --board --board-open $S_INP --board-pin --w 1280 --click 150,520 --dump-board 2>&1 | grep -a '^board on=' | tail -1)" '^board on=1 drawer=1 '
$C req '{"cmd":"config_set","board_outside_close":false}' >/dev/null
chk esc-closes-a-pinned-drawer "$($UI --png data-test-board/p75-1280-esc.png --board --board-open $S_INP --board-pin --w 1280 --board-esc --dump-board 2>&1 | grep -a '^board on=')" '^board on=1 drawer=0 '
P12CL=$(echo "$P12B" | grep -a ' board_close$' | head -1 | awk '{printf "%d,%d", int(($2+$4)/2), int(($3+$5)/2)}')
chk close-button-closes-a-pinned-drawer "$($UI --png data-test-board/p75-1280-close.png --board --board-open $S_INP --board-pin --w 1280 --click "$P12CL" --dump-board 2>&1 | grep -a '^board on=' | tail -1)" '^board on=1 drawer=0 '
# -------- 8. nothing about the Board is saved
nochk board-is-not-persisted "$(cat data-test-board/config.json; ls data-test-board)" 'board_drawer\|board_scroll\|board_col\|"board"'
# -------- wrap-up
"$C" req '{"cmd":"shutdown"}' >/dev/null 2>&1; sleep 0.5; kill $FL 2>/dev/null
[ $fail -eq 0 ] && echo "board e2e: ALL-PASS" || echo "board e2e: HAS-FAIL"
exit $fail
