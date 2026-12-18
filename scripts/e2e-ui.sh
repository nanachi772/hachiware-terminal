#!/bin/bash
# UI-level E2E (offscreen): host + fake-claude, then render the real UI model to PNGs.
# Shows: sidebar (state / branch / folder), chat (streaming result, folded tool, permission buttons), terminal pane.
# A separate hachiware process per PNG = a "UI restart" that reconnects to the surviving host.
cd "$(dirname "$0")/.." || exit 1
# parallel runs (prod16fix2): E2E_SFX=b E2E_FLP=18091 PFX=uib bash scripts/e2e-ui.sh -> own data dir, pipe, fake-llm port and evidence names
SFX=${E2E_SFX:-}; FLP=${E2E_FLP:-18090}
R=$(pwd -W); . "$R/scripts/e2e-bin.sh"; use_bins; E=$R/evidence
export HACHIWARE_HOME="$R/data-test-ui$SFX" HACHIWARE_PIPE=hachiware-test-ui$SFX
rm -rf data-test-ui$SFX; mkdir -p data-test-ui$SFX evidence
. "$R/scripts/usage-fixture.sh"; make_usage_dir "$R/data-test-ui$SFX/claude"; export HACHIWARE_CLAUDE_DIR="$R/data-test-ui$SFX/claude"
# prod42: the usage windows are fixed grids; pin the anchors to "now" so the relative-time fixture stays inside (5 h cell began 1 h ago, week began 3 d ago)
A5=$(date -u -d "1 hour ago" +%Y-%m-%dT%H:%M:%SZ); A7=$(date -u -d "3 days ago" +%Y-%m-%dT%H:%M:%SZ)
cat > data-test-ui$SFX/config.json <<JSON
{"usage_anchor_5h":"$A5","usage_anchor_week":"$A7","default_cwd":"$R","summary_source":"local","title_llm":{"url":"http://127.0.0.1:$FLP","model":""},"templates":[{"name":"fake","command":"$T/fake-claude.exe","args":["--model","sonnet"],"advisor":"opus"},{"name":"silent","command":"cmd","args":["/c","exit","0"]}]}
JSON
C="$T/hachiware-ctl.exe"; UI="$T/hachiware.exe"
stop_stale "$C"
"$T/fake-llm.exe" $FLP & FL=$!; sleep 0.3 # the local model stand-in for the 3.14 hover summary (pinned URL: never the real 127.0.0.1:8080)
"$T/hachiware-host.exe" 2> data-test-ui$SFX/host.log & HP=$!
sleep 1
$C req '{"cmd":"new","name":"本制作 第1段階","template":"fake"}' >/dev/null
$C req "{\"cmd\":\"new\",\"name\":\"調査(別フォルダ)\",\"template\":\"fake\",\"cwd\":\"$R/vendor\"}" >/dev/null
$C req '{"cmd":"send","sid":1,"text":"このリポジトリの構成を教えて"}' >/dev/null; $C watch 8 '"type":"result"' >/dev/null
$C req '{"cmd":"send","sid":1,"text":"run a tool please"}' >/dev/null; $C watch 8 'control_request' >/dev/null
TID=$($C req '{"cmd":"term_open","sid":1,"cols":60,"rows":22}' | sed 's/.*"tid":\([0-9]*\).*/\1/'); sleep 2
S="Write-Host '日本語OK: 端末ペイン' -ForegroundColor Green; git branch --show-current; Get-ChildItem | Select-Object -First 5 Name"
$C req "{\"cmd\":\"term_in\",\"tid\":$TID,\"data\":\"$(printf '%s\r' "$S" | base64 -w0)\"}" >/dev/null; sleep 2.5
$UI ${THEME:+--theme $THEME} --png "$E/${PFX:-ui}-1-permission-pending.png" --typed "次の指示を書きかけ…"
$C req '{"cmd":"answer","sid":1,"request_id":"req_1","allow":true,"input":{}}' >/dev/null; $C watch 8 '"type":"result"' | tail -1 >/dev/null; sleep 1.3
$UI ${THEME:+--theme $THEME} --png "$E/${PFX:-ui}-2-after-answer-tools-expanded.png" --expand --focus-term
$C req '{"cmd":"kill","sid":2}' >/dev/null; sleep 0.5
$UI ${THEME:+--theme $THEME} --png "$E/${PFX:-ui}-3-ui-restarted-session2-done.png" --sid 2
# --- closing a terminal pane with the × button, driven through the UI's OWN click path (--click runs the same
# hit_at + do_act that WM_LBUTTONDOWN uses), so this proves the real action even where no desktop is attached.
fail=0
chk(){ if echo "$2" | grep -q -- "$3"; then echo "PASS $1"; else echo "FAIL $1 :: $(echo "$2" | head -c 220)"; fail=1; fi; }
# --- prod10 (3.8) / prod21: the sidebar usage block is two gauges, not token text. --dump-usage prints the shape
# (used/scale/columns/marker) and the hover text. Numbers come from the host's local aggregate of the fixture above.
# prod38: with no usage-caps.json both windows use their own calibrated ceiling (41.5M / 576M), not a shared
# "nice" number; the tiny fixture therefore shows a minimal fill but the scale is what the test pins.
OUT=$($UI ${THEME:+--theme $THEME} --png "$E/${PFX:-ui}-5-usage-sidebar.png" --sid 1 --dump-usage 2>&1)
chk usage-gauge-5h-default-scale "$OUT" '^usage: gauge label=5時間 used=11110 scale=41500000 '
chk usage-gauge-7d-default-scale "$OUT" '^usage: gauge label=週間 used=16665 scale=576000000 '
FACE=$(echo "$OUT" | grep -a '^usage: gauge' | sed 's/ used=.*//')
if echo "$FACE" | grep -qE '計|[0-9]+(\.[0-9])?[kM]'; then echo "FAIL usage-face-has-no-token-totals :: $(echo "$FACE" | tr '\n' ' ')"; fail=1; else echo "PASS usage-face-has-no-token-totals"; fi
chk usage-tip-5h-is-the-percentage-only "$OUT" '^usage-bar-tip 0: <1%$'
chk usage-tip-7d-is-the-percentage-only "$OUT" '^usage-bar-tip 1: <1%$'
if echo "$OUT" | grep -a '^usage-tip' | grep -qE '合計|上限|内訳|予測|目盛り|主 '; then echo "FAIL usage-tip-has-no-extra-information"; fail=1; else echo "PASS usage-tip-has-no-extra-information"; fi
UH=$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/p21-hits.png --sid 1 --dump-hits 2>&1)
chk usage-each-bar-is-a-hover-region "$UH" '^hit .* usage_bar 0$'; chk usage-second-bar-is-a-hover-region "$UH" '^hit .* usage_bar 1$'
UHOV=$($UI ${THEME:+--theme $THEME} --png "$E/${PFX:-ui}-p21-usage-hover.png" --sid 1 --hover-at "$(echo "$UH" | grep -a '^hit .* usage_bar 0$' | head -1 | awk '{printf "%d,%d", int(($2+$4)/2), int(($3+$5)/2)}')" 2>&1)
chk usage-hover-is-the-percentage-only "$UHOV" '^hover-tip: <1%$'
chk usage-hover-is-one-line "$(echo "$UHOV" | grep -ac '^hover-tip:')" '^1$'
# a learned cap (the limit-stop path writes this file) puts the forecast marker over the gauge; remove it again
printf '{"w5":20000,"w7":30000,"at":0}' > data-test-ui$SFX/usage-caps.json
$C req '{"cmd":"usage"}' >/dev/null # the host caches the aggregate for its 30 s loop; make it re-read the caps now
CAP=$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/p21-cap.png --sid 1 --dump-usage 2>&1)
chk usage-marker-with-observed-cap "$CAP" '^usage: gauge label=5時間 used=11110 scale=20000 cols=11/20 units=33/60 marker=0\.[0-9]\+'
chk usage-bar-tip-with-cap "$CAP" '^usage-bar-tip 0: 56%$'
rm -f data-test-ui$SFX/usage-caps.json
HITS=$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/hitmap.png --sid 1 --dump-hits 2>&1)
# prod11 (3.11): the finished session 2 carries a resume button in the sidebar (same hit table, action "resume 2")
chk resume-button-hit-for-finished-session "$HITS" "resume 2\$"
# prod61: the resume button is the dots' neighbour right below (same x range, starts under the dots hit)
chk p61-resume-is-right-under-the-dots "$(echo "$HITS" | awk '/ card_menu 2$/{x=$2;b=$5} / resume 2$/{if($2==x && $3>=b-1 && $3<=b+8) print "under"}')" '^under$'
# prod12 (3.15): a queued instruction shows with its own cancel x (same hit table, action "unqueue <sid> <idx>")
$C req '{"cmd":"send","sid":1,"text":"queue base slow"}' >/dev/null
$C req '{"cmd":"send","sid":1,"text":"キューに積んだ指示A"}' >/dev/null; $C req '{"cmd":"send","sid":1,"text":"キューに積んだ指示B"}' >/dev/null
QH=$($UI ${THEME:+--theme $THEME} --png "$E/${PFX:-ui}-6-queue.png" --sid 1 --dump-hits 2>&1)
chk queue-cancel-hit-first "$QH" "unqueue 1 0\$"; chk queue-cancel-hit-second "$QH" "unqueue 1 1\$"
$C watch 12 '"type":"result"' >/dev/null; sleep 4
XY=$(echo "$HITS" | grep -a "^hit .* close_term $TID\$" | head -1 | awk '{printf "%d,%d", int(($2+$4)/2), int(($3+$5)/2)}')
if [ -z "${XY:-}" ]; then echo "FAIL x-button-hit-region-exists :: no close_term region in: $(echo "$HITS" | grep -ac '^hit') regions"; else echo "PASS x-button-hit-region-exists (at $XY)"; fi
OUT=$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/clicked.png --sid 1 --click "$XY" 2>&1)
chk click-runs-close-term "$OUT" "click .*,.* -> close_term $TID"
sleep 1
chk host-unregistered-after-x "$($C req '{"cmd":"list"}')" '"id":1,[^}]*"terms":\[\]'
OUT=$($UI ${THEME:+--theme $THEME} --png "$E/${PFX:-ui}-4-term-closed-no-pane.png" --sid 1 2>&1)
chk closed-pane-not-redrawn "$OUT" '^frame: [0-9]* us, [0-9]* sessions, 0 terms'
# --- prod9: the integrated title bar. The three window buttons register in the SAME hits table as everything else
# (--dump-hits lists them), tile flush-right in Windows' order min|max|close with no gap or overlap, and a click on
# one resolves through the very hit_at/do_act path the real window's WM_NCLBUTTONUP uses. $HITS is the dump from the
# hitmap render above (window default size 1280x780), so geometry is checked against the numbers themselves.
TC=$(echo "$HITS" | grep -a '^hit .* \(win_min\|win_max\|win_close\)$')
n_tc=$(printf '%s\n' "$TC" | grep -ac '^hit')
[ "$n_tc" = 3 ] && echo "PASS titlebar-three-buttons-in-hit-table" || { echo "FAIL titlebar-three-buttons-in-hit-table :: got $n_tc of 3"; fail=1; }
read -r _ mn_l mn_t mn_r mn_b _ <<<"$(printf '%s\n' "$TC" | grep ' win_min$' | head -1)"
read -r _ mx_l mx_t mx_r mx_b _ <<<"$(printf '%s\n' "$TC" | grep ' win_max$' | head -1)"
read -r _ cl_l cl_t cl_r cl_b _ <<<"$(printf '%s\n' "$TC" | grep ' win_close$' | head -1)"
if [ -n "$mn_l" ] && [ "$mn_r" = "$mx_l" ] && [ "$mx_r" = "$cl_l" ] && [ "$cl_r" = "1280" ] && [ "$mn_l" -lt "$mx_l" ] && [ "$mx_l" -lt "$cl_l" ]; then
  echo "PASS titlebar-cells-tile-flush-right-min-max-close (min[$mn_l..$mn_r] max[$mx_l..$mx_r] close[$cl_l..$cl_r])"
else echo "FAIL titlebar-cells-tile-flush-right-min-max-close :: [$mn_l,$mn_r][$mx_l,$mx_r][$cl_l,$cl_r]"; fail=1; fi
CXY="$(( (cl_l + cl_r) / 2 )),20" # the close cell's center, straight from the parsed region - never another row
OUT=$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/clicked-close.png --sid 1 --click "$CXY" 2>&1)
chk titlebar-click-runs-win-close "$OUT" 'click .*,.* -> win_close'
MXY="$(( (mx_l + mx_r) / 2 )),20" # prod35: ONE click on the maximize cell is a win_max action (no flyout step in between); the window maps this cell to client area so WM_LBUTTONDOWN takes this same path
OUT=$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/clicked-max.png --sid 1 --click "$MXY" 2>&1)
chk titlebar-one-click-on-maximize-runs-win-max "$OUT" 'click .*,.* -> win_max'
OUT=$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/clicked-max-zoomed.png --sid 1 --zoomed --click "$MXY" 2>&1)
chk titlebar-one-click-on-restore-runs-win-max "$OUT" 'click .*,.* -> win_max'
# prod13 (3.9/3.10): notification -> ring -> jump -> opened = ring gone. Session 3 gets a listening port and a finished answer
# while the UI is looking at session 1; the UI is a fresh process each time, so everything shown comes from the host's state.
N3=$($C req "{\"cmd\":\"new\",\"name\":\"通知C\",\"template\":\"fake\",\"cwd\":\"$R/vendor\"}" | sed 's/.*"sid":\([0-9]*\).*/\1/')
$C req "{\"cmd\":\"send\",\"sid\":$N3,\"text\":\"listen please\"}" >/dev/null; $C watch 6 '"type":"result"' >/dev/null; sleep 4
NS=$($UI ${THEME:+--theme $THEME} --png "$E/${PFX:-ui}-7-unread-ring.png" --sid 1 --dump-sidebar --dump-hits 2>&1)
chk ring-on-notified-session "$NS" "^side $N3 ring=true"
chk meta-has-listening-port "$NS" "^side $N3 ring=true | ⎇ .*  .*:[0-9]"
chk meta-has-latest-notification "$NS" "^side $N3 .*通知 完了: done"
chk jump-button-in-hit-table "$NS" 'jump_unread$'
JX=$(echo "$NS" | grep -a '^hit .* jump_unread$' | head -1 | awk '{printf "%d,%d", int(($2+$4)/2), int(($3+$5)/2)}')
OUT=$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/jumped.png --sid 1 --click "$JX" 2>&1)
chk click-runs-jump-unread "$OUT" 'click .*,.* -> jump_unread'
sleep 0.5
chk opened-session-ring-cleared-on-host "$($C req '{"cmd":"list"}' | grep -ao '{[^{}]*"id":'$N3'[,}][^{}]*}')" '"unread":0'
NS2=$($UI ${THEME:+--theme $THEME} --png "$E/${PFX:-ui}-8-unread-cleared.png" --sid 1 --dump-sidebar 2>&1)
chk ring-gone-after-open "$NS2" "^side $N3 ring=false"
# prod47: the branch / folder / listening ports are in the card's hover now (display only)
H47=$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/p47-h.png --dump-hits 2>&1)
T47=$($UI ${THEME:+--theme $THEME} --png "$E/${PFX:-ui}-p47-card-hover.png" --hover-at "$(echo "$H47" | grep -a "^hit .* select $N3\$" | head -1 | awk '{printf "%d,%d", $2+100, $3+8}')" 2>&1)
chk p47-hover-shows-the-branch "$T47" '^hover-box: ⎇ '
if echo "$T47" | grep -a '^hover-' | grep -aq 'vendor'; then echo "FAIL p52-hover-has-no-working-folder"; fail=1; else echo "PASS p52-hover-has-no-working-folder"; fi
chk p47-hover-shows-the-listening-port "$T47" '^hover-box: :[0-9]'
chk p52-hover-box-has-the-context "$T47" '^hover-box: コンテキスト'
if echo "$T47" | grep -a '^hover-' | grep -aq '使用量'; then echo "FAIL p52-hover-has-no-usage-text"; fail=1; else echo "PASS p52-hover-has-no-usage-text"; fi

# prod14 (3.17 command blocks / 3.19 links): a conversation line with a URL and a path:line, a terminal that ran three commands
# (OSC 133 from the integrated PowerShell prompt) and printed a dev-server URL. HACHIWARE_NO_OPEN=1 makes a click REPORT the
# resolved target ("opened ...") instead of launching a browser/editor; everything up to that point is the real click path.
export HACHIWARE_NO_OPEN=1
$C req '{"cmd":"send","sid":1,"text":"資料は https://example.com/docs と src/lib.rs:7 を見て"}' >/dev/null; $C watch 6 '"type":"result"' >/dev/null; sleep 1
T14=$($C req '{"cmd":"term_open","sid":1,"cols":60,"rows":22}' | sed 's/.*"tid":\([0-9]*\).*/\1/'); sleep 3
tin14(){ $C req "{\"cmd\":\"term_in\",\"tid\":$T14,\"data\":\"$(printf '%s\r' "$1" | base64 -w0)\"}" >/dev/null; sleep 1.8; }
tin14 'echo BLK_ONE'; tin14 'cmd /c exit 5'; tin14 'Write-Host "Local: http://localhost:5173/  src/lib.rs:9"'
LK=$($UI ${THEME:+--theme $THEME} --png "$E/${PFX:-ui}-9-links-blocks.png" --sid 1 --dump-hits --dump-block 2>&1)
chk chat-url-is-a-hit-region "$LK" '^hit .* open https://example.com/docs$'
chk chat-path-is-a-hit-region "$LK" '^hit .* open src/lib.rs:7$'
chk terminal-url-is-a-hit-region "$LK" '^hit .* open http://localhost:5173/$'
chk terminal-path-is-a-hit-region "$LK" '^hit .* open src/lib.rs:9$'
chk dev-server-button-in-header "$LK" '^hit .* open http://localhost:5173$'
chk ui-holds-three-blocks-live "$LK" "^blocks tid=$T14 count=3 view=live"
chk block-nav-buttons-in-hit-table "$LK" "block_prev $T14\$"
# prod43b: the ◀ ▶ pair stays touching; the log-folder button sits clearly apart (>= 16px gap); the hit rects are the drawn cells
PV=$(echo "$LK" | grep -a "block_prev $T14\$" | head -1); NX=$(echo "$LK" | grep -a "block_next $T14\$" | head -1); LG=$(echo "$LK" | grep -a '^hit .* open_logs$' | head -1)
if [ -n "$PV" ] && [ -n "$NX" ] && [ -n "$LG" ] && [ "$(echo "$PV" | awk '{print $4}')" = "$(echo "$NX" | awk '{print $2}')" ] && [ $(( $(echo "$LG" | awk '{print $2}') - $(echo "$NX" | awk '{print $4}') )) -ge 16 ]; then echo "PASS p43b-pair-touches-and-log-button-is-apart"; else echo "FAIL p43b-pair-touches-and-log-button-is-apart :: [$PV][$NX][$LG]"; fail=1; fi
# prod43c: the log-folder button is also clearly apart from the close x (>= 16px between the cells) and the x cell is at least 24px wide (the dot look draws it as a 19px icon)
CX=$(echo "$LK" | grep -a '^hit .* close_term [0-9]*$' | head -1)
if [ -n "$LG" ] && [ -n "$CX" ] && [ $(( $(echo "$CX" | awk '{print $2}') - $(echo "$LG" | awk '{print $4}') )) -ge 16 ] && [ $(( $(echo "$CX" | awk '{print $4 - $2}') )) -ge 24 ]; then echo "PASS p43c-close-x-apart-from-log-button-and-full-size"; else echo "FAIL p43c-close-x-apart-from-log-button-and-full-size :: [$LG][$CX]"; fail=1; fi
xy14(){ echo "$1" | grep -a "$2" | head -1 | awk '{printf "%d,%d", int(($2+$4)/2), int(($3+$5)/2)}'; }
OUT=$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/c-url.png --sid 1 --click "$(xy14 "$LK" 'open https://example.com/docs$')" 2>&1)
chk click-url-opens-it "$OUT" '^opened https://example.com/docs'
OUT=$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/c-path.png --sid 1 --click "$(xy14 "$LK" 'open src/lib.rs:7$')" 2>&1)
chk click-path-opens-the-file-in-the-session-folder "$OUT" '^opened .*src.lib\.rs$'
OUT=$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/c-term-url.png --sid 1 --click "$(xy14 "$LK" 'open http://localhost:5173/$')" 2>&1)
chk click-terminal-url-opens-it "$OUT" '^opened http://localhost:5173/'
OUT=$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/c-dev.png --sid 1 --click "$(xy14 "$LK" 'open http://localhost:5173$')" 2>&1)
chk click-dev-server-button-opens-it "$OUT" '^opened http://localhost:5173'
OUT=$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/c-prev.png --sid 1 --dump-block --click "$(xy14 "$LK" "block_prev $T14\$")" 2>&1)
chk click-prev-block-jumps-to-newest-block "$OUT" "^blocks tid=$T14 count=3 view=3"
chk jumped-block-is-the-dev-server-command "$OUT" "^block-view tid=$T14 n=3 exit=Some(0) cmd=Write-Host .*| Local: http://localhost:5173/"
BV=$($UI ${THEME:+--theme $THEME} --png "$E/${PFX:-ui}-10-block-view.png" --sid 1 --block 2 --dump-block --dump-hits 2>&1)
chk block-view-shows-exit-code-five "$BV" "^block-view tid=$T14 n=2 exit=Some(5) cmd=cmd /c exit 5"
chk block-view-has-copy-and-live-buttons "$BV" "block_copy $T14\$"
chk block-view-has-live-button "$BV" "block_live $T14\$"
OUT=$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/c-live.png --sid 1 --block 2 --dump-block --click "$(xy14 "$BV" "block_live $T14\$")" 2>&1)
chk click-live-returns-to-the-screen "$OUT" "after click:.*" ; chk live-view-after-click "$(echo "$OUT" | sed -n '/after click:/,$p')" "view=live"
unset HACHIWARE_NO_OPEN
# --- prod15 (3.14): hover a session row -> its conversation summary (local model). Session 1 has a conversation (sent above).
H15=$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/h15.png --sid 1 --dump-hits 2>&1)
xy15(){ echo "$1" | grep -a "^hit .* $2\$" | head -1 | awk '{printf "%d,%d", $2+100, $3+8}'; } # prod33: the card's name row (the context gauge now sits under the name, so the card centre is the gauge)
OUT=$($UI ${THEME:+--theme $THEME} --png "$E/${PFX:-ui}-11-hover-summary.png" --sid 1 --hover-at "$(xy15 "$H15" 'select 1')" 2>&1)
chk hover-row-shows-local-model-summary "$OUT" '^hover-summary sid=1: テスト用ローカル要約'
OUT=$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/h15-off.png --sid 1 --hover-at 700,300 2>&1)
chk hover-off-a-row-shows-nothing "$OUT" '^hover-summary: not on a session row'
# a session with a conversation, the model gone: no summary and no failure - the screen still renders
HS=$($C req '{"cmd":"new","name":"要約なし","template":"fake"}' | sed 's/.*"sid":\([0-9]*\).*/\1/'); $C req "{\"cmd\":\"send\",\"sid\":$HS,\"text\":\"こんにちは\"}" >/dev/null; $C watch 8 '"type":"result"' >/dev/null
kill $FL 2>/dev/null; sleep 0.5
H15=$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/h15b.png --sid 1 --dump-hits 2>&1)
OUT=$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/h15b.png --sid 1 --hover-at "$(xy15 "$H15" "select $HS")" 2>&1)
" "|" | head -c 400)]"
chk hover-model-down-shows-none-and-no-error "$OUT" "^hover-summary sid=$HS: (none)"
chk hover-model-down-still-renders "$OUT" '^wrote '
export MSYS_NO_PATHCONV=1 # Git Bash would rewrite an argument that starts with / (the typed /t ...) into a Windows path
# --- prod15 (3.18): command templates through the chat box (/t, /tsave, /tdel run the same slash() as the Enter key)
$C req '{"cmd":"tpl_save","name":"gc","body":"git commit -m \"{{msg}}\" # {{branch=main}}"}' >/dev/null
OUT=$($UI ${THEME:+--theme $THEME} --png "$E/${PFX:-ui}-12-template.png" --sid 1 --typed '/t gc msg="fix a bug"' --run-slash --dump-input 2>&1)
chk slash-t-fills-the-box-with-the-expansion "$OUT" '^input: git commit -m "fix a bug" # main'
OUT=$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/t2.png --sid 1 --typed '/t nosuch' --run-slash --dump-input 2>&1)
chk slash-unknown-template-is-a-visible-error "$OUT" 'info(err=true): /t nosuch: no such template'
OUT=$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/t3.png --sid 1 --typed '/tsave up git pull {{remote=origin}}' --run-slash --dump-input 2>&1)
chk slash-tsave-stores "$OUT" 'info(err=false): テンプレート up を保存しました'
chk slash-tsave-visible-to-host "$($C req '{"cmd":"tpl_expand","name":"up"}')" 'git pull origin'
OUT=$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/t4.png --sid 1 --typed '/t' --run-slash --dump-input 2>&1)
chk slash-t-lists-templates "$OUT" '/t gc .*/t up '
OUT=$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/t5.png --sid 1 --typed '/tdel up' --run-slash --dump-input 2>&1)
chk slash-tdel-removes "$OUT" 'テンプレート up を削除しました'
OUT=$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/t6.png --sid 1 --typed '/test の結果を直して' --run-slash --dump-input 2>&1)
chk ordinary-text-starting-with-slash-is-not-a-template "$OUT" 'slash handled=false'
# --- prod15 (3.20): image paste / drop -> file path in the prompt. A 2x2 24-bit BMP (the clipboard's CF_DIB payload + a 14-byte file header).
# Stored bottom-up: first row = BOTTOM (blue, green), second = TOP (red, white); BGR order, rows padded to 4 bytes.
python -I -c "import sys; h=bytes([0x42,0x4d,70,0,0,0,0,0,0,0,54,0,0,0, 40,0,0,0, 2,0,0,0, 2,0,0,0, 1,0, 24,0, 0,0,0,0, 16,0,0,0, 0,0,0,0, 0,0,0,0, 0,0,0,0, 0,0,0,0]); px=bytes([255,0,0, 0,255,0, 0,0, 0,0,255, 255,255,255, 0,0]); open(sys.argv[1],'wb').write(h+px)" data-test-ui$SFX/clip.bmp
OUT=$($UI ${THEME:+--theme $THEME} --png "$E/${PFX:-ui}-13-image-path.png" --sid 1 --typed 'これを見て' --paste-image data-test-ui$SFX/clip.bmp --dump-input 2>&1)
chk paste-image-saved "$OUT" "^pasted-image .*data-test-ui$SFX/images/clip-[0-9]*\.png"
chk paste-image-path-in-prompt "$OUT" "^input: これを見て .*data-test-ui$SFX/images/clip-[0-9]*\.png $"
IMG=$(echo "$OUT" | sed -n 's/^pasted-image //p')
chk pasted-file-is-a-png "$(head -c 4 "$IMG" | od -An -c | tr -d ' ')" 'PNG'
PX=$(powershell -NoProfile -Command "Add-Type -AssemblyName System.Drawing; \$b=[Drawing.Bitmap]::FromFile('$IMG'); \$p=\$b.GetPixel(0,0); \$q=\$b.GetPixel(0,1); \"\$(\$b.Width)x\$(\$b.Height) top-left=\$(\$p.R),\$(\$p.G),\$(\$p.B),\$(\$p.A) bottom-left=\$(\$q.R),\$(\$q.G),\$(\$q.B),\$(\$q.A)\"; \$b.Dispose()")
chk pasted-image-pixels-right-way-up-and-opaque "$PX" '2x2 top-left=255,0,0,255 bottom-left=0,0,255,255'
OUT=$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/d1.png --sid 1 --drop "$E/${PFX:-ui}-1-permission-pending.png" --dump-input 2>&1)
chk drop-image-path-in-prompt "$OUT" "^input: .*evidence/${PFX:-ui}-1-permission-pending\.png \$"
OUT=$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/d2.png --sid 1 --drop "$R/Cargo.toml" --dump-input 2>&1)
chk drop-non-image-refused "$OUT" '^notice: 画像ではないので入れませんでした'
chk drop-non-image-adds-nothing "$OUT" '^input: $'
# the REAL clipboard, opt-in with HACHIWARE_E2E_CLIPBOARD=1, best effort (needs an interactive desktop; the session-0 build host usually has none): informational, never a failure
if [ -n "${HACHIWARE_E2E_CLIPBOARD:-}" ]; then # opt-in: this REPLACES whatever the user has on the clipboard
powershell -NoProfile -STA -Command "Add-Type -AssemblyName System.Windows.Forms,System.Drawing; \$b=New-Object Drawing.Bitmap 3,2; [Windows.Forms.Clipboard]::SetImage(\$b)" 2>/dev/null
OUT=$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/clip-real.png --sid 1 --paste-clip --dump-input 2>&1); echo "INFO real-clipboard: $(echo "$OUT" | grep -a '^pasted-clip\|^paste-clip' | head -1)"
fi
# --- prod16 (3.4): the archive screen. Records are appended to archive.jsonl AFTER the host started (so the host's start-up masking
# pass has not touched them: this proves the UI masks what it shows, 3.16). One record has a fake key in its first prompt, one links a real file.
echo "# arch fixture" > data-test-ui$SFX/arch-report.md
AD=$(echo "$R/data-test-ui$SFX" | sed 's#\\#/#g')
printf '%s\n' "{\"title\":\"README追記の相談\",\"cwd\":\"$AD\",\"branch\":\"main\",\"template\":\"fake\",\"first_prompt\":\"READMEに使い方を書いて。key sk-ant-api03-AbCdEfGhIjKlMnOpQrStUvWxYz を使う\",\"started\":\"2026-11-25 10:00:00\",\"ended\":\"2026-11-25 10:30:00\",\"summary\":\"配色の相談\",\"links\":[\"$AD/arch-report.md\"]}" >> data-test-ui$SFX/archive.jsonl
printf '%s\n' "{\"title\":\"設計レビュー\",\"cwd\":\"C:/work/other\",\"branch\":\"dev\",\"template\":\"fake\",\"first_prompt\":\"設計を見て\",\"started\":\"2026-11-26 09:00:00\",\"ended\":\"2026-11-26 09:20:00\",\"links\":[]}" >> data-test-ui$SFX/archive.jsonl
OUT=$($UI ${THEME:+--theme $THEME} --png "$E/${PFX:-ui}-14-archive-list.png" --archive "" --dump-arch 2>&1)
chk archive-list-shows-all-records "$OUT" '^arch q="" count=3 sel=None'
chk archive-list-newest-first "$(echo "$OUT" | grep -a '^arch-row 1 ')" '設計レビュー'
chk archive-list-has-folder "$OUT" "README追記の相談 | $AD"
OUT=$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/arch-q1.png --archive "readme" --dump-arch 2>&1)
chk archive-search-by-title-word "$OUT" '^arch q="readme" count=1 '
OUT=$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/arch-q2.png --archive "other dev" --dump-arch 2>&1)
chk archive-search-two-words-and-folder "$OUT" '^arch-row 1 | .*設計レビュー'
OUT=$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/arch-q3.png --archive "配色" --dump-arch 2>&1)
chk archive-search-finds-summary "$OUT" '^arch q="配色" count=1 '
OUT=$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/arch-q4.png --archive "zzzz-no-match" --dump-arch 2>&1)
chk archive-search-no-match "$OUT" '^arch q="zzzz-no-match" count=0 '
OUT=$($UI ${THEME:+--theme $THEME} --png "$E/${PFX:-ui}-15-archive-detail.png" --archive "readme" --arch-pick 1 --dump-arch 2>&1)
chk archive-open-shows-detail "$OUT" '^arch-detail title=README追記の相談 | cwd=.* | prompt=READMEに使い方を書いて。.* | summary=配色の相談 | links=1'
chk archive-secret-masked-in-view "$OUT" '\[MASKED\]'
if echo "$OUT" | grep -aq 'AbCdEfGh'; then echo "FAIL archive-secret-not-shown :: key leaked"; fail=1; else echo "PASS archive-secret-not-shown"; fi
# clicks go through the same hit_at + do_act as the window
HITS=$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/arch-h0.png --dump-hits 2>&1)
chk sidebar-has-archive-button "$HITS" 'arch_open$'
HITS=$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/arch-h1.png --archive "" --dump-hits 2>&1)
chk archive-rows-are-clickable "$HITS" 'arch_pick 2$'
chk archive-close-button "$HITS" 'arch_close$'
HITS=$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/arch-h2.png --archive "readme" --arch-pick 1 --dump-hits 2>&1)
chk archive-detail-has-back-new-and-link "$(echo "$HITS" | grep -ac 'arch_back$\|arch_new$\|open .*arch-report.md$')" '^3$'
XY=$(echo "$HITS" | grep -a "open .*arch-report.md\$" | head -1 | awk '{printf "%d,%d", int(($2+$4)/2), int(($3+$5)/2)}')
OUT=$(HACHIWARE_NO_OPEN=1 $UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/arch-c1.png --archive "readme" --arch-pick 1 --click "$XY" 2>&1)
chk archive-link-opens "$OUT" 'opened .*arch-report.md'
XY=$(echo "$HITS" | grep -a "arch_new\$" | head -1 | awk '{printf "%d,%d", int(($2+$4)/2), int(($3+$5)/2)}')
OUT=$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/arch-c2.png --archive "readme" --arch-pick 1 --click "$XY" 2>&1)
chk archive-new-session-click "$OUT" 'click .* -> arch_new'
sleep 1; chk archive-new-session-in-that-folder "$($C req '{"cmd":"list"}')" "\"cwd\":\"$AD\""
# --- prod16b: more records than one screen holds -> the wheel must reach the later ones (the same arch_wheel WM_MOUSEWHEEL calls).
# Rows are appended after the host started (so nothing pre-masks them) and carry a word no other check searches for.
N=12
for i in $(seq 1 $N); do printf '%s\n' "{\"title\":\"zzリスト確認 $i\",\"cwd\":\"$AD/scroll-$i\",\"branch\":\"scroll\",\"first_prompt\":\"zzscroll long list $i\",\"started\":\"2026-12-01 10:0$i:00\",\"ended\":\"2026-12-1$i 09:0$i:00\",\"links\":[]}" >> data-test-ui$SFX/archive.jsonl; done
OUT=$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/arch-many.png --archive "zzscroll" --dump-arch 2>&1)
chk archive-long-list-count "$(echo "$OUT" | grep -a '^arch q')" "^arch q=\"zzscroll\" count=$N sel=None top=0 rows=[0-9]"
ROWS=$(echo "$OUT" | sed -n 's/^arch .* rows=\([0-9]*\)$/\1/p' | head -1); HIDDEN=$(( N - ROWS ))
if [ "${ROWS:-0}" -gt 0 ] && [ "$HIDDEN" -gt 0 ]; then
  HITS0=$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/arch-m0.png --archive "zzscroll" --dump-hits 2>&1)
  if echo "$HITS0" | grep -aq "arch_pick $((N - 1))\$"; then echo "FAIL off-screen-record-not-clickable-before-scroll :: row $N was already reachable"; fail=1; else echo "PASS off-screen-record-not-clickable-before-scroll ($HIDDEN of $N hidden)"; fi
  OUT=$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/arch-m1.png --archive "zzscroll" --wheel 4 --dump-arch 2>&1)
  chk archive-wheel-scrolls-to-the-last-row "$(echo "$OUT" | grep -a '^arch q')" "top=$((N - ROWS))"
  HITS=$($UI ${THEME:+--theme $THEME} --png "$E/${PFX:-ui}-16-archive-scrolled.png" --archive "zzscroll" --wheel 4 --dump-hits 2>&1)
  chk scrolled-record-becomes-clickable "$HITS" "arch_pick $((N - 1))\$"
  XY=$(echo "$HITS" | grep -a "arch_pick $((N - 1))\$" | head -1 | awk '{printf "%d,%d", int(($2+$4)/2), int(($3+$5)/2)}')
  LAST=$(echo "$OUT" | grep -a "^arch-row $N " | head -1 | awk -F'|' '{gsub(/^ *| *$/,"",$3); print $3}') # the row order is newest-first, so ask which record really sits there
  OUT=$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/arch-m2.png --archive "zzscroll" --wheel 4 --click "$XY" --dump-arch 2>&1)
  chk click-opens-a-scrolled-record "$OUT" 'click .* -> arch_pick'
  chk opened-scrolled-record-detail "$(echo "$OUT" | sed -n '/after click:/,$p')" "^arch-detail title=$LAST"
  OUT=$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/arch-m3.png --archive "zzscroll" --wheel -9 --dump-arch 2>&1)
  chk archive-wheel-clamps-at-the-first-row "$OUT" 'top=0 '
else echo "INFO every record fits one screen here (rows=${ROWS:-?}) - scroll checks skipped"; fi
# --- prod39 checks live at the END of this script (see the p39 block before the shutdown line): an archive record is
# written when any session child exits, so their exact counts need the fixture quiet, which only holds near the end.
# --- prod19: context gauge, two-window split, scene presets, 0-fps decision, rail outline. Every driver below runs the window's own functions offscreen.
OUT=$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/p19-ctx.png --sid 1 --dump-ctx 2>&1)
chk p19-ctx-tokens-newest-main-reply "$OUT" '^ctx 1 tokens=90200 max=1000000 cols=[0-9]* models=2'
chk p19-two-window-split-main-sub "$OUT" '^split w5={"main":11110,"sub":0} w7={"main":16665,"sub":0} f5cap=null f5eta=null'
PH=$($UI ${THEME:+--theme $THEME} --png "$E/${PFX:-ui}-p19-status-panel.png" --sid 1 --panel --dump-hits 2>&1)
chk p19-gauge-opens-breakdown-hit "$PH" '^hit .* panel 1$'; chk p19-mascot-hit-exists "$PH" '^hit .* mascot$'; chk p19-scene-button-hit-exists "$PH" '^hit .* scene$'
# 0 fps: a running session animates (70 ms timer), a quiet window asks for NO timer at all, and the focus / eco scenes never animate even while running
$C req '{"cmd":"send","sid":1,"text":"run slow once"}' >/dev/null; sleep 1
chk p19-running-animates-in-normal-scene "$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/p19-a.png --sid 1 --dump-anim 2>&1)" '^anim: scene=normal wake=70 running=true'
chk p19-running-is-silent-in-eco-scene "$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/p19-a.png --sid 1 --scene eco --dump-anim 2>&1)" '^anim: scene=eco wake=none running=true'
$C watch 8 '"type":"result"' >/dev/null; sleep 4
chk p19-idle-asleep-is-zero-fps "$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/p19-b.png --sid 1 --idle-ms 70000 --dump-anim 2>&1)" '^anim: scene=normal wake=none running=false approval=false'
chk p19-idle-awake-schedules-one-off-sleep "$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/p19-b.png --sid 1 --idle-ms 0 --dump-anim 2>&1)" '^anim: scene=normal wake=70 running=false'
SX=$(echo "$PH" | grep -a '^hit .* scene$' | head -1 | awk '{printf "%d,%d", int(($2+$4)/2), int(($3+$5)/2)}')
chk p19-scene-click-cycles "$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/p19-s.png --sid 1 --click "$SX" --dump-scroll 2>&1)" 'after click: scroll .* scene=focus'
sleep 1; chk p19-scene-saved-to-host-config-only-on-switch "$($C req '{"cmd":"config_get"}')" '"scene":"focus"'
$C req '{"cmd":"send","sid":1,"text":"run slow once"}' >/dev/null; sleep 1
chk p19-focus-scene-never-animates "$($UI ${THEME:+--theme $THEME} --png "$E/${PFX:-ui}-p19-scene-focus.png" --sid 1 --dump-anim 2>&1)" '^anim: scene=focus wake=none running=true'
$C req '{"cmd":"config_set","scene":"normal"}' >/dev/null; $C watch 8 '"type":"result"' >/dev/null; sleep 3
chk p19-bad-scene-refused "$($C req '{"cmd":"config_set","scene":"disco"}')" 'invalid scene'
# rail outline (chat): short window so the conversation overflows; Alt+Up / Alt+Down and an outline click all land on a turn start
RO=$($UI ${THEME:+--theme $THEME} --png "$E/${PFX:-ui}-p19-rail-outline.png" --sid 1 --h 420 --outline --dump-hits --dump-scroll 2>&1)
chk p19-rail-has-one-tick-per-turn "$RO" '^rail turns=[2-9]'; chk p19-outline-rows-are-jump-targets "$RO" '^hit .* jump 0$'
JY=$(echo "$RO" | grep -a '^hit .* jump 0$' | head -1 | awk '{printf "%d,%d", int(($2+$4)/2), int(($3+$5)/2)}')
chk p19-outline-click-jumps-up "$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/p19-j.png --sid 1 --h 420 --outline --click "$JY" --dump-scroll 2>&1)" 'after click: scroll [1-9]'
chk p19-alt-up-goes-to-previous-turn "$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/p19-k.png --sid 1 --h 420 --alt -1 2>&1)" '^alt -1: used=true scroll=[1-9]'
chk p19-alt-down-at-newest-stays "$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/p19-k.png --sid 1 --h 420 --alt 1 2>&1)" '^alt 1: used=true scroll=0'
# rail outline (archive detail): chapters = first instruction / reports
AR=$($UI ${THEME:+--theme $THEME} --png "$E/${PFX:-ui}-p19-archive-rail.png" --archive "zzscroll" --arch-pick 1 --h 300 --outline --dump-hits 2>&1)
chk p19-archive-detail-has-chapter-jump "$AR" '^hit .* jump 1$'
chk p19-archive-alt-down-scrolls-to-next-chapter "$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/p19-l.png --archive "zzscroll" --arch-pick 1 --h 300 --alt 1 2>&1)" '^alt 1: used=true .*dscroll=[1-9]'
# --- prod20: usage only in the sidebar, panel = context only, 1M denominator, settings screen, model / effort menu. Same drivers as the window (--click runs do_act).
ctr(){ awk '{printf "%d,%d", int(($2+$4)/2), int(($3+$5)/2)}'; }
OUT=$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/p20-u.png --sid 1 --dump-usage 2>&1)
P20=$($UI ${THEME:+--theme $THEME} --png "$E/${PFX:-ui}-p20-chat-buttons.png" --sid 1 --dump-hits 2>&1)
chk p20-model-button-exists "$P20" '^hit .* model_menu 1$'; chk p20-settings-button-exists "$P20" '^hit .* set_open$'
# settings: open from the button, rows are hits, a cycling row saves to the host, the permission mode only changes when clicked
chk p20-settings-opens-on-click "$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/p20-s0.png --sid 1 --click "$(echo "$P20" | grep -a '^hit .* set_open$' | head -1 | ctr)" --dump-p20 2>&1)" 'after click: set=true'
SH=$($UI ${THEME:+--theme $THEME} --png "$E/${PFX:-ui}-p20-settings.png" --sid 1 --settings --h 1500 --dump-hits 2>&1)
for i in 0 1 2 3 4 5; do chk p20-settings-row-$i "$SH" "^hit .* set_row $i\$"; done
chk p20-settings-text-row-edits "$($UI ${THEME:+--theme $THEME} --png "$E/${PFX:-ui}-p20-settings-edit.png" --sid 1 --settings --h 1500 --click "$(echo "$SH" | grep -a '^hit .* set_row 3$' | head -1 | ctr)" --dump-p20 2>&1)" 'after click: set=true edit=Some(3)'
chk p20-settings-untouched-until-changed "$($C req '{"cmd":"config_get"}' | grep -ac default_permission_mode)" '^0$'
chk p20-settings-keeps-unknown-keys "$($C req '{"cmd":"config_get"}')" '"templates":\[{"advisor":"opus","args":\["--model","sonnet"\]'
# prod68: a choice row opens a list (no cycling); the row's own click opens it, a pick in the list saves
OPT1=$($UI ${THEME:+--theme $THEME} --png "$E/${PFX:-ui}-p68-option-list.png" --sid 1 --settings --optpick 1 --dump-hits 2>&1)
chk p68-permission-list-has-three-rows "$(echo "$OPT1" | grep -ac '^hit .* pick_font [0-9]*$')" '^3$'
OPT0=$($UI ${THEME:+--theme $THEME} --png "$E/${PFX:-ui}-p68-theme-list.png" --sid 1 --settings --optpick 0 --dump-hits 2>&1)
chk p68-theme-list-has-eleven-rows "$(echo "$OPT0" | grep -ac '^hit .* pick_font [0-9]*$')" '^11$'
chk p68-row-click-opens-the-list "$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/p68-click.png --sid 1 --settings --click "$(echo "$SH" | grep -a '^hit .* set_row 1$' | head -1 | ctr)" --dump-p20 2>&1)" 'optpick=Some(1)'
$UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/p20-s1.png --sid 1 --settings --optpick 1 --click "$(echo "$OPT1" | grep -a '^hit .* pick_font 1$' | head -1 | ctr)" >/dev/null 2>&1; sleep 1
chk p20-settings-permission-row-saves "$($C req '{"cmd":"config_get"}')" '"default_permission_mode":"acceptEdits"'
OPT5=$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/p22-l5.png --sid 1 --settings --optpick 5 --dump-hits 2>&1)
$UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/p22-s5.png --sid 1 --settings --optpick 5 --click "$(echo "$OPT5" | grep -a '^hit .* pick_font 0$' | head -1 | ctr)" >/dev/null 2>&1; sleep 1
chk p22-settings-source-row-saves "$($C req '{"cmd":"config_get"}')" '"summary_source":"claude"'
# prod70: the local LLM URL row exists only while the summary source is local; it sits directly under that row
CH=$($UI ${THEME:+--theme $THEME} --png "$E/${PFX:-ui}-p70-settings-claude.png" --sid 1 --settings --h 1500 --dump-hits 2>&1)
chk p70-claude-hides-the-url-row "$(echo "$CH" | grep -ac 'set_row 3$')" '^0$'
chk p70-claude-keeps-the-source-row "$CH" '^hit .* set_row 5$'
# prod138: the two 子ワーカー rows made the panel taller than this 780px window, so the pitch may be tightened - the gap check compares with the pitch the panel itself uses (rows 0 -> 1)
chk p70-claude-closes-the-gap "$(echo "$CH" | awk '/set_row 0$/{y0=$3} /set_row 2$/{y2=$3} /set_row 25$/{y25=$3} /set_row 5$/{y5=$3} END{d=(y25-y5)-(y2-y0); print (d>=-1 && d<=1) ? "same-pitch" : "gap " y25-y5 " vs " y2-y0}')" '^same-pitch$'
$C req '{"cmd":"config_set","summary_source":"local"}' >/dev/null
LH=$($UI ${THEME:+--theme $THEME} --png "$E/${PFX:-ui}-p70-settings-local.png" --sid 1 --settings --h 1500 --dump-hits 2>&1)
chk p70-local-shows-the-url-row "$LH" '^hit .* set_row 3$'
chk p70-local-url-row-is-under-the-source "$(echo "$LH" | awk '/set_row 5$/{x5=$2;b5=$5} /set_row 3$/{print ($2==x5 && $3==b5+6)?"under":"elsewhere"}')" '^under$'
$C req '{"cmd":"config_set","default_permission_mode":"default"}' >/dev/null
chk p20-click-outside-closes-settings "$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/p20-s2.png --sid 1 --settings --click 1000,60 --dump-p20 2>&1)" 'after click: set=false'
# model / effort menu: the button opens it, a row picks, the host keeps the pick (applies at the next start / resume)
chk p20-model-button-opens-menu "$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/p20-m0.png --sid 1 --click "$(echo "$P20" | grep -a '^hit .* model_menu 1$' | head -1 | ctr)" --dump-p20 2>&1)" 'after click: set=false edit=None menu=true'
MH=$($UI ${THEME:+--theme $THEME} --png "$E/${PFX:-ui}-p20-model-menu.png" --sid 1 --menu --dump-hits 2>&1)
chk p20-menu-has-model-rows "$MH" '^hit .* pick_model 1 opus$'
ME=$($UI ${THEME:+--theme $THEME} --png "$E/${PFX:-ui}-p40-effort-menu.png" --sid 1 --menu --effort --dump-hits 2>&1) # prod40: effort has its own entrance and menu
chk p20-effort-menu-has-effort-rows "$ME" '^hit .* pick_effort 1 high$'
chk p40-model-menu-has-no-effort-rows "$(echo "$MH" | grep -ac pick_effort)" '^0$'; chk p40-effort-menu-has-no-model-rows "$(echo "$ME" | grep -ac 'pick_model\|pick_perm')" '^0$'
chk p40-effort-entrance-in-the-band "$P20" '^hit .* effort_menu 1$'
chk p20-pick-model-click "$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/p20-m1.png --sid 1 --menu --click "$(echo "$MH" | grep -a '^hit .* pick_model 1 opus$' | head -1 | ctr)" --dump-p20 2>&1)" 'menu=true model=opus'
$UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/p20-m2.png --sid 1 --menu --effort --click "$(echo "$ME" | grep -a '^hit .* pick_effort 1 high$' | head -1 | ctr)" >/dev/null 2>&1; sleep 1
L1=$($C req '{"cmd":"list"}' | tr '{' '\n' | grep -a '"id":1,')
chk p20-pick-model-reaches-host "$L1" '"model":"opus"'; chk p20-pick-effort-reaches-host "$L1" '"effort":"high"'
chk p20-pick-is-pending-for-live-session "$L1" '"run_model":"sonnet"'
$UI ${THEME:+--theme $THEME} --png "$E/${PFX:-ui}-p20-model-menu-picked.png" --sid 1 --menu >/dev/null 2>&1
MP=$($UI ${THEME:+--theme $THEME} --png "$E/${PFX:-ui}-p33-perm-menu.png" --sid 1 --menu --perm --dump-hits 2>&1) # prod33: the permission mode has its own menu
chk p33-model-menu-has-no-perm-rows "$(echo "$MH" | grep -ac pick_perm)" '^0$'
chk p33-perm-menu-has-no-model-rows "$(echo "$MP" | grep -ac "pick_model\|pick_effort")" '^0$'
# prod27: the menu also carries the permission mode; the band's perm segment opens the menu; the band's folder opens the folder dialog (test: HACHIWARE_PICK_FOLDER answers)
chk p27-menu-has-perm-rows "$MP" '^hit .* pick_perm 1 acceptEdits$'; chk p27-menu-has-perm-default "$MP" '^hit .* pick_perm 1 default$'
chk p33-menu-offers-bypass-in-the-ui "$(echo "$MP" | grep -ac 'pick_perm 1 bypassPermissions')" '^1$'
$UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/p27-perm.png --sid 1 --menu --perm --click "$(echo "$MP" | grep -a '^hit .* pick_perm 1 acceptEdits$' | head -1 | ctr)" >/dev/null 2>&1; sleep 1
chk p27-pick-perm-reaches-host "$($C req '{"cmd":"list"}' | tr '{' '
' | grep -a '"id":1,')" '"perm_mode":"acceptEdits"'
BB=$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/p27-b.png --sid 1 --dump-hits 2>&1)
HACHIWARE_PICK_FOLDER="$R/src" $UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/p27-cwd.png --sid 1 --click "$(echo "$BB" | grep -a '^hit .* band_cwd 1$' | head -1 | ctr)" >/dev/null 2>&1; sleep 1
chk p27-band-folder-reaches-host "$($C req '{"cmd":"list"}' | tr '{' '
' | grep -a '"id":1,')" '"cwd":"[^"]*src"'
chk p27-band-perm-opens-menu "$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/p27-bp.png --sid 1 --click "$(echo "$BB" | grep -a '^hit .* band_perm 1$' | head -1 | ctr)" --dump-p20 2>&1)" 'menu=true'
$C req '{"cmd":"session_set","sid":1,"perm_mode":"default","cwd":"'"$R"'"}' >/dev/null

# prod28: every band target answers a click at its OWN corners (integer client pixels, as WM_LBUTTONDOWN delivers them) at the default and at a maximized-sized client; no earlier hit may cover it
for SZ in "" "--w 1920 --h 1080"; do
  BH=$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/p28-b.png --sid 1 $SZ --dump-hits 2>&1)
  for A in band_cwd band_perm band_branch model_menu effort_menu; do
    L=$(echo "$BH" | grep -a "^hit .* $A 1\$" | head -1); [ -z "$L" ] && { echo "FAIL p28-$A-present${SZ:+-big}"; fail=1; continue; }
    read -r _ x0 y0 x1 y1 _ <<<"$L"; x0=${x0%.*}; y0=${y0%.*}; x1=${x1%.*}; y1=${y1%.*}
    for P in "$((x0+1)),$((y0+1))" "$((x1-1)),$((y1-1))"; do
      chk "p28-$A-corner-$P${SZ:+-big}" "$(HACHIWARE_PICK_FOLDER="$R" $UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/p28-c.png --sid 1 $SZ --click $P 2>&1)" "-> $A 1\$"
    done
  done
done

# --- prod23: band under the input, bare icon buttons, no cat face in rows, one mascot that moves by state, IME caret position.
B=$($UI ${THEME:+--theme $THEME} --png "$E/${PFX:-ui}-p23-band.png" --sid 1 --typed "次の指示を書きかけ…" --dump-hits --dump-ime 2>&1)
IN=$(echo "$B" | grep -a '^hit .* focus_chat$' | head -1)
chk p23-band-has-cwd-branch-perm-model "$B" '^hit .* band_cwd 1$'; chk p23-band-has-branch "$B" '^hit .* band_branch 1$'; chk p23-band-has-perm "$B" '^hit .* band_perm 1$'; chk p23-band-has-model-button "$B" '^hit .* model_menu 1$'
# every band hit sits below the input box (top >= input bottom) and fits one line (height <= 30)
BAD=$(echo "$B" | grep -a -E '^hit .* (band_cwd|band_branch|band_perm|model_menu|effort_menu) 1$' | awk -v ib="$(echo "$IN" | awk '{print $5}')" '$3 < ib || ($5 - $3) > 30 {print "bad: " $0}')
if [ -z "$BAD" ] && [ -n "$IN" ]; then echo "PASS p23-band-is-one-line-under-the-input"; else echo "FAIL p23-band-is-one-line-under-the-input :: $BAD $IN"; fail=1; fi
# the heading holds only title + notice: no model button / folder / permission above the input
HEADN=$(echo "$B" | grep -a -E '^hit .* (band_cwd|band_branch|band_perm|model_menu|effort_menu) 1$' | awk '$3 < 100 {print}' | wc -l)
chk p23-nothing-of-the-band-stays-in-the-heading "$HEADN" '^0$'
# IME (chat): first line of the typed text -> caret y = text top (input top + 12, + the line box's own 2-3px), x just after the text (the old guess bottom-32 = top + 24 for a one-line box)
IT=$(echo "$IN" | awk '{print $3}'); IL=$(echo "$IN" | awk '{print $2}'); IMX=$(echo "$B" | grep -a '^ime: ' | awk '{print $2}'); IMY=$(echo "$B" | grep -a '^ime: ' | awk '{print $3}')
if [ "$IMY" -ge "$((IT + 12))" ] && [ "$IMY" -le "$((IT + 16))" ] && [ "$IMX" -gt "$((IL + 60))" ]; then echo "PASS p23-ime-chat-caret-on-the-text-line"; else echo "FAIL p23-ime-chat-caret-on-the-text-line :: ime=($IMX,$IMY) input top=$IT left=$IL"; fail=1; fi
# IME (terminal): the caret cell inside the focused pane (the old fixed point was sidebar+200, 200)
TI=$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/p23-ime-term.png --sid 1 --focus-term --dump-hits --dump-ime 2>&1)
PANE=$(echo "$TI" | grep -a '^hit .* focus_term [0-9]*$' | head -1); TX=$(echo "$TI" | grep -a '^ime: ' | awk '{print $2}'); TY=$(echo "$TI" | grep -a '^ime: ' | awk '{print $3}')
if [ -n "$PANE" ] && [ "$TX" -ge "$(echo "$PANE" | awk '{print $2}')" ] && [ "$TY" -ge "$(echo "$PANE" | awk '{print $3 + 26}')" ] && [ "$TY" -lt "$(echo "$PANE" | awk '{print $5}')" ] && ! { [ "$TX" = 480 ] && [ "$TY" = 200 ]; }; then echo "PASS p23-ime-term-caret-in-the-pane"; else echo "FAIL p23-ime-term-caret-in-the-pane :: ime=($TX,$TY) pane=$PANE"; fail=1; fi
chk p23-ime-term-reports-term-focus "$TI" '^ime: .* focus=term'
# buttons: a known button is a bare icon. The 設定 cell (dot look) has nothing lit on its outer 1px ring (the old dotted frame did; the icon itself stays 1-2px inside), the icon is still there.
GH=$($UI ${THEME:+--theme $THEME} --png "$E/${PFX:-ui}-p23-buttons.png" --sid 1 --dump-hits 2>&1)
SO=$(echo "$GH" | grep -a '^hit .* set_open$' | head -1)
if [ -n "$SO" ]; then PX=$(python scripts/pxring.py "$E/${PFX:-ui}-p23-buttons.png" $(echo "$SO" | awk '{print $2, $3, $4, $5}') 1); chk p23-icon-button-has-no-frame "$PX" 'lit_ring=0 '; chk p23-icon-button-still-draws-its-icon "$PX" 'lit_inside=[1-9]'; else echo "FAIL p23-settings-button-missing"; fail=1; fi
# the cat is one: --dump-pose names the pose, the frames it cycles through, and the words on the hover
PO=$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/p23-pose.png --sid 1 --dump-pose 2>&1)
chk p23-one-cat-has-a-pose-and-a-state-text "$PO" '^mascot: pose=[A-Za-z]* distinct_frames=[0-9]* tip=.*:'
chk p23-alert-pose-blinks "$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/p23-pose.png --sid 1 --pose alert --dump-pose 2>&1)" 'pose=Alert distinct_frames=2 '
chk p23-running-pose-blinks "$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/p23-pose.png --sid 1 --pose watch --dump-pose 2>&1)" 'pose=Watch distinct_frames=6 '
chk p53-idle-sitting-cat-has-faint-life "$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/p23-pose.png --sid 1 --pose sit --dump-pose 2>&1)" 'pose=Sit distinct_frames=3 '
# prod53: the cat is in every scene (hit + still frames); focus sits still, eco lies asleep
for SC in normal focus eco; do chk p53-mascot-hit-in-$SC-scene "$($UI ${THEME:+--theme $THEME} --png "$E/${PFX:-ui}-p53-scene-$SC.png" --sid 1 --scene $SC --dump-hits 2>&1)" '^hit .* mascot$'; done
chk p53-focus-cat-is-still "$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/p53-f.png --sid 1 --scene focus --dump-pose 2>&1)" 'distinct_frames=1 '
PE=$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/p53-e.png --sid 1 --scene eco --dump-pose 2>&1)
chk p53-eco-cat-is-still "$PE" 'distinct_frames=1 '
if echo "$PE" | grep -aq 'pose=Sit'; then echo "FAIL p53-eco-cat-is-not-sitting :: $PE"; fail=1; else echo "PASS p53-eco-cat-is-not-sitting"; fi
chk p23-focus-scene-mascot-frozen "$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/p23-pose.png --sid 1 --pose alert --scene eco --dump-pose 2>&1)" 'pose=Alert distinct_frames=1 '
chk p23-mascot-hover-says-the-state "$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/p23-mh.png --sid 1 --hover-at "$(echo "$GH" | grep -a '^hit .* mascot$' | head -1 | ctr)" 2>&1)" '^hover-tip: .*[:：].*クリックで内訳'
# settings carries the default permission mode that used to sit at the sidebar's bottom-left; that line is gone
chk p23-settings-row-says-it-is-for-new-sessions "$($UI ${THEME:+--theme $THEME} --png "$E/${PFX:-ui}-p23-settings.png" --sid 1 --settings --dump-hits 2>&1)" 'set_row 1$'
# --- prod24: two displays finished their job. --dump-head splits what the HOST holds on the session (raw_len) from what
# the header would PAINT (drawn_len). Sessions here come from the advisor template, so raw may or may not carry the
# warning depending on this machine's claude probe - drawn_len must be 0 either way, and the picture stays clean for eyes.
HD=$($UI ${THEME:+--theme $THEME} --png "$E/${PFX:-ui}-p24-clean.png" --sid 1 --dump-head 2>&1)
chk p24-header-paints-nothing-extra "$HD" '^head: .*drawn_len=0$'
echo "p24 info: host-held note length = $(echo "$HD" | grep -a '^head: ' | sed 's/.*raw_len=\([0-9]*\).*/\1/') chars (the host decision itself is unchanged)"
# --- prod25 R3: the session list scrolls and a finished row has a "remove from list" mark. 14 more sessions overflow the list.
for i in $(seq 1 14); do $C req '{"cmd":"new","name":"overflow","template":"fake"}' >/dev/null; done
LAST=$($C req '{"cmd":"list"}' | grep -ao '"id":[0-9]*' | tail -1 | cut -d: -f2)
H0=$($UI ${THEME:+--theme $THEME} --png "$E/${PFX:-ui}-p25-list-top.png" --dump-hits 2>&1)
chk p25-list-top-shows-first-row "$H0" 'select 1$'
if echo "$H0" | grep -aq "select $LAST\$"; then echo "FAIL p25-last-row-is-below-the-fold :: select $LAST present at scroll 0"; fail=1; else echo "PASS p25-last-row-is-below-the-fold"; fi
H1=$($UI ${THEME:+--theme $THEME} --png "$E/${PFX:-ui}-p25-list-bottom.png" --side-scroll 99999 --dump-hits 2>&1)
chk p25-scrolled-list-reaches-last-row "$H1" "select $LAST\$"
if echo "$H1" | grep -aq 'select 1$'; then echo "FAIL p25-scrolled-away-first-row-not-clickable"; fail=1; else echo "PASS p25-scrolled-away-first-row-not-clickable"; fi
chk p25-finished-row-has-archive-in-menu "$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/p25-drop.png --card-menu 2 --dump-hits 2>&1)" 'archive 2$'
DH=$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/p25-h.png --card-menu 2 --dump-hits 2>&1)
OUT=$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/p25-dropped.png --card-menu 2 --click "$(xy14 "$DH" 'archive 2$')" 2>&1)
sleep 0.8
if $C req '{"cmd":"list"}' | grep -aq '"id":2,'; then echo "FAIL p25-click-on-drop-mark-removes-the-session"; fail=1; else echo "PASS p25-click-on-drop-mark-removes-the-session"; fi
# --- prod32: tool rows (folded), the font picker, the send button, the sidebar cards / past list
for i in 6 7; do chk p32-settings-font-row-$i "$SH" "^hit .* set_row $i\$"; done
FP=$($UI ${THEME:+--theme $THEME} --png "$E/${PFX:-ui}-p32-fontpick.png" --sid 1 --settings --fontpick --dump-hits 2>&1)
chk p32-fontpick-has-default-row "$FP" '^hit .* pick_font 0$'
chk p32-fontpick-lists-installed-fonts "$FP" '^hit .* pick_font [1-9][0-9]*$'
chk p32-fontpick-can-close "$FP" '^hit .* font_close$'
# a real pick: the click path saves the choice in the host config (then the test puts it back to the default)
chk p32-fontpick-click-saves-ui-font "$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/p32-pick.png --sid 1 --settings --fontpick --click "$(echo "$FP" | grep -a '^hit .* pick_font 1$' | head -1 | ctr)" >/dev/null 2>&1; sleep 1; $C req '{"cmd":"config_get"}')" '"ui_font":"'
$C req '{"cmd":"config_set","ui_font":""}' >/dev/null
# prod33: rows that overlap the settings panel behind the list AND rows below it must both be pickable, for the UI font and the mono font
FPM=$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/p33-fpm.png --sid 1 --settings --fontpick --mono --dump-hits 2>&1)
for kind in "ui:$FP" "mono:$FPM"; do K=${kind%%:*}; DUMP=${kind#*:}
  for where in overlap free; do
    if [ $where = overlap ]; then ROW=$(echo "$DUMP" | grep -a '^hit .* pick_font [1-9][0-9]*$' | awk '$3 >= 150 && $3 < 400' | head -1); else ROW=$(echo "$DUMP" | grep -a '^hit .* pick_font [1-9][0-9]*$' | awk '$3 >= 400' | head -1); fi
    ARGS=""; [ $K = mono ] && ARGS="--mono"
    $C req '{"cmd":"config_set","ui_font":"","mono_font":""}' >/dev/null
    chk p33-fontpick-$K-$where-row-saves "$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/p33-pick.png --sid 1 --settings --fontpick $ARGS --click "$(echo "$ROW" | ctr)" >/dev/null 2>&1; sleep 1; $C req '{"cmd":"config_get"}')" "\"${K}_font\":\""
  done
done
$C req '{"cmd":"config_set","ui_font":"","mono_font":""}' >/dev/null
chk p43-log-folder-button-in-the-pane-header "$GH" 'open_logs$' # prod43: always there, next to the block buttons / close x
# prod44: the foot's folder button opens the shown session's working folder (HACHIWARE_NO_OPEN prints instead of launching Explorer)
chk p44-workdir-button-in-the-foot "$GH" '^hit .* open_workdir$'
WXY=$(echo "$GH" | grep -a '^hit .* open_workdir$' | head -1 | awk '{printf "%d,%d", int(($2+$4)/2), int(($3+$5)/2)}')
chk p44-click-opens-the-session-folder "$(HACHIWARE_NO_OPEN=1 $UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/p44-wd.png --sid 1 --click "$WXY" 2>&1)" '^opened-workdir '
# prod45: no x on the cards; the dots open a menu (一覧から外す / 終了; a finished session has no 終了)
CM0=$($UI ${THEME:+--theme $THEME} --png "$E/${PFX:-ui}-p45-card-closed.png" --dump-hits 2>&1)
chk p45-card-has-the-dots "$CM0" '^hit .* card_menu 1$'
chk p45-no-kill-or-drop-on-the-card-itself "$(echo "$CM0" | grep -ac '^hit .* \(kill\|drop\) [0-9]*$')" '^0$'
CM1=$($UI ${THEME:+--theme $THEME} --png "$E/${PFX:-ui}-p45-card-menu.png" --card-menu 1 --dump-hits 2>&1)
chk p78-menu-of-a-live-session-has-archive "$CM1" '^hit .* archive 1$'; chk p78-menu-has-no-separate-kill-or-drop "$(echo "$CM1" | grep -ac '^hit .* \(kill\|drop\) 1$')" '^0$'
DONE=$($C req '{"cmd":"new","name":"p45-done","template":"fake"}' | sed 's/.*"sid":\([0-9]*\).*/\1/'); $C req "{\"cmd\":\"kill\",\"sid\":$DONE}" >/dev/null; sleep 1.2 # a session that has really finished
CM2=$($UI ${THEME:+--theme $THEME} --png "$E/${PFX:-ui}-p45-card-menu-done.png" --card-menu "${DONE:-0}" --dump-hits 2>&1)
chk p78-menu-of-a-finished-session-has-archive "$CM2" "^hit .* archive ${DONE:-0}\$"
chk p78-finished-menu-has-no-kill "$(echo "$CM2" | grep -ac "^hit .* kill ${DONE:-0}\$")" '^0$'
chk p45-menu-click-eater-present "$CM1" '^hit .* menu_close$'
# prod55: 分岐 is offered only for a finished session whose Claude Code session id is known
chk p55-finished-session-menu-has-fork "$CM2" "^hit .* fork ${DONE:-0}\$"
chk p78-live-session-menu-has-fork "$CM1" '^hit .* fork 1$' # prod78: a live session with a known Claude id forks too
# prod51: the chat | terminal divider is a hit region; its place follows the saved share and keeps the minimum widths
DV0=$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/p51-d0.png --sid 1 --dump-hits 2>&1)
chk p51-divider-hit-exists "$DV0" '^hit .* divider$'
dvx(){ echo "$1" | grep -a '^hit .* divider$' | head -1 | awk '{printf "%d", int(($2+$4)/2)}'; }
X0=$(dvx "$DV0"); X6=$(dvx "$($UI ${THEME:+--theme $THEME} --png "$E/${PFX:-ui}-p51-ratio-60.png" --sid 1 --term-ratio 0.6 --dump-hits 2>&1)"); XMAX=$(dvx "$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/p51-d95.png --sid 1 --term-ratio 0.95 --dump-hits 2>&1)")
if [ "$X0" -ge 826 ] && [ "$X0" -le 834 ]; then echo "PASS p51-default-divider-at-45-percent ($X0)"; else echo "FAIL p51-default-divider-at-45-percent :: $X0"; fail=1; fi
if [ "$X6" -ge 676 ] && [ "$X6" -le 684 ]; then echo "PASS p51-saved-share-moves-the-divider ($X6)"; else echo "FAIL p51-saved-share-moves-the-divider :: $X6"; fail=1; fi
if [ "$XMAX" -ge 636 ] && [ "$XMAX" -le 644 ]; then echo "PASS p51-chat-keeps-its-minimum-width ($XMAX)"; else echo "FAIL p51-chat-keeps-its-minimum-width :: $XMAX"; fail=1; fi
# the host keeps the share (config_set) and refuses nonsense
chk p51-host-saves-the-share "$($C req '{"cmd":"config_set","term_ratio":0.55}')" '"term_ratio":0.55'
chk p51-host-refuses-a-silly-share "$($C req '{"cmd":"config_set","term_ratio":0.99}')" '"ok":false'
XS=$(dvx "$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/p51-saved.png --sid 1 --dump-hits 2>&1)")
if [ "$XS" -ge 726 ] && [ "$XS" -le 734 ]; then echo "PASS p51-saved-share-survives-a-ui-restart ($XS)"; else echo "FAIL p51-saved-share-survives-a-ui-restart :: $XS"; fail=1; fi
$C req '{"cmd":"config_set","term_ratio":0.45}' >/dev/null
# prod54: hovering the context gauge shows the breakdown (the click still opens the panel)
PH54=$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/p54-h.png --sid 1 --dump-hits 2>&1)
T54=$($UI ${THEME:+--theme $THEME} --png "$E/${PFX:-ui}-p54-context-hover.png" --sid 1 --hover-at "$(echo "$PH54" | grep -a '^hit .* panel 1$' | head -1 | awk '{printf "%d,%d", int(($2+$4)/2), int(($3+$5)/2)}')" 2>&1)
chk p54-context-gauge-hover-has-the-context "$T54" '^hover-box: コンテキスト'
chk p54-context-gauge-hover-has-the-model-breakdown "$T54" '^hover-box: モデル別'
chk p57-gauge-hover-has-no-separate-bubble "$(echo "$T54" | grep -ac '^hover-tip:')" '^0$'
T57=$($UI ${THEME:+--theme $THEME} --png "$E/${PFX:-ui}-p57-name-hover.png" --sid 1 --hover-at "$(echo "$PH54" | grep -a '^hit .* select 1$' | head -1 | awk '{printf "%d,%d", $2+60, $3+8}')" 2>&1)
chk p57-name-and-gauge-show-the-same-box "$([ "$(echo "$T57" | grep -a '^hover-box:')" = "$(echo "$T54" | grep -a '^hover-box:')" ] && echo same)" '^same$'
chk p32-send-button "$GH" '^hit .* send$'
chk p32-card-select-hits "$GH" '^hit .* select 1$'
# --- prod39: the archive expands INSIDE the session pane. Every saved record is listed (the UI asks limit 0 - no cap,
# nothing old drops out); the header's box (word themes: the footer button) expands / collapses it; the rows ride the SAME
# viewport scroll as the sessions (one column, no second scrollbar); a row click opens that record's detail screen.
# Collapsed is the default (prod36's closed-box rest state). --arch-side applies the same state change a click does;
# --dump-arch-side prints what the section holds. Run LAST so nothing is still finishing: an archive record is written
# when a session child exits. First quiet any stragglers, then pin the count only once the file stops growing.
for s in $($C req '{"cmd":"list"}' | grep -o '"id":[0-9]*' | cut -d: -f2); do $C req "{\"cmd\":\"kill\",\"sid\":$s}" >/dev/null; done
prev=-1
for t in $(seq 1 15); do cur=$(wc -l < data-test-ui$SFX/archive.jsonl); [ "$cur" = "$prev" ] && break; prev=$cur; sleep 2; done
TOTAL=$(wc -l < data-test-ui$SFX/archive.jsonl)
OUT=$($UI ${THEME:+--theme $THEME} --png "$E/${PFX:-ui}-arch-pane-collapsed.png" --dump-arch-side --dump-hits 2>&1)
chk p39-rest-state-collapsed-all-held "$(echo "$OUT" | grep -a '^arch-side open')" "^arch-side open=0 count=$TOTAL"
if echo "$OUT" | grep -aq 'arch_side_pick'; then echo "FAIL p39-no-rows-while-collapsed :: rows were drawn while collapsed"; fail=1; else echo "PASS p39-no-rows-while-collapsed"; fi
chk p39-toggle-button-exists "$(echo "$OUT" | grep -a '^hit')" 'arch_open$'
G1=$($UI ${THEME:+--theme $THEME} --h 620 --png data-test-ui$SFX/p39-geo-closed.png --dump-arch-side 2>&1)
MCLOSED=$(echo "$G1" | sed -n 's/^arch-side open=0 .* max_scroll=\([0-9]*\)$/\1/p' | head -1); MCLOSED=${MCLOSED:-0}
G2=$($UI ${THEME:+--theme $THEME} --h 620 --png data-test-ui$SFX/p39-geo-open.png --arch-side --dump-arch-side 2>&1)
MOPEN=$(echo "$G2" | sed -n 's/^arch-side open=1 .* max_scroll=\([0-9]*\)$/\1/p' | head -1)
if [ "${MOPEN:-0}" -gt "$MCLOSED" ]; then echo "PASS p39-scroll-range-grows-with-the-section ($MCLOSED -> ${MOPEN})"; else echo "FAIL p39-scroll-range-grows-with-the-section :: expanding added no scroll range ($MCLOSED -> ${MOPEN:-?})"; fail=1; fi
OUT=$($UI ${THEME:+--theme $THEME} --png "$E/${PFX:-ui}-arch-pane-open.png" --arch-side --dump-arch-side --dump-hits 2>&1)
chk p39-expanded-lists-every-record "$(echo "$OUT" | grep -a '^arch-side open')" "^arch-side open=1 count=$TOTAL"
chk p39-every-record-on-a-line "$(echo "$OUT" | grep -ac '^arch-side-line ')" "^${TOTAL}$"
NSESS=$($C req '{"cmd":"list"}' | grep -o '"id":[0-9]*' | wc -l); HEADSCROLL=$((84 * NSESS)) # the section's header sits under the live rows: scroll it to the top of the viewport
chk p39-section-rows-clickable "$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/p39-rows-hits.png --arch-side --side-scroll $HEADSCROLL --dump-hits 2>&1 | grep -a '^hit')" 'arch_side_pick'
HITSB=$($UI ${THEME:+--theme $THEME} --h 620 --png "$E/${PFX:-ui}-arch-pane-bottom.png" --arch-side --side-scroll 99999 --dump-hits 2>&1)
chk p39-scrolling-reaches-the-last-record "$HITSB" "arch_side_pick $((TOTAL - 1))\$"
XY=$(echo "$HITSB" | grep -a "arch_side_pick $((TOTAL - 1))\$" | head -1 | awk '{printf "%d,%d", int(($2+$4)/2), int(($3+$5)/2)}')
LASTT=$(echo "$G2" | sed -n "s/^arch-side-line $TOTAL | [^|]* | //p" | head -1)
LASTESC=$(printf '%s' "$LASTT" | sed 's/[][\\.^\$*]/\\&/g')
OUT=$($UI ${THEME:+--theme $THEME} --h 620 --png data-test-ui$SFX/p39-row-pick.png --arch-side --side-scroll 99999 --click "$XY" --dump-arch 2>&1)
chk p39-scrolled-row-click-opens-its-detail "$(echo "$OUT" | sed -n '/after click:/,$p')" "^arch-detail title=${LASTESC}"
OPENX=$(echo "$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/p39-toggle-hits.png --dump-hits 2>&1)" | grep -a 'arch_open$' | head -1 | awk '{printf "%d,%d", int(($2+$4)/2), int(($3+$5)/2)}')
OUT=$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/p39-toggle-on.png --click "$OPENX" --dump-arch-side 2>&1)
chk p39-toggle-expands-the-list "$(echo "$OUT" | sed -n '/after click:/,$p')" '^arch-side open=1'
SHUTX=$(echo "$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/p39-toggle-shut-hits.png --arch-side --dump-hits 2>&1)" | grep -a 'arch_shut$' | head -1 | awk '{printf "%d,%d", int(($2+$4)/2), int(($3+$5)/2)}')
OUT=$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/p39-toggle-shut.png --arch-side --click "$SHUTX" --dump-arch-side 2>&1)
chk p39-toggle-collapses-the-list "$(echo "$OUT" | sed -n '/after click:/,$p')" '^arch-side open=0'
# the header's magnifier on the expanded section opens the full search screen (prod36's screen keeps working from there)
SRX=$(echo "$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/p39-search-hits.png --arch-side --side-scroll $HEADSCROLL --dump-hits 2>&1)" | grep -a 'arch_search$' | head -1 | awk '{printf "%d,%d", int(($2+$4)/2), int(($3+$5)/2)}')
OUT=$($UI ${THEME:+--theme $THEME} --h 780 --w 1280 --png data-test-ui$SFX/p39-search-open.png --arch-side --side-scroll $HEADSCROLL --click "$SRX" --dump-arch 2>&1)
chk p39-magnifier-opens-full-screen "$(echo "$OUT" | sed -n '/after click:/,$p')" '^arch q="" count='
# --- prod60: voice input. (1) with NO model the app is untouched and the mic button only explains itself (no dialog offscreen, no crash);
# (2) the real first-use download is run once into a scratch folder (size + sha256 checked inside); (3) a WAV goes through the real pipeline
# (WAV -> mono -> 16 kHz -> SenseVoice -> chat box) with no microphone. An actual microphone and a real voice are NOT covered here.
VH=$($UI ${THEME:+--theme $THEME} --png "$E/${PFX:-ui}-voice-0-idle.png" --sid 1 --dump-hits 2>&1)
chk p60-mic-button-hit "$VH" ' mic$'
MXY=$(echo "$VH" | grep -a ' mic$' | head -1 | awk '{printf "%d,%d", int(($2+$4)/2), int(($3+$5)/2)}')
OUT=$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/voice-nomodel.png --sid 1 --click "$MXY" --dump-mic 2>&1)
chk p60-no-model-click-explains "$OUT" 'after click: mic=Idle ask=false .* notice=音声入力は、モデルを取得すると使えます'
for st in listening busy fetching; do $UI ${THEME:+--theme $THEME} --png "$E/${PFX:-ui}-voice-$st.png" --sid 1 --mic $st >/dev/null 2>&1; [ -s "$E/${PFX:-ui}-voice-$st.png" ] && echo "PASS p60-render-$st" || { echo "FAIL p60-render-$st"; fail=1; }; done
# prod77: the level bars follow the input level (no microphone: --mic-level feeds the five values the recorder's timer would). Listening + loud differs from listening + quiet;
# 省電 (eco) and not-listening draw no bars, whatever the level.
LV() { $UI ${THEME:+--theme $THEME} --png "$E/${PFX:-ui}-voice-level-$1.png" --sid 1 --now-ms 1790000000000 "${@:2}" >/dev/null 2>&1; }
LV quiet --mic listening --mic-level 0,0,0,0,0; LV loud --mic listening --mic-level 0.2,0.6,1,0.7,0.4; LV eco-loud --scene eco --mic listening --mic-level 0.2,0.6,1,0.7,0.4; LV eco-quiet --scene eco --mic listening --mic-level 0,0,0,0,0
LV idle-loud --mic idle --mic-level 0.2,0.6,1,0.7,0.4; LV idle-plain --mic idle; LV busy-loud --mic busy --mic-level 0.2,0.6,1,0.7,0.4; LV busy-plain --mic busy
same() { cmp -s "$E/${PFX:-ui}-voice-level-$1.png" "$E/${PFX:-ui}-voice-level-$2.png"; }
{ [ -s "$E/${PFX:-ui}-voice-level-loud.png" ] && ! same quiet loud; } && echo "PASS p77-level-bars-follow-the-level" || { echo "FAIL p77-level-bars-follow-the-level"; fail=1; }
same eco-loud eco-quiet && echo "PASS p77-eco-draws-no-bars" || { echo "FAIL p77-eco-draws-no-bars"; fail=1; }
{ same idle-loud idle-plain && same busy-loud busy-plain; } && echo "PASS p77-no-bars-outside-listening" || { echo "FAIL p77-no-bars-outside-listening"; fail=1; }
VM="$R/data-test-voice-model"; mkdir -p "$VM"
if [ ! -f "$VM/voice/sensevoice/model.int8.onnx" ]; then HACHIWARE_HOME="$VM" $UI --voice-download > "$VM/dl.txt" 2>&1; fi
if [ -f "$VM/voice/sensevoice/model.int8.onnx" ]; then
  chk p60-download-leaves-no-temp-folder "$(ls -a "$VM/voice" | tr '\n' ' ')" '^\. \.\. sensevoice $'
  WAV="$VM/voice/sensevoice/test_wavs/ja.wav"
  OUT=$(HACHIWARE_VOICE_MODEL="$VM/voice/sensevoice" $UI ${THEME:+--theme $THEME} --png "$E/${PFX:-ui}-voice-4-result.png" --sid 1 --typed "前の文。" --voice-wav "$WAV" --dump-input 2>&1)
  chk p60-wav-becomes-chat-input "$OUT" 'input: 前の文。うちの中学は弁当制'
  chk p60-voice-never-sends "$($C req '{"cmd":"list"}' | grep -c 'うちの中学')" '^0$'
else echo "SKIP p60-wav-pipeline (model could not be downloaded: $(head -c 160 "$VM/dl.txt" 2>/dev/null))"; fi
echo -n "test host working set (MB): "; powershell -NoProfile -Command "\$c=(Get-CimInstance Win32_Process -Filter \"Name='hachiware-host.exe'\" | Where-Object { (\$_.CommandLine -replace '\\\\','/') -like \"*$T*\" } | Select-Object -First 1); if (\$c) { try { [math]::Round((Get-Process -Id \$c.ProcessId).WorkingSet64/1MB,1) } catch { 'unavailable' } } else { 'unavailable (our test host not found)' }"
# ---- prod71: whole-UI zoom. One settings row (just under the scene row) and Ctrl+wheel share a fixed ladder of 80-150%, so the
# dot grain scales evenly with everything else. Offscreen drivers: --ui-zoom renders that step, --zoom-wheel runs the REAL wheel step,
# --dump-zoom prints it. A click on the row's list saves through the same path every other item uses; an unlisted value never reaches the config.
ZS="$($UI ${THEME:+--theme $THEME} --png "$E/${PFX:-ui}-p71-settings-100.png" --sid 1 --settings --dump-hits --dump-zoom 2>&1)"
chk p71-zoom-row-is-on-the-settings-screen "$ZS" '^hit .* set_row 9$'
chk p71-at-100-nothing-is-scaled "$(echo "$ZS" | grep -a '^zoom ')" '^zoom 100 x1$'
ZL="$($UI ${THEME:+--theme $THEME} --png "$E/${PFX:-ui}-p71-zoom-list.png" --sid 1 --settings --optpick 9 --dump-hits 2>&1)"
chk p71-the-list-offers-only-the-ladder "$([ "$(echo "$ZL" | grep -ac '^hit .* pick_font ')" = "6" ] && echo six)" '^six$'
ZP=$(echo "$ZL" | grep -a '^hit .* pick_font 5$' | head -1); ZPC=$(echo "$ZP" | awk '{printf "%d,%d", int(($2+$4)/2), int(($3+$5)/2)}')
ZW="$($UI ${THEME:+--theme $THEME} --png "$E/${PFX:-ui}-p71-after-wheel.png" --sid 1 --ui-zoom 100 --zoom-wheel 2 --dump-zoom 2>&1)"
chk p71-the-wheel-walks-one-step-per-notch "$ZW" '^zoom-wheel 100 -> 125$'
$UI ${THEME:+--theme $THEME} --png "$E/${PFX:-ui}-p71-picked-150.png" --sid 1 --settings --optpick 9 --click "$ZPC" --settle 1600 >/dev/null 2>&1; sleep 1 # the pick goes through the background worker like every other row's save - give it the same time the window would
chk p71-a-click-on-a-step-saves-it "$($C req '{"cmd":"config_get"}')" '"ui_zoom":150'
chk p71-the-saved-step-is-shown-and-scaled "$($UI ${THEME:+--theme $THEME} --png "$E/${PFX:-ui}-p71-settings-150.png" --sid 1 --settings --dump-zoom 2>&1)" '^zoom 150 x1.5$'
chk p71-a-short-window-still-keeps-every-item "$($UI ${THEME:+--theme $THEME} --png "$E/${PFX:-ui}-p71-settings-125-tight.png" --sid 1 --settings --ui-zoom 125 --w 900 --h 620 --dump-hits 2>&1 | grep -ac '^hit .* set_row ')" '^[5-9]$\|^1[0-9]$' # prod138: 14 = the 11 prod71 rows + prod115's remote row + the 子ワーカー and 方針 rows; 13 when the conditional local-URL row is absent (host config not read)
chk p71-an-unlisted-step-never-saves "$($C req '{"cmd":"config_set","ui_zoom":107}')" 'invalid ui_zoom: 107'
$C req '{"cmd":"config_set","ui_zoom":100}' >/dev/null # leave the saved zoom at its default so nothing else in this run draws scaled
# ---- prod74: the voice-model question is HACHIWARE's own panel (no OS message box), and every notice speaks from a bubble above the cat.
! grep -rn 'MessageBox' src >/dev/null && echo "PASS p74-no-os-message-box-in-source" || { echo "FAIL p74-no-os-message-box-in-source"; fail=1; }
AH="$($UI ${THEME:+--theme $THEME} --png "$E/${PFX:-ui}-p74-ask-panel.png" --sid 1 --ask-fetch --dump-hits 2>&1)"
chk p74-panel-has-yes "$AH" '^hit .* ask_yes$'
chk p74-panel-has-no "$AH" '^hit .* ask_no$'
NY=$(echo "$AH" | grep -a ' ask_no$' | head -1 | awk '{printf "%d,%d", int(($2+$4)/2), int(($3+$5)/2)}')
chk p74-no-closes-and-explains "$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/p74-ask-no.png --sid 1 --ask-fetch --click "$NY" --dump-mic 2>&1)" 'after click: mic=Idle ask=false .* notice=音声入力は、モデルを取得すると使えます'
NT="音声モデルを取得しています（約163MB）…"
LONG="音声入力の準備でエラーが起きました。ネットワークを確かめて、もう一度マイクを押してください。詳しい原因: connection reset by peer while fetching the model archive"
$UI ${THEME:+--theme $THEME} --png "$E/${PFX:-ui}-p74-bubble.png" --sid 1 --notice "$NT" >/dev/null 2>&1
$UI ${THEME:+--theme $THEME} --png "$E/${PFX:-ui}-p74-bubble-long.png" --sid 1 --notice "$LONG" >/dev/null 2>&1
BH="$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/p74-bubble-hits.png --sid 1 --notice "$LONG" --dump-hits 2>&1)"
chk p74-bubble-copy-hit "$BH" '^hit .* notice_copy$'
chk p74-bubble-close-hit "$BH" '^hit .* notice_close$'
chk p74-bubble-hit-is-in-front-of-the-list "$(echo "$BH" | grep -aE '^hit .* (notice_copy|select [0-9]+)$' | head -1)" ' notice_copy$'
BXY=$(echo "$BH" | grep -a ' notice_copy$' | head -1 | awk '{printf "%d,%d", int(($2+$4)/2), int(($3+$5)/2)}')
BXY=$(echo "$BXY" | awk -F, '{printf "%d,%d", $1, $2+10}') # a point inside the bubble that is not on the x
chk p74-click-copies-the-whole-message "$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/p74-copy.png --sid 1 --notice "$LONG" --click "$BXY" --dump-mic 2>&1)" "copied=true clip=$LONG"
# the usage gauges keep their own place: the bubble's bottom edge stays above the gauge area (usage hit = rows of the foot)
BB=$(echo "$BH" | grep -a ' notice_copy$' | head -1 | awk '{print int($5)}'); UT=$(echo "$BH" | grep -a ' usage_bar 0$' | head -1 | awk '{print int($3)}')
chk p74-bubble-does-not-overlap-the-usage-bars "$([ -n "$BB" ] && [ -n "$UT" ] && [ "$BB" -le "$UT" ] && echo ok)" '^ok$'
# ---- prod80: 音声モデル（軽量 / 高精度）。設定の一覧選択式の最終行。高精度の取得は pinned（サイズ + sha256）で、HF 本物の代わりに file:// の同一ファイルでも通る
P80=$($UI ${THEME:+--theme $THEME} --png "$E/${PFX:-ui}-p80-settings.png" --sid 1 --settings --h 1500 --dump-hits 2>&1)
chk p80-voice-row-is-on-the-settings-screen "$P80" '^hit .* set_row 10$'
P80L=$($UI ${THEME:+--theme $THEME} --png "$E/${PFX:-ui}-p80-voice-model-list.png" --sid 1 --settings --optpick 10 --dump-hits 2>&1)
chk p80-list-has-light "$P80L" '^hit .* pick_font 0$'; chk p80-list-has-high "$P80L" '^hit .* pick_font 1$'
chk p80-list-has-exactly-two-rows "$(echo "$P80L" | grep -ac ' pick_font ')" '^2$'
[ "$($C req '{"cmd":"config_get"}' | grep -c voice_model)" = 0 ] && echo "PASS p80-default-is-unset-so-light" || { echo "FAIL p80-default-is-unset-so-light"; fail=1; }
chk p80-config-rejects-junk "$($C req '{"cmd":"config_set","voice_model":"huge"}')" 'invalid voice_model: huge'
$UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/p80-pick-high.png --sid 1 --settings --optpick 10 --click "$(echo "$P80L" | grep -a '^hit .* pick_font 1$' | head -1 | ctr)" --settle 1600 >/dev/null 2>&1; sleep 1
chk p80-pick-high-saves "$($C req '{"cmd":"config_get"}')" '"voice_model":"high"'
$UI ${THEME:+--theme $THEME} --png "$E/${PFX:-ui}-p80-settings-high.png" --sid 1 --settings --dump-hits >/dev/null 2>&1
$UI ${THEME:+--theme $THEME} --png "$E/${PFX:-ui}-p80-ask-high.png" --sid 1 --ask-fetch >/dev/null 2>&1
chk p80-high-without-model-explains-in-offscreen "$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/p80-nomodel.png --sid 1 --click "$MXY" --dump-mic 2>&1)" 'notice=音声入力は、モデルを取得すると使えます'
# a download that does not match the pinned size/sha256 installs NOTHING (tampered copy: a tiny file where the 675 MB encoder should be)
BAD="$R/data-test-voice-bad"; rm -rf "$BAD"; mkdir -p "$BAD/src"; echo tampered > "$BAD/src/turbo-encoder.int8.onnx"; echo tampered > "$BAD/src/turbo-decoder.int8.onnx"; echo tampered > "$BAD/src/turbo-tokens.txt"
BO=$(HACHIWARE_HOME="$BAD" HACHIWARE_VOICE_HIGH_BASE="file:///$BAD/src" $UI --voice-download --voice-kind high 2>&1)
chk p80-tampered-download-is-refused "$BO" 'ダウンロードの大きさが違います'
chk p80-tampered-download-leaves-nothing "$(ls -a "$BAD/voice" 2>&1 | tr '\n' ' ')" '^\. \.\. $'
HS="${HACHIWARE_E2E_HIGH_SRC:-}"
if [ -n "$HS" ] && [ -f "$HS/turbo-encoder.int8.onnx" ]; then
  VH2="$R/data-test-voice-high"; rm -rf "$VH2"; mkdir -p "$VH2"
  HO=$(HACHIWARE_HOME="$VH2" HACHIWARE_VOICE_HIGH_BASE="file:///$HS" $UI --voice-download --voice-kind high 2>&1)
  chk p80-high-download-verifies-and-installs "$HO" 'voice-download: Ok'
  chk p80-high-download-leaves-no-temp-folder "$(ls -a "$VH2/voice" | tr '\n' ' ')" '^\. \.\. whisper-turbo $'
  chk p80-high-files-are-all-there "$(ls "$VH2/voice/whisper-turbo" | tr '\n' ' ')" '^turbo-decoder.int8.onnx turbo-encoder.int8.onnx turbo-tokens.txt $'
  OUT=$(HACHIWARE_VOICE_MODEL="$VH2/voice/whisper-turbo" $UI ${THEME:+--theme $THEME} --png "$E/${PFX:-ui}-p80-voice-high-result.png" --sid 1 --typed "前の文。" --voice-wav "$VM/voice/sensevoice/test_wavs/ja.wav" --dump-input 2>&1)
  chk p80-high-wav-becomes-chat-input "$OUT" 'input: 前の文。うちの中学は弁当制'
else echo "SKIP p80-high-pipeline (set HACHIWARE_E2E_HIGH_SRC=<folder with the three Whisper files> to run it)"; fi
$C req '{"cmd":"config_set","voice_model":"light"}' >/dev/null # back to the default so nothing else in this run depends on the Whisper pick
# ---- prod79: 一時停止（終了済み・再開できる）のセッションは「送信」ひとつで再開して、そのまま届ける。押下経路は窓と同じ
# （hit_at -> send_chat -> 背景ワーカー -> host）。▶ はメッセージなしの再開用に残るので、送信の前に押す必要はなくなる。
psess(){ $C req '{"cmd":"list"}' | grep -ao "{[^{}]*\"id\":$1[,}][^{}]*}"; }
P7=$($C req '{"cmd":"new","name":"p79 送信で再開","template":"fake"}' | sed 's/.*"sid":\([0-9]*\).*/\1/')
$C req "{\"cmd\":\"send\",\"sid\":$P7,\"text\":\"p79 first\"}" >/dev/null; $C watch 8 '"type":"result"' >/dev/null; sleep 1
$C req "{\"cmd\":\"kill\",\"sid\":$P7}" >/dev/null; sleep 1.5
chk p79-card-is-paused "$(psess $P7)" '"resumable":true'
IDLE="$($UI ${THEME:+--theme $THEME} --png "$E/${PFX:-ui}-p79-paused-idle.png" --sid $P7 --dump-hits 2>&1)"
chk p79-paused-box-still-offers-send-and-resume "$IDLE" '^hit .* send$'; chk p79-the-play-button-remains "$IDLE" '^hit .* resume'
T7="送信で再開する本文P79 slow"
PH="$($UI ${THEME:+--theme $THEME} --png "$E/${PFX:-ui}-p79-paused-typed.png" --sid $P7 --typed "$T7" --dump-hits --dump-input 2>&1)"
chk p79-typing-into-a-paused-box-is-kept "$(echo "$PH" | grep -a '^input: ')" "input: $T7"
SXY=$(echo "$PH" | grep -a '^hit .* send$' | head -1 | awk '{printf "%d,%d", int(($2+$4)/2), int(($3+$5)/2)}')
AF="$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/p79-after-send.png --sid $P7 --typed "$T7" --click "$SXY" --settle 1400 --dump-input 2>&1)"
chk p79-the-send-click-runs-send "$(echo "$AF" | grep -a '^click ')" '-> send$'
chk p79-box-clears-and-the-session-resumes "$(echo "$AF" | grep -a 'after click:')" 'input= notice= state=running' # "slow": the child is still working at that moment
sleep 2
chk p79-message-reached-the-resumed-session "$($C watch 8 '受け取った指示: 送信で再開する本文P79')" '受け取った指示: 送信で再開する本文P79'
chk p79-resume-used-the-saved-claude-id "$($C watch 6 | grep -ac '\"resumed\":\"fake-0001\"')" '^[1-9]$'
# a session that ended with no Claude Code id cannot be continued: the send is refused, and the typed text STAYS in the box (the user's worst case)
Z7=$($C req '{"cmd":"new","name":"p79 IDなし終了","template":"silent"}' | sed 's/.*"sid":\([0-9]*\).*/\1/'); sleep 1.5
chk p79-no-id-card-cannot-be-resumed "$(psess $Z7)" '"resumable":false'
T9="消えたら困る本文P79"
ZH="$($UI ${THEME:+--theme $THEME} --png "$E/${PFX:-ui}-p79-not-resumable.png" --sid $Z7 --typed "$T9" --dump-hits --dump-input 2>&1)"
chk p79-typing-into-a-box-that-cannot-resume-is-kept "$(echo "$ZH" | grep -a '^input: ')" "input: $T9"
ZXY=$(echo "$ZH" | grep -a '^hit .* send$' | head -1 | awk '{printf "%d,%d", int(($2+$4)/2), int(($3+$5)/2)}')
ZF="$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/p79-refused.png --sid $Z7 --typed "$T9" --click "$ZXY" --settle 1200 --dump-input 2>&1)"
chk p79-refused-send-keeps-the-text "$(echo "$ZF" | grep -a 'after click:')" "input=$T9 notice=send が失敗"
# the same moment as a PAINTED frame: the window draws the notice and puts the text back in the box together (--notice feeds the
# notice exactly as apply() would after the refusal, so this image is what the user sees at that instant)
RN="$($UI ${THEME:+--theme $THEME} --png "$E/${PFX:-ui}-p79-refused-notice.png" --sid $Z7 --typed "$T9" --notice "send が失敗: session ended" --dump-input 2>&1)"
chk p79-refused-frame-draws-the-text-and-a-notice "$([ -s "$E/${PFX:-ui}-p79-refused-notice.png" ] && echo "$RN" | grep -a '^input: ')" "input: $T9"
# ---- prod95: the chat box's readline keys. Offscreen cannot deliver WM_KEYDOWN, so --keys walks the SAME
# lookup (chat_key -> keys::effective) and Buffer::apply the window calls; --trace-keys prints text+caret after
# every step, which lets one process verify each key. The caret is a UTF-16 index (what DirectWrite uses).
KT="$($UI ${THEME:+--theme $THEME} --png "$E/${PFX:-ui}-p95-keys.png" --sid 1 --trace-keys --keys 'set:abc;Ctrl+A;Ctrl+E;Ctrl+B;at:0;Ctrl+F;set:abc def;Alt+B;set:abc def;at:7;Ctrl+Left;at:0;Alt+F;set:abc def;at:0;Ctrl+Right;set:abc\ndef;Ctrl+Home;Ctrl+End;set:abc;Ctrl+A;Ctrl+D;set:abc;Ctrl+A;Delete;set:abc\ndef;Ctrl+Home;Ctrl+K;set:abc\ndef;Ctrl+End;Ctrl+U;set:abc def;Ctrl+W;set:abc def;Alt+Backspace;set:abc def;Ctrl+Backspace;set:abc def;Ctrl+A;Alt+D;set:abc def;Ctrl+A;Ctrl+Delete' 2>&1)"
chk p95-ctrl-a-goes-to-line-start "$(echo "$KT" | grep -a '^step Ctrl+A ')" '^step Ctrl+A text=abc caret=0$'
chk p95-ctrl-e-goes-to-line-end "$(echo "$KT" | grep -a '^step Ctrl+E ')" '^step Ctrl+E text=abc caret=3$'
chk p95-ctrl-b-moves-one-char-back "$(echo "$KT" | grep -a '^step Ctrl+B ')" '^step Ctrl+B text=abc caret=2$'
chk p95-ctrl-f-moves-one-char-forward "$(echo "$KT" | grep -a '^step Ctrl+F ')" '^step Ctrl+F text=abc caret=1$'
chk p95-alt-b-moves-one-word-back "$(echo "$KT" | grep -a '^step Alt+B ')" '^step Alt+B text=abc def caret=4$'
chk p95-ctrl-left-is-the-windows-word-back "$(echo "$KT" | grep -a '^step Ctrl+Left ')" '^step Ctrl+Left text=abc def caret=4$'
chk p95-alt-f-moves-one-word-forward "$(echo "$KT" | grep -a '^step Alt+F ')" '^step Alt+F text=abc def caret=3$'
chk p95-ctrl-right-is-the-windows-word-forward "$(echo "$KT" | grep -a '^step Ctrl+Right ')" '^step Ctrl+Right text=abc def caret=3$'
chk p95-ctrl-home-goes-to-the-buffer-start "$(echo "$KT" | grep -a '^step Ctrl+Home ')" '^step Ctrl+Home text=abc\\ndef caret=0$'
chk p95-ctrl-end-goes-to-the-buffer-end "$(echo "$KT" | grep -a '^step Ctrl+End ')" '^step Ctrl+End text=abc\\ndef caret=7$'
chk p95-ctrl-d-deletes-forward "$(echo "$KT" | grep -a '^step Ctrl+D ')" '^step Ctrl+D text=bc caret=0$'
chk p95-delete-deletes-forward "$(echo "$KT" | grep -a '^step Delete ')" '^step Delete text=bc caret=0$'
chk p95-ctrl-k-kills-to-the-logical-line-end "$(echo "$KT" | grep -a '^step Ctrl+K ')" '^step Ctrl+K text=\\ndef caret=0$'
chk p95-ctrl-u-kills-to-the-logical-line-start "$(echo "$KT" | grep -a '^step Ctrl+U ')" '^step Ctrl+U text=abc\\n caret=4$'
chk p95-ctrl-w-kills-the-previous-word "$(echo "$KT" | grep -a '^step Ctrl+W ')" '^step Ctrl+W text=abc  caret=4$'
chk p95-alt-backspace-kills-the-previous-word "$(echo "$KT" | grep -a '^step Alt+Backspace ')" '^step Alt+Backspace text=abc  caret=4$'
chk p95-ctrl-backspace-kills-the-previous-word "$(echo "$KT" | grep -a '^step Ctrl+Backspace ')" '^step Ctrl+Backspace text=abc  caret=4$'
chk p95-alt-d-kills-the-next-word "$(echo "$KT" | grep -a '^step Alt+D ')" '^step Alt+D text= def caret=0$'
chk p95-ctrl-delete-kills-the-next-word "$(echo "$KT" | grep -a '^step Ctrl+Delete ')" '^step Ctrl+Delete text= def caret=0$'
TU="$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/p95-transform.png --sid 1 --trace-keys --keys 'set:abc def;Ctrl+A;Alt+U;set:ABC DEF;Ctrl+A;Alt+L;set:abc def;Ctrl+A;Alt+C;set:one two;Alt+T;set:abc;Ctrl+T;set:abc def;Ctrl+W;Ctrl+Z;set:abc def;Ctrl+W;Ctrl+Z;Ctrl+Y;set:abc;Ctrl+A;Ctrl+D;Ctrl+_' 2>&1)"
chk p95-alt-u-uppercases-the-word "$(echo "$TU" | grep -a '^step Alt+U ')" '^step Alt+U text=ABC def caret=3$'
chk p95-alt-l-lowercases-the-word "$(echo "$TU" | grep -a '^step Alt+L ')" '^step Alt+L text=abc DEF caret=3$'
chk p95-alt-c-capitalizes-the-word "$(echo "$TU" | grep -a '^step Alt+C ')" '^step Alt+C text=Abc def caret=3$'
chk p95-alt-t-transposes-the-words "$(echo "$TU" | grep -a '^step Alt+T ')" '^step Alt+T text=two one caret=7$'
chk p95-ctrl-t-transposes-the-characters "$(echo "$TU" | grep -a '^step Ctrl+T ')" '^step Ctrl+T text=acb caret=3$'
chk p95-ctrl-z-undoes "$(echo "$TU" | grep -a '^step Ctrl+Z ' | tail -1)" '^step Ctrl+Z text=abc def caret=7$'
chk p95-ctrl-y-redoes "$(echo "$TU" | grep -a '^step Ctrl+Y ')" '^step Ctrl+Y text=abc  caret=4$'
chk p95-ctrl-underscore-undoes "$(echo "$TU" | grep -a '^step Ctrl+_ ')" '^step Ctrl+_ text=abc caret=0$'
# Ctrl+C / Ctrl+X act on the whole box (there is no selection); Ctrl+V inserts at the caret; Enter is still a newline.
CC="$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/p95-copy.png --sid 1 --clip-text clear --keys 'set:abc;Ctrl+C' --dump-keys --dump-clip 2>&1)"
chk p95-ctrl-c-copies-the-box "$(echo "$CC" | grep -a '^clip=')" '^clip=abc$'
CX="$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/p95-cut.png --sid 1 --clip-text clear --keys 'set:abc;Ctrl+X' --dump-keys --dump-clip 2>&1)"
chk p95-ctrl-x-cuts-the-box "$(echo "$CX" | grep -a '^clip=')" '^clip=abc$'; chk p95-ctrl-x-clears-the-box "$(echo "$CX" | grep -a '^keys ')" '^keys text= caret=0 cbytes=0 '
PV="$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/p95-paste.png --sid 1 --clip-text ZZ --keys 'set:ab;at:1;Ctrl+V;Enter' --trace-keys --dump-keys 2>&1)"
chk p95-ctrl-v-pastes-at-the-caret "$(echo "$PV" | grep -a '^step Ctrl+V ')" '^step Ctrl+V text=aZZb caret=3$'
chk p95-enter-is-a-newline "$(echo "$PV" | grep -a '^step Enter ')" '^step Enter text=aZZ\\nb caret=4$'
# config.json owns the bindings: the UI reads them back, saves a recorded key, warns about duplicates, resets.
DEF="$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/p95-default.png --sid 1 --keys 'set:abc;Ctrl+A;type:X' --dump-keys 2>&1)"
chk p95-defaults-need-no-config "$(echo "$DEF" | grep -a '^keys ')" '^keys text=Xabc caret=1 .* changed=0 conflicts=0$' # Ctrl+A is a real line-start: X lands before abc
SV="$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/p95-record.png --sid 1 --settings --keypick 0 --record 'Ctrl+L' --dump-keys 2>&1)"
chk p95-settings-records-a-key "$(echo "$SV" | grep -a '^record ')" '^record chat.line-start Ctrl+L saved=true$'
chk p95-recorded-key-is-saved-and-counted "$(echo "$SV" | grep -a '^keys ')" '^keys .* keybinds={"chat.line-start":"Ctrl+L"} changed=1 conflicts=0$'
RB="$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/p95-rebound.png --sid 1 --keys 'set:abc;Ctrl+A;type:X;set:abc;Ctrl+L;type:Z' --dump-keys 2>&1)"
chk p95-a-rebound-key-stops-doing-the-old-action "$(echo "$RB" | grep -a '^keys ')" '^keys text=Zabc caret=1 '
chk p95-the-new-key-runs-the-action "$(echo "$RB" | grep -a '^keys ')" 'keybinds={"chat.line-start":"Ctrl+L"}'
$UI ${THEME:+--theme $THEME} --png "$E/${PFX:-ui}-p95-settings.png" --sid 1 --settings --keypick 0 2>/dev/null
chk p95-settings-shows-the-list "$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/p95-hits.png --sid 1 --settings --keypick 0 --dump-hits 2>&1 | grep -a '^hit ')" '^hit .* key_row 0$'
chk p95-settings-has-a-reset "$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/p95-hits2.png --sid 1 --settings --keypick 0 --dump-hits 2>&1 | grep -a '^hit ')" '^hit .* key_reset_all$'
CF="$($UI ${THEME:+--theme $THEME} --png "$E/${PFX:-ui}-p95-conflict.png" --sid 1 --settings --keypick 1 --record 'Ctrl+L' --dump-keys 2>&1)"
chk p95-a-duplicate-key-is-saved-but-warned "$(echo "$CF" | grep -a '^keys ')" 'conflicts=2$'
NX="$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/p95-next.png --sid 1 --settings --keypick 27 --record 'Ctrl+J' --dump-keys 2>&1)"
chk p96-settings-records-a-prod96-row "$(echo "$NX" | grep -a '^record ')" '^record chat.history-prev Ctrl+J saved=true$'
chk p96-recorded-row-is-saved-and-counted "$(echo "$NX" | grep -a '^keys ')" 'keybinds={"chat.history-prev":"Ctrl+J","chat.line-end":"Ctrl+L","chat.line-start":"Ctrl+L"}'
chk p95-invalid-action-is-refused "$($C req '{"cmd":"config_set","keybinds":{"nope":"Ctrl+Q"}}')" 'unknown action: nope'
chk p95-invalid-key-is-refused "$($C req '{"cmd":"config_set","keybinds":{"chat.line-start":"Nope+X"}}')" 'invalid key for chat.line-start'
chk p95-reset-restores-every-default "$($C req '{"cmd":"config_set","keybinds":{}}' >/dev/null; $UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/p95-reset.png --sid 1 --keys 'set:abc;Ctrl+A;type:X' --dump-keys 2>&1 | grep -a '^keys ')" '^keys text=Xabc caret=1 .* keybinds={} changed=0 conflicts=0$'
# ---- prod96: history / completion / find & replace / jump. Same production path as the window: `--keys` sends
# every press through find_key / hsearch_key / jump_key first and then chat_key -> apply_act; `char:X` is one
# WM_CHAR (chat_char), `type:` is that path character by character. --history seeds this session's sent inputs;
# --trace-state / --dump-state print one `state` line (text, caret, history position, search, panel, candidates).
H1="$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/p96-history.png --sid 1 --history 'alpha|beta one|beta two' --typed typing --trace-state --keys 'Ctrl+P;Ctrl+P;Ctrl+N;Alt+<;Alt+>;Ctrl+P;Alt+Up;Alt+Down;Ctrl+N' 2>&1)"
chk p96-ctrl-p-recalls-the-newest "$(echo "$H1" | grep -a '^state step=Ctrl+P ' | head -1)" '^state step=Ctrl+P text=beta two caret=8 cbytes=8 hp=2/3 '
chk p96-ctrl-p-walks-back "$(echo "$H1" | grep -a '^state step=Ctrl+P ' | sed -n 2p)" '^state step=Ctrl+P text=beta one caret=8 cbytes=8 hp=1/3 '
chk p96-ctrl-n-walks-forward "$(echo "$H1" | grep -a '^state step=Ctrl+N ' | head -1)" '^state step=Ctrl+N text=beta two caret=8 cbytes=8 hp=2/3 '
chk p96-alt-left-goes-to-the-first "$(echo "$H1" | grep -a '^state step=Alt+< ')" '^state step=Alt+< text=alpha caret=5 cbytes=5 hp=0/3 '
chk p96-alt-right-returns-the-draft "$(echo "$H1" | grep -a '^state step=Alt+> ')" '^state step=Alt+> text=typing caret=6 cbytes=6 hp=3/3 '
chk p96-alt-up-is-history-prev "$(echo "$H1" | grep -a '^state step=Alt+Up ')" '^state step=Alt+Up text=beta one caret=8 cbytes=8 hp=1/3 '
chk p96-alt-down-is-history-next "$(echo "$H1" | grep -a '^state step=Alt+Down ')" '^state step=Alt+Down text=beta two caret=8 cbytes=8 hp=2/3 '
chk p96-ctrl-n-past-the-newest-restores-the-draft "$(echo "$H1" | grep -a '^state step=Ctrl+N ' | tail -1)" '^state step=Ctrl+N text=typing caret=6 cbytes=6 hp=3/3 '
H2="$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/p96-prefix.png --sid 1 --history 'git status|git stash|npm test' --typed 'git s' --trace-state --keys 'Alt+P;Alt+P;Alt+N;Alt+N;Alt+>' 2>&1)"
chk p96-alt-p-prefix-back-1 "$(echo "$H2" | grep -a '^state step=Alt+P ' | head -1)" '^state step=Alt+P text=git stash caret=9 '
chk p96-alt-p-prefix-back-2 "$(echo "$H2" | grep -a '^state step=Alt+P ' | sed -n 2p)" '^state step=Alt+P text=git status caret=10 '
chk p96-alt-n-prefix-forward "$(echo "$H2" | grep -a '^state step=Alt+N ' | head -1)" '^state step=Alt+N text=git stash caret=9 '
chk p96-prefix-walk-stops-without-a-match "$(echo "$H2" | grep -a '^state step=Alt+N ' | sed -n 2p)" '^state step=Alt+N text=git stash caret=9 .*status=前方一致 '
chk p96-alt-right-restores-the-prefix-line "$(echo "$H2" | grep -a '^state step=Alt+> ')" '^state step=Alt+> text=git s caret=5 '
H3="$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/p96-search.png --sid 1 --history 'alpha|beta one|beta two' --typed typing --trace-state --keys 'Ctrl+R;type:be;Enter;Ctrl+S;type:beta;Ctrl+G' 2>&1)"
chk p96-ctrl-r-starts-a-backward-search "$(echo "$H3" | grep -a '^state step=Ctrl+R ')" '^state step=Ctrl+R text=typing caret=6 .*hs=back: '
chk p96-ctrl-r-typing-previews-the-newest-match "$(echo "$H3" | grep -a '^state step=type:be ')" '^state step=type:be text=beta two caret=8 .*hs=back:be '
chk p96-enter-keeps-the-match-and-leaves-the-search "$(echo "$H3" | grep -a '^state step=Enter ')" '^state step=Enter text=beta two caret=8 .*hs=- '
chk p96-ctrl-s-searches-forward-from-the-top "$(echo "$H3" | grep -a '^state step=type:beta ')" '^state step=type:beta text=beta one caret=8 .*hs=fwd:beta '
chk p96-ctrl-g-puts-the-pre-search-line-back "$(echo "$H3" | grep -a '^state step=Ctrl+G ')" '^state step=Ctrl+G text=beta two caret=8 .*hs=- .*status=$'
C1="$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/p96-complete.png --sid 1 --history 'git status|git stash' --trace-state --keys 'set:git st;Tab;set:git stat;Tab;set:git st;Alt+?' 2>&1)"
chk p96-tab-completes-the-common-prefix "$(echo "$C1" | grep -a '^state step=Tab ' | head -1)" '^state step=Tab text=git sta caret=7 .*comp=2:0 '
chk p96-tab-completes-a-single-candidate "$(echo "$C1" | grep -a '^state step=Tab ' | sed -n 2p)" '^state step=Tab text=git status caret=10 .*comp=1:0 '
chk p96-alt-question-lists-without-editing "$(echo "$C1" | grep -a '^state step=Alt+? ')" '^state step=Alt+? text=git st caret=6 .*comp=2:1 '
chk p96-alt-ctrl-i-uses-history-only "$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/p96-chist.png --sid 1 --history 'src/keys.rs notes' --keys 'set:src/;Alt+Ctrl+I' --dump-state 2>&1 | grep -a '^state ')" '^state step=final text=src/keys.rs notes caret=17 .*comp=1:0 '
chk p96-tab-completes-a-path-against-the-process-cwd "$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/p96-path.png --sid 1 --keys 'set:src/ke;Tab' --dump-state 2>&1 | grep -a '^state ')" '^state step=final text=src/keys.rs caret=11 .*comp=1:0 '
F1="$($UI ${THEME:+--theme $THEME} --png "$E/${PFX:-ui}-p96-find.png" --sid 1 --typed 'one two one' --trace-state --keys 'Ctrl+H;type:one;Tab;type:X;Ctrl+Enter;Ctrl+Shift+Enter;Ctrl+G' 2>&1)"
chk p96-ctrl-h-opens-the-panel "$(echo "$F1" | grep -a '^state step=Ctrl+H ')" '^state step=Ctrl+H text=one two one caret=11 .*find=open:0:::0 '
chk p96-typing-edits-the-find-field "$(echo "$F1" | grep -a '^state step=type:one ')" '^state step=type:one text=one two one caret=11 .*find=open:0:one::2 '
chk p96-tab-switches-to-the-replace-field "$(echo "$F1" | grep -a '^state step=Tab ')" '^state step=Tab text=one two one caret=11 .*find=open:1:one::2 '
chk p96-ctrl-enter-replaces-the-current-match "$(echo "$F1" | grep -a '^state step=Ctrl+Enter ')" '^state step=Ctrl+Enter text=X two one caret=1 .*find=open:1:one:X:1 '
chk p96-ctrl-shift-enter-replaces-all "$(echo "$F1" | grep -a '^state step=Ctrl+Shift+Enter ')" '^state step=Ctrl+Shift+Enter text=X two X caret=1 .*find=open:1:one:X:0 '
chk p96-ctrl-g-closes-the-panel "$(echo "$F1" | grep -a '^state step=Ctrl+G ')" '^state step=Ctrl+G text=X two X caret=1 .*find=- '
FH="$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/p96-findhits.png --sid 1 --typed 'one two' --keys 'Ctrl+H;type:one' --dump-hits 2>&1 | grep -a '^hit ')"
chk p96-find-panel-query-is-clickable "$FH" '^hit .* find_field 0$'
chk p96-find-panel-replace-is-clickable "$FH" '^hit .* find_field 1$'
chk p96-find-panel-has-next "$FH" '^hit .* find_next$'; chk p96-find-panel-has-replace-one "$FH" '^hit .* find_one$'
chk p96-find-panel-has-replace-all "$FH" '^hit .* find_all$'; chk p96-find-panel-has-close "$FH" '^hit .* find_close$'
chk p96-find-all-button-runs-the-same-replace "$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/p96-findall.png --sid 1 --typed 'one two' --keys 'Ctrl+H;type:one;Tab;type:X' --click "$(echo "$FH" | grep -a '^hit .* find_all$' | head -1 | ctr)" --dump-state 2>&1 | grep -a '^state ')" '^state step=click text=X two caret=5 .*find=open:1:one:X:0 '
J1="$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/p96-jump.png --sid 1 --trace-state --keys 'set:abcabc;at:0;Ctrl+];char:c;at:4;Alt+Ctrl+];char:a;Ctrl+];char:b;Ctrl+];Esc;char:z' 2>&1)"
chk p96-ctrl-bracket-asks-for-a-character "$(echo "$J1" | grep -a '^state step=Ctrl+] ' | head -1)" '^state step=Ctrl+] text=abcabc caret=0 cbytes=0 .*jump=fwd '
chk p96-jump-forward-moves-to-the-character "$(echo "$J1" | grep -a '^state step=char:c ')" '^state step=char:c text=abcabc caret=2 cbytes=2 .*jump=- '
chk p96-alt-ctrl-bracket-jumps-back "$(echo "$J1" | grep -a '^state step=char:a ')" '^state step=char:a text=abcabc caret=3 cbytes=3 .*jump=- '
chk p96-jump-uses-the-next-occurrence "$(echo "$J1" | grep -a '^state step=char:b ')" '^state step=char:b text=abcabc caret=4 cbytes=4 .*jump=- '
chk p96-esc-cancels-the-jump-then-types-normally "$(echo "$J1" | grep -a '^state step=char:z ')" '^state step=char:z text=abcazbc caret=5 cbytes=5 '
# ---- prod97: R1-R3 / R4-R6 / R11. Every `--keys` press now runs BOTH stages the window sees: the KEYDOWN
# dispatch (panels -> config lookup -> apply_act) and the WM_CHAR TranslateMessage sends right after it.
# A key the KEYDOWN consumed must leave no character behind; the regressions below only show up in this two-stage run.
P1="$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/p97-jump.png --sid 1 --keys 'set:abcabc;at:0;Ctrl+];char:b' --dump-state 2>&1)"
chk p97-ctrl-bracket-jump-survives-its-wm-char "$(echo "$P1" | grep -a '^state ')" '^state step=final text=abcabc caret=1 cbytes=1 .*jump=- '
P2="$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/p97-tab.png --sid 1 --history 'git status|git stash' --keys 'set:git st;Tab;char:X' --dump-state 2>&1)"
chk p97-tab-completes-without-a-tab-character "$(echo "$P2" | grep -a '^state ')" '^state step=final text=git staX caret=8 cbytes=8 '
chk p97-tab-did-not-insert-a-tab "$(echo "$P2" | grep -ac "$(printf '\t')")" '^0$'
P3="$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/p97-enter.png --sid 1 --history 'alpha|beta' --keys 'Ctrl+R;type:be;Enter' --dump-state 2>&1)"
chk p97-enter-in-history-search-adds-no-newline "$(echo "$P3" | grep -a '^state ')" '^state step=final text=beta caret=4 cbytes=4 .*hs=- '
P4="$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/p97-bs.png --sid 1 --history 'alpha|beta' --keys 'Ctrl+R;type:be;Backspace' --dump-state 2>&1)"
chk p97-backspace-deletes-one-query-character "$(echo "$P4" | grep -a '^state ')" '^state step=final text=beta caret=4 cbytes=4 .*hs=back:b '
P5="$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/p97-cancel.png --sid 1 --history 'git status|git stash' --keys 'set:git st;Tab;Ctrl+];Ctrl+G' --dump-state 2>&1)"
chk p97-one-ctrl-g-clears-completion-and-jump "$(echo "$P5" | grep -a '^state ')" '^state step=final .*comp=0:0 .*jump=- '
R5="$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/p97-repeat.png --sid 1 --history 'alpha|beta one|beta two' --keys 'Ctrl+R;type:beta;Ctrl+R;Ctrl+S' --dump-state 2>&1)"
chk p97-ctrl-r-then-ctrl-s-walk-the-matches "$(echo "$R5" | grep -a '^state ')" '^state step=final text=beta two caret=8 cbytes=8 .*hs=fwd:beta '
chk p97-reassigned-cancel-key-works-in-search "$($C req '{"cmd":"config_set","keybinds":{"chat.search-cancel":"Ctrl+Q"}}' >/dev/null; $UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/p97-cancel2.png --sid 1 --history 'alpha' --typed draft --keys 'Ctrl+R;char:a;Ctrl+Q' --dump-state 2>&1 | grep -a '^state ')" '^state step=final text=draft caret=5 cbytes=5 .*hs=- '
$C req '{"cmd":"config_set","keybinds":{}}' >/dev/null
# Japanese (multibyte) through the same paths: history search/repeat, jump, find & replace.
J2="$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/p97-jp-hist.png --sid 1 --history '今日の予定|今日の天気|明日の予定' --keys 'Ctrl+R;type:今日;Ctrl+R' --dump-state 2>&1)"
chk p97-japanese-history-search-repeats "$(echo "$J2" | grep -a '^state ')" '^state step=final text=今日の予定 caret=5 cbytes=15 '
J3="$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/p97-jp-jump.png --sid 1 --keys 'set:あいあい;at:0;Ctrl+];char:い' --dump-state 2>&1)"
chk p97-japanese-jump-lands-on-a-byte-boundary "$(echo "$J3" | grep -a '^state ')" '^state step=final text=あいあい caret=1 cbytes=3 '
J4="$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/p97-jp-find.png --sid 1 --typed 'りんごとみかん' --keys 'Ctrl+H;type:りんご;Tab;type:もも;Ctrl+Enter' --dump-state 2>&1)"
chk p97-japanese-find-and-replace "$(echo "$J4" | grep -a '^state ')" '^state step=final text=ももとみかん caret=2 .*find=open:1:りんご:もも:0 '
$UI ${THEME:+--theme $THEME} --png "$E/${PFX:-ui}-p96-keys.png" --sid 1 --settings --keypick 28 2>/dev/null
chk p96-settings-shows-the-prod96-rows "$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/p96-hits.png --sid 1 --settings --keypick 28 --dump-hits 2>&1 | grep -a '^hit ')" '^hit .* key_row 28$'
# --- prod98: the @ file / $ skill / / command lists in the chat box. HACHIWARE_TRIGGER_HOME replaces ~ so the real ~/.claude is never read.
P98H="$R/data-test-ui$SFX/p98home"; P98P="$R/data-test-ui$SFX/p98proj"
mkdir -p "$P98H/.claude/skills/review" "$P98P/.claude/skills/review" "$P98P/.claude/skills/deploy" "$P98P/.claude/commands/ops" "$P98P/src"
printf -- '---\nname: review\ndescription: user level\n---\n' > "$P98H/.claude/skills/review/SKILL.md"
printf -- '---\nname: review\ndescription: project copy\n---\n' > "$P98P/.claude/skills/review/SKILL.md"
printf -- '---\nname: deploy\ndescription: >\n  ship it\n  now\n---\n' > "$P98P/.claude/skills/deploy/SKILL.md"
printf -- '---\ndescription: restart it\n---\n' > "$P98P/.claude/commands/ops/restart.md"
: > "$P98P/src/main.rs"; : > "$P98P/src/lib.rs"; : > "$P98P/README.md"
export HACHIWARE_TRIGGER_HOME="$P98H"
P98S=$($C req "{\"cmd\":\"new\",\"name\":\"p98\",\"template\":\"fake\",\"cwd\":\"$P98P\"}" | sed 's/.*"sid":\([0-9]*\).*/\1/')
p98() { $UI ${THEME:+--theme $THEME} --png "data-test-ui$SFX/p98-$1.png" --sid $P98S --keys "$2" --dump-state 2>&1 | grep -a '^state '; }
chk p98-at-lists-the-session-folder-files "$(p98 at 'type:see @')" '^state step=final text=see @ .* pick=File::6:0:README.md '
chk p98-at-filters-then-tab-inserts-the-relative-path "$(p98 at2 'type:see @mai;Tab')" '^state step=final text=see @src/main.rs  .* pick=- '
chk p98-at-inside-a-word-is-not-a-trigger "$(p98 at3 'type:a@')" '^state step=final text=a@ .* pick=- '
chk p98-dollar-lists-skills-once-per-name "$(p98 sk 'type:$')" '^state step=final text=\$ .* pick=Skill::2:0:deploy '
chk p98-dollar-choice-becomes-slash-name "$(p98 sk2 'type:$rev;Tab')" '^state step=final text=/review  .* pick=- '
chk p98-mid-text-dollar-stays-literal-and-says-so "$(p98 sk3 'type:run $')" '^state step=final text=run \$ .* pick=- status=.*先頭'
chk p98-slash-lists-custom-and-four-builtins "$(p98 cm 'type:/')" '^state step=final text=/ .* pick=Command::5:0:ops:restart '
chk p98-slash-hides-clear-and-model "$(p98 cm2 'type:/cl')" '^state step=final text=/cl .* pick=Command:cl:0:0:-'
chk p98-slash-clear-typed-by-hand-passes-through "$(p98 cm3 'type:/clear')" '^state step=final text=/clear .* pick=Command:clear:0:0:-'
chk p98-slash-down-then-enter-chooses "$(p98 cm4 'type:/co;Down;key:Enter')" '^state step=final text=/compact  .* pick=- '
chk p98-esc-closes-the-list-and-keeps-the-text "$(p98 cm5 'type:/co;Esc')" '^state step=final text=/co .* pick=- '
chk p98-ime-commit-never-opens-a-list "$(p98 ime 'ime:メール@')" '^state step=final text=メール@ .* pick=- '
chk p99-ime-multi-char-commit-ending-on-a-head-slash-says-why "$(p98 imem 'ime: /')" '^state step=final text= / .* pick=- status=IME'
chk p99-ime-lone-key-slash-counts-as-typed "$(p98 imes 'ime:/')" '^state step=final text=/ .* pick=Command::5:0:ops:restart '
chk p99-ime-lone-fullwidth-dollar-becomes-the-trigger "$(p98 imef 'ime:＄')" '^state step=final text=\$ .* pick=Skill::2:0:deploy '
chk p98-tab-without-a-list-is-still-completion "$(p98 tab 'set:git st;Tab')" '^state step=final text=git st .* pick=- '
# a big folder (this repo: dist/, evidence/, vendor/ ...): opening the list is quick and cut-offs are bounded
T98=$(date +%s%N); B98="$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/p98-big.png --sid 1 --keys 'type:@' --dump-state 2>&1 | grep -a '^state ')"; T98=$(( ($(date +%s%N) - T98) / 1000000 ))
chk p98-big-folder-list-opens "$B98" '^state step=final text=@ .* pick=File::[1-9][0-9]*:0:'
chk p98-big-folder-open-under-5s "$([ $T98 -lt 5000 ] && echo ok || echo "slow ${T98}ms")" '^ok$'
echo "p98 big-folder run (process start + scan + render): ${T98} ms"
# prod99: the REAL profile - no HACHIWARE_TRIGGER_HOME, so the home is resolved the way the shipped exe does it (USERPROFILE): $ and / must open with real data
unset HACHIWARE_TRIGGER_HOME
R99S="$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/p99-real-skill.png --sid 1 --keys 'type:$' --dump-state 2>&1 | grep -a '^state ')"
chk p99-real-home-dollar-lists-real-skills "$R99S" '^state step=final text=\$ .* pick=Skill::[1-9][0-9]*:0:'
R99C="$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/p99-real-slash.png --sid 1 --keys 'type:/' --dump-state 2>&1 | grep -a '^state ')"
chk p99-real-home-slash-lists-the-four-builtins-at-least "$R99C" '^state step=final text=/ .* pick=Command::[4-9]:0:'
chk p99-real-home-slash-down-tab-chooses-a-builtin "$($UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/p99-real-slash2.png --sid 1 --keys 'type:/co;Tab' --dump-state 2>&1 | grep -a '^state ')" '^state step=final text=/co[a-z]* .* pick=- '
# prod99: the list is opaque. Same project + same lists, one session with a long chat and one without: the panel's pixels must be identical
export HACHIWARE_TRIGGER_HOME="$P98H"
P99S=$($C req "{\"cmd\":\"new\",\"name\":\"p99\",\"template\":\"fake\",\"cwd\":\"$P98P\"}" | sed 's/.*"sid":\([0-9]*\).*/\1/')
echo "p99 sessions: p98=$P98S p99=$P99S"
for i in 1 2 3 4 5 6 7 8; do $C req "{\"cmd\":\"send\",\"sid\":$P99S,\"text\":\"history line $i with enough words to wrap across the chat column so that the area behind the list is full of text\"}" >/dev/null; $C watch 8 '"type":"result"' >/dev/null; done
$UI ${THEME:+--theme $THEME} --png data-test-ui$SFX/p99-opaque-empty.png --sid $P98S --keys 'type:/' >/dev/null 2>&1
$UI ${THEME:+--theme $THEME} --png "$E/${PFX:-ui}-p99-opaque-history.png" --sid $P99S --keys 'type:/' >/dev/null 2>&1
chk p99-list-is-opaque-over-a-long-chat "$(python -I - data-test-ui$SFX/p99-opaque-empty.png "$E/${PFX:-ui}-p99-opaque-history.png" 2>&1 <<'PYOPAQUE'
# prod99 e2e helper: the candidate list must hide the chat behind it. Two renders of the SAME list over different chats
# (one empty, one long) must agree on every pixel inside the list panel. The panel is found in each image as the box
# whose top and bottom outline rows are long bright horizontal runs (the lists are the only such lines above the input box).
import sys
from PIL import Image, ImageChops
def panel(img):
    w, h = img.size; px = img.load(); rows = []
    for y in range(300, h - 60):
        run = best = x0 = bx = 0
        for x in range(w):
            if sum(px[x, y]) > 390:
                if run == 0: x0 = x
                run += 1
                if run > best: best, bx = run, x0
            else: run = 0
        if best >= 600: rows.append((y, bx, best))
    if len(rows) < 2: return None
    return rows[0][1], rows[0][0], rows[0][1] + rows[0][2], rows[-1][0]
a, b = Image.open(sys.argv[1]).convert("RGB"), Image.open(sys.argv[2]).convert("RGB")
pa, pb = panel(a), panel(b)
if not pa or not pb: print("FAIL panel outline not found", pa, pb); sys.exit(0)
ia, ib = (pa[0] + 6, pa[1] + 6, pa[2] - 6, pa[3] - 3), (pb[0] + 6, pb[1] + 6, pb[2] - 6, pb[3] - 3)
if (ia[2] - ia[0], ia[3] - ia[1]) != (ib[2] - ib[0], ib[3] - ib[1]): print("FAIL panel sizes differ", pa, pb); sys.exit(0)
d = ImageChops.difference(a.crop(ia), b.crop(ib)).convert("L").point(lambda v: 255 if v > 8 else 0).getbbox()
print(("FAIL panel pixels differ at " + str(d)) if d else "OK panel interior identical over an empty chat and a long chat " + str(pa))
PYOPAQUE
)" '^OK '
unset HACHIWARE_TRIGGER_HOME
# --- prod100: plain arrow keys move the caret (KEYDOWN -> WM_CHAR through --keys), and the drawn caret / IME anchor follows
ar() { $UI ${THEME:+--theme $THEME} --png "data-test-ui$SFX/p100-$1.png" --sid 1 --keys "$2" --dump-state --dump-ime 2>&1; }
chk p100-left-moves-one-character "$(ar l 'set:abc;Left' | grep -a '^state ')" '^state step=final text=abc caret=2 cbytes=2 '
chk p100-left-right-roundtrip-then-type "$(ar lr 'set:abc;Left;Left;Right;type:X' | grep -a '^state ')" '^state step=final text=abXc caret=3 '
chk p100-up-moves-between-lines-keeping-the-column "$(ar u 'set:abcd\nef\nghij;Up;Up' | grep -a '^state ')" '^state step=final text=abcd\\nef\\nghij caret=4 '
chk p100-down-from-the-first-line "$(ar d 'set:abcd\nef\nghij;Ctrl+Home;Right;Right;Right;Down;Down' | grep -a '^state ')" '^state step=final text=abcd\\nef\\nghij caret=11 cbytes=11 '
chk p100-japanese-columns-count-characters "$(ar jp 'set:あいう\nえ\nおかきく;Up;Up' | grep -a '^state ')" '^state step=final text=あいう\\nえ\\nおかきく caret=3 cbytes=9 '
chk p100-arrow-keeps-history-out "$(ar h 'set:new;Up;Left' | grep -a '^state ')" '^state step=final text=new caret=2 '
chk p100-list-open-down-chooses-left-edits "$(p98 arl 'type:/co;Down;Left')" '^state step=final text=/co caret=2 .* pick=Command:c:[0-9]*:[0-9]*:'
# the drawn caret: the IME anchor (= where the caret bar is painted) moves left by one cell for Left and up by one row for Up
X0=$(ar a0 'set:abc' | grep -a '^ime: ' | awk '{print $2}'); X1=$(ar a1 'set:abc;Left' | grep -a '^ime: ' | awk '{print $2}')
chk p100-drawn-caret-follows-left "$([ -n "$X0" ] && [ "$X1" -lt "$X0" ] && echo ok || echo "x0=$X0 x1=$X1")" '^ok$'
Y0=$(ar b0 'set:abc\ndef' | grep -a '^ime: ' | awk '{print $3}'); Y1=$(ar b1 'set:abc\ndef;Up' | grep -a '^ime: ' | awk '{print $3}')
chk p100-drawn-caret-follows-up "$([ -n "$Y0" ] && [ "$Y1" -lt "$Y0" ] && echo ok || echo "y0=$Y0 y1=$Y1")" '^ok$'
# --- prod101: Home / End / Delete (KEYDOWN -> WM_CHAR through --keys); multi-line and Japanese
chk p101-home-goes-to-the-line-start "$(ar h1 'set:abc\ndef;Home' | grep -a '^state ')" '^state step=final text=abc\\ndef caret=4 '
chk p101-end-goes-to-the-line-end "$(ar e1 'set:abc\ndef;Ctrl+Home;End' | grep -a '^state ')" '^state step=final text=abc\\ndef caret=3 '
chk p101-delete-removes-the-next-character "$(ar d1 'set:abc;Ctrl+A;Delete' | grep -a '^state ')" '^state step=final text=bc caret=0 '
chk p101-delete-at-a-line-end-joins-the-lines "$(ar d2 'set:abc\ndef;Ctrl+Home;End;Delete' | grep -a '^state ')" '^state step=final text=abcdef caret=3 '
chk p101-delete-at-the-very-end-does-nothing "$(ar d3 'set:abc;Delete' | grep -a '^state ')" '^state step=final text=abc caret=3 '
chk p101-japanese-home-end-delete "$(ar jp2 'set:あいう\nえお;Home;Delete;Ctrl+Home;End;Delete' | grep -a '^state ')" '^state step=final text=あいうお caret=3 cbytes=9 '
chk p101-delete-in-an-open-list-edits-and-follows "$(p98 dl 'type:/cox;Left;Delete')" '^state step=final text=/co caret=3 .* pick=Command:co:'
chk p101-home-closes-the-list-it-left "$(p98 hl 'type:/co;Home')" '^state step=final text=/co caret=0 .* pick=- '
$C req '{"cmd":"shutdown"}' >/dev/null; sleep 0.5; kill $HP 2>/dev/null; cat data-test-ui$SFX/host.log; exit $fail
