#!/bin/bash
# Host-level E2E with the deterministic fake-claude: session create -> send -> stream events -> permission round trip
# -> terminal -> UI-disconnect survival -> sleep inhibit toggling. Exits non-zero on any failed check.
cd "$(dirname "$0")/.." || exit 1
R=$(pwd -W); . "$R/scripts/e2e-bin.sh"; use_bins
export HACHIWARE_CTL_FULL=1 HACHIWARE_HOME="$R/data-test" HACHIWARE_PIPE=hachiware-test-e2e
rm -rf data-test; mkdir -p data-test
. "$R/scripts/usage-fixture.sh"; make_usage_dir "$R/data-test/claude"; export HACHIWARE_CLAUDE_DIR="$R/data-test/claude"
# prod42: fixed usage windows; anchors pinned to "now" so the relative-time fixture stays inside (5 h cell began 1 h ago, week 3 d ago)
A5=$(date -u -d "1 hour ago" +%Y-%m-%dT%H:%M:%SZ); A7=$(date -u -d "3 days ago" +%Y-%m-%dT%H:%M:%SZ)
cat > data-test/config.json <<JSON
{"workers":{"enabled":["claude","opencode","codex","antigravity"]},"usage_anchor_5h":"$A5","usage_anchor_week":"$A7","default_cwd":"$R","summary_source":"local","title_llm":{"url":"http://127.0.0.1:18089","model":""},"templates":[{"name":"fake-edit","command":"$T/fake-claude.exe","args":[],"permission_mode":"acceptEdits"},{"name":"fake","command":"$T/fake-claude.exe","args":["--model","sonnet"],"advisor":"opus"},{"name":"silent","command":"cmd","args":["/c","exit","0"]}]}
JSON
C="$T/hachiware-ctl.exe"; fail=0
chk(){ if echo "$2" | grep -q -- "$3"; then echo "PASS $1"; else echo "FAIL $1 :: $2"; fail=1; fi; }
stop_stale "$C"
"$T/hachiware-host.exe" 2> data-test/host.log & HP=$!
sleep 1
chk status "$($C req '{"cmd":"status"}')" '"ok":true'
U=$($C req '{"cmd":"usage"}')
chk usage-5h-matches-hand-tally "$U" '"w5":{"cache_r":10000,"cache_w":1000,"in":10,"out":100,"total":11110}'
chk usage-7d-matches-hand-tally "$U" '"w7":{"cache_r":15000,"cache_w":1500,"in":15,"out":150,"total":16665}'
chk usage-session-listed "$U" '"claude_sid":"s1"'
S=$($C req '{"cmd":"new","name":"e2e","template":"fake"}'); chk new "$S" '"sid":1'
chk list "$($C req '{"cmd":"list"}')" '"branch":"master"'
chk default-cwd "$($C req '{"cmd":"list"}')" "$(basename "$R")"
$C watch 10 '"type":"result"' > data-test/stream.txt & WP=$!; sleep 0.6
$C req '{"cmd":"send","sid":1,"text":"hello slow"}' >/dev/null
sleep 1.6; chk awake-on "$($C req '{"cmd":"status"}')" '"awake":true'
wait $WP; chk stream-result "$(cat data-test/stream.txt)" 'text_delta'
sleep 1.3; chk awake-off-after-result "$($C req '{"cmd":"status"}')" '"awake":false'
# permission round trip: tool request -> pending shows in list -> answer allow -> tool_result comes back
$C req '{"cmd":"send","sid":1,"text":"run a tool"}' >/dev/null
chk perm-request "$($C watch 8 'control_request')" 'can_use_tool'
chk perm-pending "$($C req '{"cmd":"list"}')" '"pending":1'
$C req '{"cmd":"answer","sid":1,"request_id":"req_1","allow":true,"input":{}}' >/dev/null
chk perm-answered "$($C watch 8 tool_result)" "ran: echo hi"
# terminal in the session cwd; output survives a UI disconnect (each ctl watch is one UI connection)
TID=$($C req '{"cmd":"term_open","sid":1,"cols":80,"rows":20}' | sed 's/.*"tid":\([0-9]*\).*/\1/')
sleep 2
$C req "{\"cmd\":\"term_in\",\"tid\":$TID,\"data\":\"$(printf 'echo HACHIWARE_$((20+22))_OK; (Get-Location).Path\r' | base64 -w0)\"}" >/dev/null
sleep 2
W=$($C watch 2 | grep '"data":' | sed 's/.*"data":"\([^"]*\)".*/\1/' | base64 -d 2>/dev/null)
echo "$W" | grep -q 'HACHIWARE_42_OK' && echo "PASS term-replay-after-reconnect (output echoed + replayed)" || { echo "FAIL term-replay"; echo "$W" | head -c 600; fail=1; }
# prod43 / spec 3.26: the pane writes its own plain-text log under <data dir>/logs as it goes; tokens are masked, the rest stays
$C req "{\"cmd\":\"term_in\",\"tid\":$TID,\"data\":\"$(printf 'echo TOKEN= sk-ant-api03-AbCdEfGhIjKlMnOpQrStUvWxYz IP_10.1.2.3\r' | base64 -w0)\"}" >/dev/null
sleep 2
LOGF=$(ls "$HACHIWARE_HOME"/logs/*_t$TID.log 2>/dev/null | head -1)
chk termlog-file-named-by-time-and-id "$LOGF" '/[0-9]\{4\}-[0-9]\{2\}-[0-9]\{2\}_[0-9]\{6\}_t[0-9]*\.log$'
chk termlog-has-the-screen-text "$(cat "$LOGF" 2>/dev/null)" 'HACHIWARE_42_OK'
chk termlog-token-masked "$(cat "$LOGF" 2>/dev/null)" 'TOKEN= \[MASKED\]'
chk termlog-secret-not-on-disk "$(grep -ac 'AbCdEfGhIj' "$LOGF" 2>/dev/null)" '^0$'
chk termlog-ip-and-path-kept "$(cat "$LOGF" 2>/dev/null)" 'IP_10.1.2.3'
chk termlog-no-escape-codes "$(grep -acP '\x1b' "$LOGF" 2>/dev/null)" '^0$'
TID2=$($C req '{"cmd":"term_open","sid":1,"cols":80,"rows":20}' | sed 's/.*"tid":\([0-9]*\).*/\1/')
sleep 2
chk termlog-second-pane-second-file "$(ls "$HACHIWARE_HOME"/logs/*.log | wc -l)" '^[2-9]'
$C req "{\"cmd\":\"term_close\",\"tid\":$TID2}" >/dev/null
# prod43e: the log is written from the terminal core's screen (wrapped rows joined, redraws not repeated). A NARROW real ConPTY (20 columns x 8 rows), output that scrolls:
TID3=$($C req '{"cmd":"term_open","sid":1,"cols":20,"rows":8}' | sed 's/.*"tid":\([0-9]*\).*/\1/'); sleep 2
tin(){ $C req "{\"cmd\":\"term_in\",\"tid\":$TID3,\"data\":\"$(printf '%s\r' "$1" | base64 -w0)\"}" >/dev/null; sleep 1.3; }
for i in 1 2 3 4 5 6; do tin 'Write-Host ("x"*70)'; done
tin 'echo TOKEN= sk-ant-api03-AbCdEfGhIjKlMnOpQrStUvWxYz'
tin '1..60 | ForEach-Object { "n$_" }'
sleep 2
LOG3=$(ls "$HACHIWARE_HOME"/logs/*_t$TID3.log 2>/dev/null | head -1)
$C req "{\"cmd\":\"term_close\",\"tid\":$TID3}" >/dev/null; sleep 1.5
chk termlog-wrapped-output-is-one-line-each "$(grep -cE '^x{70}$' "$LOG3" 2>/dev/null)" '^6$'
chk termlog-no-20-column-fragments "$(grep -cE '^ *x{11,21}$' "$LOG3" 2>/dev/null)" '^0$'
chk termlog-redrawn-prompt-not-repeated "$(grep -c 'Write-Host' "$LOG3" 2>/dev/null)" '^6$'
chk termlog-wrap-split-token-masked "$(cat "$LOG3" 2>/dev/null)" 'TOKEN= \[MASKED\]'
chk termlog-wrap-split-secret-not-on-disk "$(grep -ac 'AbCdEfGhIj' "$LOG3" 2>/dev/null)" '^[0-2]$' # the typed command line is shown once by the echo of the input; the masked form is what is stored
chk termlog-scrolling-no-gap "$(grep -cE '^n[0-9]+$' "$LOG3" 2>/dev/null)" '^60$'
chk termlog-scrolling-no-duplicate "$(grep -E '^n[0-9]+$' "$LOG3" 2>/dev/null | sort | uniq -d | wc -l)" '^0$'
chk termlog-scrolling-in-order "$(grep -E '^n[0-9]+$' "$LOG3" 2>/dev/null | tr -d 'n' | sort -n -c && echo sorted)" 'sorted'

echo "$W" | grep -q "$(basename "$R")" && echo "PASS term-cwd-is-session-cwd" || { echo "FAIL term-cwd"; fail=1; }
# caller inside a PTY (agent/terminal process tree) must be refused; a normal caller (this script) was accepted above
$C req "{\"cmd\":\"term_in\",\"tid\":$TID,\"data\":\"$(printf "& '%s/hachiware-ctl.exe' status > '%s/data-test/ancestry.txt' 2>&1\r" "$T" "$R" | base64 -w0)\"}" >/dev/null; sleep 2.5
chk caller-in-pty-refused "$(cat data-test/ancestry.txt 2>&1)" 'refused'
chk session-survives-reconnect "$($C watch 2)" '"replay":true,"sid":1'
$C req '{"cmd":"kill","sid":1}' >/dev/null; sleep 1
chk killed "$($C req '{"cmd":"list"}')" '"state":"done"'
chk awake-off-end "$($C req '{"cmd":"status"}')" '"awake":false'
# --- 3.3 title (fallback while the local LLM is down, then LLM) and 3.4 archive
mkdir -p data-test/work
sid_of(){ sed 's/.*"sid":\([0-9]*\).*/\1/'; }
S2=$($C req "{\"cmd\":\"new\",\"template\":\"fake\",\"cwd\":\"$R/data-test/work\"}" | sid_of)
$C req "{\"cmd\":\"send\",\"sid\":$S2,\"text\":\"  READMEにブランチ運用の説明を追記して。詳細は後で\"}" >/dev/null; sleep 1.5
L=$($C req '{"cmd":"list"}'); chk title-fallback "$L" 'READMEにブランチ運用'; chk title-src-fallback "$L" '"title_src":"fallback"'
"$T/fake-llm.exe" 18089 & LP=$!; sleep 0.5
S3=$($C req "{\"cmd\":\"new\",\"template\":\"fake\",\"cwd\":\"$R/data-test/work\"}" | sid_of)
$C req "{\"cmd\":\"send\",\"sid\":$S3,\"text\":\"ローカルLLMでタイトルを付けて\"}" >/dev/null; sleep 2
chk title-llm "$($C req '{"cmd":"list"}')" 'テスト用ローカルタイトル'
echo r > data-test/work/report-e2e.md; echo d > data-test/work/e2e.diff
$C req "{\"cmd\":\"kill\",\"sid\":$S2}" >/dev/null; $C req "{\"cmd\":\"kill\",\"sid\":$S3}" >/dev/null; sleep 1.5
chk archive-written "$($C archive テスト用ローカル)" 'テスト用ローカルタイトル'
chk archive-links "$($C archive テスト用ローカル)" 'report-e2e.md'
chk archive-diff-link "$($C archive テスト用ローカル)" 'e2e.diff'
chk archive-search-folder "$($C archive work README)" 'READMEにブランチ運用'
chk archive-first-session "$($C archive e2e)" 'e2e'
chk archive-no-match "$($C archive zzznomatch | wc -c)" '^0$'
kill $LP 2>/dev/null
# --- permission modes (template / override / config default) and "always" (Claude Code's own addRules suggestion echoed back)
PE=$($C req "{\"cmd\":\"new\",\"template\":\"fake-edit\"}" | sid_of)
chk permmode-template "$($C req '{"cmd":"list"}')" '"perm_mode":"acceptEdits"'
chk permmode-passed-to-claude "$($C watch 1 | grep -a "\"sid\":$PE" | grep -ac '"permissionMode":"acceptEdits"')" '^[1-9]'
$C req "{\"cmd\":\"send\",\"sid\":$PE,\"text\":\"please edit x\"}" >/dev/null; sleep 2
W=$($C watch 1 | grep -a "\"sid\":$PE")
chk permmode-accept-edits-no-prompt "$(echo "$W" | grep -ac 'edited without prompt (acceptEdits)')" '^[1-9]'
chk permmode-accept-edits-no-card "$(echo "$W" | grep -ac control_request)" '^0$'
PB=$($C req "{\"cmd\":\"new\",\"template\":\"fake\",\"permission_mode\":\"acceptEdits\"}" | sid_of)
chk permmode-override "$($C req '{"cmd":"list"}' | grep -ao "\"id\":$PB,[^}]*")" '"perm_mode":"acceptEdits"'
chk permmode-bypass-not-over-ipc "$($C req '{"cmd":"new","template":"fake","permission_mode":"bypassPermissions"}')" '"ok":false'
chk permmode-bypass-not-in-config-default "$($C req '{"cmd":"config_set","default_permission_mode":"bypassPermissions"}')" '"ok":false'
chk permmode-invalid-rejected "$($C req '{"cmd":"new","template":"fake","permission_mode":"bogus"}')" '"ok":false'
chk permmode-config-invalid-rejected "$($C req '{"cmd":"config_set","default_permission_mode":"bogus"}')" '"ok":false'
$C req '{"cmd":"config_set","default_permission_mode":"acceptEdits"}' >/dev/null
PC=$($C req "{\"cmd\":\"new\",\"template\":\"fake\"}" | sid_of)
chk permmode-config-default "$($C req '{"cmd":"list"}' | grep -ao "\"id\":$PC,[^}]*" | grep -ac '"perm_mode":"acceptEdits"')" '^[1-9]'
$C req '{"cmd":"config_set","default_permission_mode":"default"}' >/dev/null
# prod32: font choice keys (a family name; empty = back to the default; control characters refused)
# prod33: the local UI (holding the host's ui_token) may choose 全部自動; the same request without it is refused
TOK=$(cat "$HACHIWARE_HOME/ui_token")
chk p33-bypass-refused-without-token "$($C req '{"cmd":"config_set","default_permission_mode":"bypassPermissions"}')" '"ok":false'
chk p33-bypass-refused-wrong-token "$($C req '{"cmd":"config_set","default_permission_mode":"bypassPermissions","ui_token":"nope"}')" '"ok":false'
chk p33-bypass-accepted-with-ui-token "$($C req "{\"cmd\":\"config_set\",\"default_permission_mode\":\"bypassPermissions\",\"ui_token\":\"$TOK\"}")" '"default_permission_mode":"bypassPermissions"'
$C req '{"cmd":"config_set","default_permission_mode":"default"}' >/dev/null
chk font-config-set "$($C req '{"cmd":"config_set","ui_font":"Meiryo UI","mono_font":"Cascadia Mono"}' >/dev/null; $C req '{"cmd":"config_get"}')" '"ui_font":"Meiryo UI"'
chk font-config-mono-kept "$($C req '{"cmd":"config_get"}')" '"mono_font":"Cascadia Mono"'
chk font-config-bad-name-rejected "$($C req "{\"cmd\":\"config_set\",\"ui_font\":\"$(printf 'x%.0s' $(seq 1 101))\"}")" '"ok":false' # a name over 100 chars is refused (control characters are refused by the same check)
chk font-config-clear "$($C req '{"cmd":"config_set","ui_font":"","mono_font":""}' >/dev/null; $C req '{"cmd":"config_get"}' | grep -ac 'ui_font\|mono_font')" '^0$'
SA=$($C req "{\"cmd\":\"new\",\"template\":\"fake\"}" | sid_of)
$C req "{\"cmd\":\"send\",\"sid\":$SA,\"text\":\"run a tool please\"}" >/dev/null; sleep 1.5
$C req "{\"cmd\":\"answer\",\"sid\":$SA,\"request_id\":\"req_1\",\"allow\":true,\"always\":true,\"input\":{}}" >/dev/null
sleep 1.5; chk always-sends-updated-permissions "$($C watch 1 | grep -a "\"sid\":$SA" | grep -ac 'saved: addRules:echo hi')" '^[1-9]'
SN=$($C req "{\"cmd\":\"new\",\"template\":\"fake\"}" | sid_of)
$C req "{\"cmd\":\"send\",\"sid\":$SN,\"text\":\"nosugg tool\"}" >/dev/null; sleep 1.5
$C req "{\"cmd\":\"answer\",\"sid\":$SN,\"request_id\":\"req_1\",\"allow\":true,\"always\":true,\"input\":{}}" >/dev/null
sleep 1.5; W=$($C watch 1 | grep -a "\"sid\":$SN")
chk always-ignored-without-suggestion "$(echo "$W" | grep -ac 'ran: echo hi"')" '^[1-9]'
chk always-not-saved-without-suggestion "$(echo "$W" | grep -ac 'saved:')" '^0$'
for x in $PE $PB $PC $SA $SN; do $C req "{\"cmd\":\"kill\",\"sid\":$x}" >/dev/null; done
# --- closing a terminal pane (the UI's x button): it must come back fast, unregister everywhere, and never resurrect
terms_of(){ $C req '{"cmd":"list"}' | sed -n "s/.*\"id\":$1,[^}]*\"terms\":\(\[[^]]*\]\).*/\1/p"; }   # one session's term list
SL=$($C req '{"cmd":"new","name":"端末を閉じる","template":"fake"}' | sid_of)
TC1=$($C req "{\"cmd\":\"term_open\",\"sid\":$SL,\"cols\":60,\"rows\":20}" | sed 's/.*"tid":\([0-9]*\).*/\1/')
sleep 1.5
$C req "{\"cmd\":\"term_in\",\"tid\":$TC1,\"data\":\"$(printf 'Start-Sleep -Seconds 90\r' | base64 -w0)\"}" >/dev/null
sleep 1
R9=$(timeout 5 "$C" req "{\"cmd\":\"term_close\",\"tid\":$TC1}"); rc=$?
if [ $rc -ne 0 ]; then echo "FAIL close-busy-term-no-hang :: exit=$rc (no reply within 5 s)"; fail=1; else chk close-busy-term-ok "$R9" '"ok":true'; fi
chk closed-term-listed-none-for-that-session "$(terms_of $SL)" '^\[\]$'
# prod8b: term_close is IDEMPOTENT - closing an already-gone terminal answers ok:true (the UI dropped its pane at the
# click; a second × must not raise a failure notice). This answered "no such term" before.
R9=$(timeout 5 "$C" req "{\"cmd\":\"term_close\",\"tid\":$TC1}"); rc=$?
if [ $rc -ne 0 ]; then echo "FAIL double-close-no-hang :: exit=$rc"; fail=1; else chk double-close-returns-ok "$R9" '"ok":true'; fi
# prod8c INPUT CHECK (review): an id that was NEVER assigned is not "valid but already gone". term_close must answer
# ok:false for a missing tid and for tid 0 (the counter starts at 1, so no term is ever known by 0). Only a real id,
# now detached, keeps answering ok:true above.
chk term-close-missing-tid-errors "$($C req '{"cmd":"term_close"}')" '"ok":false'
chk term-close-zero-tid-errors "$($C req '{"cmd":"term_close","tid":0}')" '"ok":false'
# prod8b: term_closed goes out EXACTLY ONCE. Subscribe BEFORE the close; a moment later the reader thread sees the
# killed shell die and - being already unregistered by term_close - must NOT announce it again (old builds sent twice).
TX=$($C req "{\"cmd\":\"term_open\",\"sid\":$SL,\"cols\":60,\"rows\":20}" | sed 's/.*"tid":\([0-9]*\).*/\1/')
sleep 1
$C req "{\"cmd\":\"term_in\",\"tid\":$TX,\"data\":\"$(printf 'Start-Sleep -Seconds 30\r' | base64 -w0)\"}" >/dev/null
"$C" watch 5 > data-test/stream-one-close.txt & WCP=$!
sleep 0.8
timeout 5 "$C" req "{\"cmd\":\"term_close\",\"tid\":$TX}" >/dev/null || { echo "FAIL close-for-single-announce"; fail=1; }
wait $WCP
NC=$(grep -ac "\"ev\":\"term_closed\",\"tid\":$TX}$" data-test/stream-one-close.txt)
chk term-closed-sent-once "$NC" '^1$'
# a reconnect must not replay a terminal that is gone (the pane would come back on its own otherwise)
sleep 1.2
NR=$($C watch 2 | grep -ac "term_open\",\"tid\":$TC1")
chk no-replay-of-closed-term "$NR" '^0$'
# and closing while the shell is producing output keeps every request quick (10 rounds, worst < 2 s)
worst=0
for i in $(seq 1 8); do
  tx=$($C req "{\"cmd\":\"term_open\",\"sid\":$SL,\"cols\":60,\"rows\":20}" | sed 's/.*"tid":\([0-9]*\).*/\1/')
  $C req "{\"cmd\":\"term_in\",\"tid\":$tx,\"data\":\"$(printf 'Start-Sleep -Milliseconds 250; echo r%s\r' "$i" | base64 -w0)\"}" >/dev/null
  t0=$(date +%s%3N); timeout 5 "$C" req "{\"cmd\":\"term_close\",\"tid\":$tx}" >/dev/null || { echo "FAIL close-loop-round$i-no-reply"; fail=1; }
  t1=$(date +%s%3N); d=$((t1-t0)); [ $d -gt $worst ] && worst=$d
done
echo "close loop: worst ${worst} ms"
[ $worst -lt 2000 ] && echo "PASS close-loop-under-2s (worst ${worst} ms)" || { echo "FAIL close-loop-under-2s :: worst ${worst} ms"; fail=1; }
# the session-side x drops its panes too
TC2=$($C req "{\"cmd\":\"term_open\",\"sid\":$SL,\"cols\":60,\"rows\":20}" | sed 's/.*"tid":\([0-9]*\).*/\1/')
sleep 1.5
timeout 5 "$C" req "{\"cmd\":\"kill\",\"sid\":$SL}" >/dev/null || { echo "FAIL kill-session-no-hang"; fail=1; }
sleep 1.2
chk kill-session-drops-its-terms "$(terms_of $SL)" '^\[\]$'
# --- rename: data migrated from the old %LOCALAPPDATA%\oreore-terminal (copy, old dir untouched), old default theme "gilt" -> "hachiware" once
M=$R/data-test-mig; rm -rf "$M"; mkdir -p "$M/oreore-terminal"
echo '{"title":"旧データ","cwd":"C:/old","branch":"","first_prompt":"","started":"2026-01-01 00:00:00","ended":"2026-01-01 00:01:00","links":[]}' > "$M/oreore-terminal/archive.jsonl"
echo '{"default_cwd":"C:/x","theme":"gilt","templates":[{"name":"t","command":"x","args":[]}]}' > "$M/oreore-terminal/config.json"
env -u HACHIWARE_HOME LOCALAPPDATA="$M" HACHIWARE_PIPE=hachiware-test-mig "$T/hachiware-host.exe" 2> "$M/host.log" & MP=$!; sleep 1
chk rename-archive-migrated "$(HACHIWARE_PIPE=hachiware-test-mig $C archive 旧データ)" '旧データ'
chk rename-new-dir-used "$(ls "$M/hachiware" 2>&1)" 'archive.jsonl'
chk rename-old-dir-untouched "$(ls "$M/oreore-terminal" 2>&1)" 'archive.jsonl'
chk rename-old-default-theme-migrated "$(HACHIWARE_PIPE=hachiware-test-mig $C req '{"cmd":"config_get"}')" '"theme":"hachiware"'
HACHIWARE_PIPE=hachiware-test-mig $C req '{"cmd":"shutdown"}' >/dev/null; sleep 0.5; kill $MP 2>/dev/null
M2=$R/data-test-mig2; rm -rf "$M2"; mkdir -p "$M2"
echo '{"default_cwd":"C:/x","theme":"gilt","theme_v":2,"templates":[{"name":"t","command":"x","args":[]}]}' > "$M2/config.json"
HACHIWARE_HOME="$M2" HACHIWARE_PIPE=hachiware-test-mig2 "$T/hachiware-host.exe" 2> "$M2/host.log" & MP=$!; sleep 1
chk rename-explicit-theme-kept "$(HACHIWARE_PIPE=hachiware-test-mig2 $C req '{"cmd":"config_get"}')" '"theme":"gilt"'
HACHIWARE_PIPE=hachiware-test-mig2 $C req '{"cmd":"shutdown"}' >/dev/null; sleep 0.5; kill $MP 2>/dev/null
rm -rf "$M" "$M2"
# --- 3.11 session restore + resume: create -> host dies -> host restarts -> list still has it (done, resumable) -> resume -> usable
RH=$R/data-test-restore; RP=hachiware-test-restore; rm -rf "$RH"; mkdir -p "$RH/work"
cp data-test/config.json "$RH/config.json"
RC(){ HACHIWARE_HOME="$RH" HACHIWARE_PIPE=$RP "$C" "$@"; }
HACHIWARE_HOME="$RH" HACHIWARE_PIPE=$RP "$T/hachiware-host.exe" 2> "$RH/host1.log" & RH1=$!; sleep 1
RS=$(RC req "{\"cmd\":\"new\",\"name\":\"復元テスト\",\"template\":\"fake\",\"cwd\":\"$R/data-test-restore/work\"}" | sid_of)
RC req "{\"cmd\":\"send\",\"sid\":$RS,\"text\":\"restore me please\"}" >/dev/null; sleep 1.5
chk restore-file-written "$(cat "$RH/sessions.json" 2>&1)" '"claude_sid": "fake-0001"'
RC req '{"cmd":"shutdown"}' >/dev/null; sleep 1; kill $RH1 2>/dev/null
HACHIWARE_HOME="$RH" HACHIWARE_PIPE=$RP "$T/hachiware-host.exe" 2> "$RH/host2.log" & RH2=$!; sleep 1
RL=$(RC req '{"cmd":"list"}')
chk restore-session-listed "$RL" '"name":"復元テスト"'
chk restore-state-done-resumable "$RL" '"resumable":true'
chk restore-keeps-template-and-folder "$RL" "\"template\":\"fake\""
chk restore-id-kept "$RL" "\"id\":$RS,"
chk restore-history-replayed "$(RC watch 1)" 'restore me please'
chk resume-refused-twice-prep "$(RC req '{"cmd":"resume","sid":999}')" '"ok":false'
RC req "{\"cmd\":\"resume\",\"sid\":$RS}" | grep -q '"ok":true' && echo "PASS resume-ok" || { echo "FAIL resume-ok"; fail=1; }
sleep 1
chk resume-passes-saved-claude-session-id "$(RC watch 1 | grep -a '"resumed"')" '"resumed":"fake-0001"'
chk resume-session-live "$(RC req '{"cmd":"list"}')" '"state":"waiting"'
chk resume-second-resume-refused "$(RC req "{\"cmd\":\"resume\",\"sid\":$RS}")" '"ok":false'
RC req "{\"cmd\":\"send\",\"sid\":$RS,\"text\":\"after resume\"}" >/dev/null; sleep 1.5
chk resume-works-as-normal-session "$(RC watch 1 | grep -a 'after resume' | grep -ac '"type":"result"\|受け取った指示')" '^[1-9]'
# --- prod127: the independent picks (agent+model / permission / 司令塔 / 慎重) applied on top of a template, kept for resume
pj(){ node -e 'const l=JSON.parse(require("fs").readFileSync(0,"utf8"));const s=l.sessions.find(x=>x.id==process.argv[1]);console.log(s?JSON.stringify([s.agent,s.orch,s.perm_mode,s.model,s.effort,s.state]):"none")' "$1"; }
PS=$(RC req "{\"cmd\":\"new\",\"name\":\"picks\",\"template\":\"fake\",\"cwd\":\"$R/data-test-restore/work\",\"model\":\"opus\",\"permission_mode\":\"acceptEdits\",\"agent\":\"claude\",\"orch\":true,\"careful\":true}" | sid_of)
chk picks-create-applies-all-four "$(RC req '{"cmd":"list"}' | pj $PS)" '\["claude",true,"acceptEdits","opus","medium","waiting"\]'
RC req "{\"cmd\":\"send\",\"sid\":$PS,\"text\":\"picks first turn\"}" >/dev/null; sleep 1.5
chk picks-launch-persisted "$(cat "$RH/sessions.json")" '"launch"'
RC req "{\"cmd\":\"kill\",\"sid\":$PS}" >/dev/null; sleep 1
RC req "{\"cmd\":\"resume\",\"sid\":$PS}" | grep -q '"ok":true' && echo "PASS picks-resume-ok" || { echo "FAIL picks-resume-ok"; fail=1; }
sleep 1
chk picks-resume-keeps-司令塔-and-modes "$(RC req '{"cmd":"list"}' | pj $PS)" '\["claude",true,"acceptEdits","opus","medium","waiting"\]'
# the same template without picks is untouched, and the old agent-only shape still maps to its own template
PN=$(RC req "{\"cmd\":\"new\",\"name\":\"plain\",\"template\":\"fake\",\"cwd\":\"$R/data-test-restore/work\"}" | sid_of)
chk picks-absent-leaves-template "$(RC req '{"cmd":"list"}' | pj $PN)" '\["claude",false,'
# 司令塔 / 慎重 outside Claude are refused rather than dropped; a bad agent / non-bool flag is refused
chk picks-orch-needs-claude "$(RC req "{\"cmd\":\"new\",\"template\":\"fake\",\"cwd\":\"$R/data-test-restore/work\",\"agent\":\"codex\",\"orch\":true}")" '"ok":false'
chk picks-bad-agent-refused "$(RC req "{\"cmd\":\"new\",\"template\":\"fake\",\"agent\":\"gpt\",\"orch\":false}")" '"ok":false'
chk picks-bad-flag-refused "$(RC req "{\"cmd\":\"new\",\"template\":\"fake\",\"orch\":\"yes\"}")" '"ok":false'
chk picks-choices-offer-agents-and-pick "$(RC req '{"cmd":"remote_choices"}')" '"agents":\[{"id":"claude".*"pick":{"agent":"claude"'
chk picks-full-auto-needs-the-ui-token "$(RC req "{\"cmd\":\"new\",\"template\":\"fake\",\"cwd\":\"$R/data-test-restore/work\",\"permission_mode\":\"bypassPermissions\",\"orch\":false}")" '"ok":false'
# prod25 R8: a secret typed into a session never reaches history/<id>.jsonl in the clear
RC req "{\"cmd\":\"send\",\"sid\":$RS,\"text\":\"my key sk-ant-api03-ABCDEFGHIJKLMNOPQRSTUVWXYZ0123 end\"}" >/dev/null; sleep 1.5
chk r8-history-file-written "$(cat "$RH/history/$RS.jsonl")" 'my key'
if grep -aq 'ABCDEFGHIJKLMNOPQRSTUVWXYZ0123' "$RH/history/$RS.jsonl"; then echo "FAIL r8-history-file-is-masked"; fail=1; else echo "PASS r8-history-file-is-masked"; fi
RN=$(RC req "{\"cmd\":\"new\",\"template\":\"fake\",\"cwd\":\"$R/data-test-restore/work\"}" | sid_of)
chk restore-new-id-after-restore-does-not-collide "$RN" '^[0-9]*$'; [ "$RN" -gt "$RS" ] && echo "PASS restore-next-id-above-restored" || { echo "FAIL restore-next-id :: $RN <= $RS"; fail=1; }
RC req "{\"cmd\":\"kill\",\"sid\":$RS}" >/dev/null; RC req "{\"cmd\":\"kill\",\"sid\":$RN}" >/dev/null; sleep 1.5
chk resume-end-archived-again "$(RC archive 復元テスト | grep -ac 復元テスト)" '^2$'
# prod25 R3: "drop" takes a finished session off the list; the archive keeps it; a live or unknown one is refused
chk drop-unknown-refused "$(RC req '{"cmd":"drop","sid":999}')" '"ok":false'
RD=$(RC req "{\"cmd\":\"new\",\"template\":\"fake\",\"cwd\":\"$R/data-test-restore/work\"}" | sid_of)
chk drop-live-refused "$(RC req "{\"cmd\":\"drop\",\"sid\":$RD}")" '"ok":false'
RC req "{\"cmd\":\"kill\",\"sid\":$RD}" >/dev/null; RC req "{\"cmd\":\"kill\",\"sid\":$RS}" >/dev/null; sleep 1.5
chk drop-finished-ok "$(RC req "{\"cmd\":\"drop\",\"sid\":$RS}")" '"ok":true'
if RC req '{"cmd":"list"}' | grep -aq "\"id\":$RS,"; then echo "FAIL drop-removes-from-list"; fail=1; else echo "PASS drop-removes-from-list"; fi
chk drop-archive-keeps-it "$(RC archive 復元テスト | grep -ac 復元テスト)" '^[2-9]'
[ -f "$RH/history/$RS.jsonl" ] && { echo "FAIL drop-removes-history-file"; fail=1; } || echo "PASS drop-removes-history-file"
chk drop-sessions-json-updated "$(grep -ac "\"id\": $RS," "$RH/sessions.json")" '^0$'
# prod55: fork = a NEW card that continues a finished session's conversation (--resume <claude id> --fork-session); a live or unknown one is refused
RFN=$(RC req "{\"cmd\":\"fork\",\"sid\":$RN}" | sid_of)
chk fork-makes-a-new-session "$RFN" '^[0-9][0-9]*$'; [ "$RFN" != "$RN" ] && echo "PASS fork-id-differs-from-the-source" || { echo "FAIL fork-id-differs-from-the-source"; fail=1; }
sleep 1
chk fork-passes-resume-and-fork-session "$(RC watch 1 | grep -a '"forked":true')" '"resumed":"fake-0001"'
chk fork-has-its-own-claude-session-id "$(RC req '{"cmd":"list"}' | tr '{' '
' | grep -a "\"id\":$RFN,")" '"state":"waiting"'
chk fork-keeps-folder-and-template "$(RC req '{"cmd":"list"}' | tr '{' '
' | grep -a "\"id\":$RFN,")" '"template":"fake"'
chk fork-source-stays-finished "$(RC req '{"cmd":"list"}' | tr '{' '
' | grep -a "\"id\":$RN,")" '"state":"done"'
# prod78: a LIVE session with a known Claude id forks too; the source is left running and untouched
RFL=$(RC req "{\"cmd\":\"fork\",\"sid\":$RFN}" | sid_of)
chk p78-fork-of-a-live-session-makes-a-new-one "$RFL" '^[0-9][0-9]*$'; [ "$RFL" != "$RFN" ] && echo "PASS p78-live-fork-id-differs" || { echo "FAIL p78-live-fork-id-differs"; fail=1; }
sleep 1
chk p78-live-fork-source-keeps-running "$(RC req '{"cmd":"list"}' | tr '{' '
' | grep -a "\"id\":$RFN,")" '"state":"waiting"'
chk p78-live-fork-source-still-answers "$(RC req "{\"cmd\":\"send\",\"sid\":$RFN,\"text\":\"hi\"}")" '"ok":true'
# prod78: one-press アーカイブ on a live session = kill + then_drop -> gone from the list, present in the archive
RC req "{\"cmd\":\"kill\",\"sid\":$RFL,\"then_drop\":true}" >/dev/null; sleep 2
if RC req '{"cmd":"list"}' | grep -aq "\"id\":$RFL,"; then echo "FAIL p78-archive-live-leaves-the-list"; fail=1; else echo "PASS p78-archive-live-leaves-the-list"; fi
chk p78-archive-live-is-in-the-archive "$(RC archive 分岐 | grep -ac 分岐)" '^[1-9]'
chk fork-unknown-refused "$(RC req '{"cmd":"fork","sid":999}')" '"ok":false'
sleep 1; chk fork-claude-id-is-the-new-one "$(cat "$RH/sessions.json")" 'fork-of-fake-0001'
RC req "{\"cmd\":\"kill\",\"sid\":$RFN}" >/dev/null
RC req '{"cmd":"shutdown"}' >/dev/null; sleep 0.5; kill $RH2 2>/dev/null
# a corrupt sessions.json must not stop the host
echo '{broken' > "$RH/sessions.json"
HACHIWARE_HOME="$RH" HACHIWARE_PIPE=$RP "$T/hachiware-host.exe" 2> "$RH/host3.log" & RH3=$!; sleep 1
chk restore-corrupt-file-host-still-starts "$(RC req '{"cmd":"list"}')" '"sessions":\[\]'
RC req '{"cmd":"shutdown"}' >/dev/null; sleep 0.5; kill $RH3 2>/dev/null; rm -rf "$RH"
# --- 3.15 next-prompt queue: busy session holds instructions, sends them in order when the answer ends, cancelled ones never go
QH=$R/data-test-queue; QP=hachiware-test-queue; rm -rf "$QH"; mkdir -p "$QH/work"; cp data-test/config.json "$QH/config.json"
QC(){ HACHIWARE_HOME="$QH" HACHIWARE_PIPE=$QP "$C" "$@"; }
HACHIWARE_HOME="$QH" HACHIWARE_PIPE=$QP "$T/hachiware-host.exe" 2> "$QH/host.log" & QHP=$!; sleep 1
QS=$(QC req "{\"cmd\":\"new\",\"name\":\"キュー\",\"template\":\"fake\",\"cwd\":\"$R/data-test-queue/work\"}" | sid_of)
chk queue-idle-send-not-queued "$(QC req "{\"cmd\":\"send\",\"sid\":$QS,\"text\":\"first slow\"}")" '"ok":true'
chk queue-first-1 "$(QC req "{\"cmd\":\"send\",\"sid\":$QS,\"text\":\"Q-one\"}")" '"queued":1'
chk queue-first-2 "$(QC req "{\"cmd\":\"send\",\"sid\":$QS,\"text\":\"Q-cancelled\"}")" '"queued":2'
chk queue-first-3 "$(QC req "{\"cmd\":\"send\",\"sid\":$QS,\"text\":\"Q-three\"}")" '"queued":3'
chk queue-visible-in-list "$(QC req '{"cmd":"list"}')" '"queue":\["Q-one","Q-cancelled","Q-three"\]'
chk queue-not-sent-yet "$(QC watch 1 | grep -a 'hachiware_user' | grep -ac 'Q-one')" '^0$'
chk unqueue-bad-index-refused "$(QC req "{\"cmd\":\"unqueue\",\"sid\":$QS,\"idx\":9}")" '"ok":false'
chk unqueue-ok "$(QC req "{\"cmd\":\"unqueue\",\"sid\":$QS,\"idx\":1}")" '"ok":true'
chk queue-after-cancel "$(QC req '{"cmd":"list"}')" '"queue":\["Q-one","Q-three"\]'
sleep 9 # first slow (3 s) + two more answers
QW=$(QC watch 1)
chk queue-sent-q1 "$(echo "$QW" | grep -ac '受け取った指示: Q-one')" '^1$'
chk queue-sent-q3 "$(echo "$QW" | grep -ac '受け取った指示: Q-three')" '^1$'
chk queue-cancelled-never-sent "$(echo "$QW" | grep -ac 'Q-cancelled')" '^0$'
chk queue-order-q1-before-q3 "$(echo "$QW" | grep -a '受け取った指示: Q-' | head -1)" 'Q-one'
chk queue-empty-after-drain "$(QC req '{"cmd":"list"}')" '"queue":\[\]'
chk queue-drained-session-idle "$(QC req '{"cmd":"list"}')" '"state":"waiting"'
# ended session: queued text is dropped (not kept for a later resume), and the session never auto-sends it
QC req "{\"cmd\":\"send\",\"sid\":$QS,\"text\":\"second slow\"}" >/dev/null
QC req "{\"cmd\":\"send\",\"sid\":$QS,\"text\":\"Q-dies\"}" >/dev/null
QC req "{\"cmd\":\"kill\",\"sid\":$QS}" >/dev/null; sleep 2
chk queue-dropped-when-session-ends "$(QC req '{"cmd":"list"}')" '"queue":\[\]'
# --- prod79: sending to a PAUSED session resumes it AND delivers the message in one action (the ▶ stays for a bare resume)
qsess(){ QC req '{"cmd":"list"}' | grep -ao "{[^{}]*\"id\":$1[,}][^{}]*}"; }
chk p79-paused-before-the-send "$(qsess $QS)" '"state":"done"'
TB=$(qsess $QS | grep -ao '"turns":[0-9]*' | grep -ao '[0-9]*$')
chk p79-send-to-paused-accepted "$(QC req "{\"cmd\":\"send\",\"sid\":$QS,\"text\":\"p79 continue slow\"}")" '"ok":true'
chk p79-resumed-and-running "$(qsess $QS)" '"state":"running"' # "slow" keeps the child busy ~3 s: this is the state a window shows while it works
sleep 4 # the stand-in answers after its 3 s wait; the events below are then in the session's history
chk p79-used-the-saved-claude-id "$(QC watch 6 | grep -ac '\"resumed\":\"fake-0001\"')" '^1$'
chk p79-message-reached-the-model "$(QC watch 8 '受け取った指示: p79')" '受け取った指示: p79'
TA=$(qsess $QS | grep -ao '"turns":[0-9]*' | grep -ao '[0-9]*$'); [ "${TA:-0}" -gt "${TB:-0}" ] && echo "PASS p79-turn-advanced-after-the-answer ($TB -> $TA)" || { echo "FAIL p79-turn-advanced :: before=${TB:-?} after=$TA"; fail=1; }
# prod79: a session that ended WITHOUT a Claude Code id cannot be continued - the send is refused (the UI keeps the typed text; see e2e-ui)
ZS=$(QC req "{\"cmd\":\"new\",\"name\":\"IDなし終了\",\"template\":\"silent\",\"cwd\":\"$R/data-test-queue/work\"}" | sid_of); sleep 1.5
chk p79-no-id-session-ended "$(qsess $ZS)" '"state":"done"'
chk p79-no-id-not-resumable "$(qsess $ZS)" '"resumable":false'
chk p79-send-to-no-id-refused "$(QC req "{\"cmd\":\"send\",\"sid\":$ZS,\"text\":\"y\"}")" '"ok":false'
QC req '{"cmd":"shutdown"}' >/dev/null; sleep 0.5; kill $QHP 2>/dev/null; rm -rf "$QH"
# --- 3.9 / 3.10 notification ring state, latest notification text, listening ports (stub Claude)
NH=$R/data-test-notif; NP=hachiware-test-notif; rm -rf "$NH"; mkdir -p "$NH/work"; cp data-test/config.json "$NH/config.json"
NC(){ HACHIWARE_HOME="$NH" HACHIWARE_PIPE=$NP "$C" "$@"; }
HACHIWARE_HOME="$NH" HACHIWARE_PIPE=$NP "$T/hachiware-host.exe" 2> "$NH/host.log" & NHP=$!; sleep 1
NA=$(NC req "{\"cmd\":\"new\",\"name\":\"通知A\",\"template\":\"fake\",\"cwd\":\"$R/data-test-notif/work\"}" | sid_of)
NB=$(NC req "{\"cmd\":\"new\",\"name\":\"通知B\",\"template\":\"fake\",\"cwd\":\"$R/data-test-notif/work\"}" | sid_of)
nsess(){ NC req '{"cmd":"list"}' | grep -ao "{[^{}]*\"id\":$1[,}][^{}]*}"; }
nun(){ nsess "$1" | grep -ao '"unread":[0-9]*' | grep -ao '[0-9]*$'; }
chk notif-fresh-session-not-unread "$(nsess $NA)" '"unread":0'
NC req "{\"cmd\":\"send\",\"sid\":$NB,\"text\":\"hi\"}" >/dev/null; sleep 1.5
chk notif-done-marks-unread "$(nsess $NB)" '"unread":[1-9]'
chk notif-done-text "$(nsess $NB)" '"last_note":"完了: done"'
chk notif-other-session-untouched "$(nsess $NA)" '"unread":0'
NC req "{\"cmd\":\"send\",\"sid\":$NA,\"text\":\"tool please\"}" >/dev/null; sleep 1.5
chk notif-approval-marks-unread "$(nsess $NA)" '"last_note":"承認待ち: Bash"'
if [ "$(nun $NA)" -gt "$(nun $NB)" ]; then echo "PASS notif-newer-notification-has-higher-seq (jump target = latest)"; else echo "FAIL notif-seq :: A=$(nun $NA) B=$(nun $NB)"; fail=1; fi
NC req "{\"cmd\":\"answer\",\"sid\":$NA,\"request_id\":\"req_1\",\"allow\":true,\"input\":{}}" >/dev/null; sleep 1.5
chk notif-done-after-approval "$(nsess $NA)" '"last_note":"完了: done"'
NC req "{\"cmd\":\"send\",\"sid\":$NB,\"text\":\"limitstop\"}" >/dev/null; sleep 1.2
chk notif-usage-limit-text "$(nsess $NB)" '"last_note":"使用制限で停止"'
chk seen-clears-only-that-session "$(NC req "{\"cmd\":\"seen\",\"sid\":$NA}" >/dev/null; nsess $NA)" '"unread":0'
chk seen-leaves-other-unread "$(nsess $NB)" '"unread":[1-9]'
chk seen-unknown-session-refused "$(NC req '{"cmd":"seen","sid":99}')" '"ok":false'
chk ports-none-by-default "$(nsess $NA)" '"ports":\[\]'
NC req "{\"cmd\":\"send\",\"sid\":$NA,\"text\":\"listen now\"}" >/dev/null; sleep 1
NPORT=$(NC watch 1 | grep -ao 'listening on [0-9]*' | grep -ao '[0-9]*$' | head -1); sleep 4
chk ports-detected-in-session-tree "$(nsess $NA)" "\"ports\":\[$NPORT\]"
chk ports-not-attributed-to-other-session "$(nsess $NB)" '"ports":\[\]'
NC req '{"cmd":"shutdown"}' >/dev/null; sleep 0.5; kill $NHP 2>/dev/null; rm -rf "$NH"
# --- prod14: 3.16 secrets are masked before they reach the archive / sessions.json, 3.17 command blocks (OSC 133), 3.19 dev-server URL
SQ=$($C req '{"cmd":"new","template":"fake"}' | sid_of)
$C req "{\"cmd\":\"send\",\"sid\":$SQ,\"text\":\"秘密テスト sk-ant-api03-ABCDEFGHIJKLMNOPQRSTUVWXYZ0123 と password=hunter2xyz を使って\"}" >/dev/null; sleep 1.5
SQT=$($C req "{\"cmd\":\"term_open\",\"sid\":$SQ,\"cols\":80,\"rows\":20}" | sed 's/.*"tid":\([0-9]*\).*/\1/'); sleep 3
tin(){ $C req "{\"cmd\":\"term_in\",\"tid\":$SQT,\"data\":\"$(printf '%s\r' "$1" | base64 -w0)\"}" >/dev/null; sleep 1.8; }
tin 'echo BLK_ONE'; tin 'cmd /c exit 5'; tin 'Write-Host "Local: http://localhost:5173/  see src/lib.rs:7"'
BL=$($C req "{\"cmd\":\"term_blocks\",\"tid\":$SQT}")
chk blocks-cut-by-osc133-command-text "$BL" '"cmd":"echo BLK_ONE"'
chk blocks-output-is-plain-text "$BL" '"output":"BLK_ONE"'
chk blocks-exit-code-zero "$BL" '"exit":0,"ms":[0-9]*,"n":1'
chk blocks-exit-code-five "$BL" '"cmd":"cmd /c exit 5","exit":5'
chk blocks-three-in-order "$BL" '"n":3'
chk blocks-replayed-to-a-new-client "$($C watch 2)" '"ev":"block","exit":0'
chk devserver-url-detected "$($C req '{"cmd":"list"}')" '"dev_urls":\["http://localhost:5173"\]'
chk blocks-unknown-term-refused "$($C req '{"cmd":"term_blocks","tid":9999}')" '"ok":false'
$C req "{\"cmd\":\"term_close\",\"tid\":$SQT}" >/dev/null; sleep 0.5
chk devserver-url-cleared-with-its-terminal "$($C req '{"cmd":"list"}' | grep -ao "{[^{}]*\"id\":$SQ[,}][^{}]*}")" '"dev_urls":\[\]'
$C req "{\"cmd\":\"kill\",\"sid\":$SQ}" >/dev/null; sleep 1.5
AR=$($C req '{"cmd":"archive","q":"秘密テスト"}')
chk archive-has-the-session-masked "$AR" '\[MASKED\]'
if echo "$AR" | grep -q 'ABCDEFGHIJ\|hunter2'; then echo "FAIL archive-reply-leaks-secret :: $AR"; fail=1; else echo "PASS archive-reply-has-no-secret"; fi
if grep -aq 'ABCDEFGHIJ\|hunter2' data-test/archive.jsonl data-test/sessions.json 2>/dev/null; then echo "FAIL files-leak-secret"; fail=1; else echo "PASS archive.jsonl-and-sessions.json-have-no-secret"; fi
chk archive-keeps-the-non-secret-text "$AR" '秘密テスト'
# an archive written by an older version is masked when the host starts
MH="$R/data-test-mask"; rm -rf "$MH"; mkdir -p "$MH"
printf '%s\n' '{"title":"old","first_prompt":"key sk-ant-api03-OLDOLDOLDOLDOLDOLDOLDOLD99 end"}' '{"title":"clean"}' > "$MH/archive.jsonl"
echo "{\"default_cwd\":\"$R\"}" > "$MH/config.json"
HACHIWARE_HOME="$MH" HACHIWARE_PIPE=hachiware-test-mask "$T/hachiware-host.exe" 2> "$MH/host.log" & MHP=$!; sleep 1.2
HACHIWARE_PIPE=hachiware-test-mask "$C" req '{"cmd":"shutdown"}' >/dev/null; sleep 0.5; kill $MHP 2>/dev/null
if grep -aq 'OLDOLD' "$MH/archive.jsonl"; then echo "FAIL old-archive-not-masked"; fail=1; else echo "PASS old-archive-masked-at-host-start"; fi
chk old-archive-other-lines-kept "$(cat "$MH/archive.jsonl")" '"title":"clean"'
rm -rf "$MH"
# --- prod15 (3.14): the conversation summary of a session, made by the LOCAL model. The request answers at once; the text arrives as an event.
"$T/fake-llm.exe" 18089 & LP2=$!; sleep 0.5
$C watch 4 '"ev":"summary"' > data-test/summary-ev.txt & SW=$!; sleep 0.4
chk summary-request-returns-at-once "$($C req '{"cmd":"summary","sid":1}')" '"ok":true'
wait $SW; chk summary-event-from-local-model "$(cat data-test/summary-ev.txt)" 'テスト用ローカル要約'
chk summary-cached-for-same-history "$($C req '{"cmd":"summary","sid":1}')" '"summary":"テスト用ローカル要約'
chk summary-empty-session-is-empty-not-error "$($C req "{\"cmd\":\"summary\",\"sid\":$PE}" | head -c 300)" '"ok":true'
kill $LP2 2>/dev/null; sleep 0.5
# the model does not answer (nothing listening): still ok:true, NO summary event, only a line in host.log
$C watch 3 '"ev":"summary"' > data-test/summary-ev2.txt & SW=$!; sleep 0.4
chk summary-model-down-is-not-an-error "$($C req "{\"cmd\":\"summary\",\"sid\":$S2}")" '"ok":true'
wait $SW; if grep -aq '"ev":"summary"' data-test/summary-ev2.txt; then echo "FAIL summary-model-down-emits-nothing :: $(cat data-test/summary-ev2.txt)"; fail=1; else echo "PASS summary-model-down-emits-nothing"; fi
# --- prod15 (3.18): command templates (own file, cmd_templates.json; the 3.7 launch templates in config.json are untouched)
chk tpl-save "$($C req '{"cmd":"tpl_save","name":"gc","body":"git commit -m \"{{msg}}\" # {{now}} {{branch=main}}"}')" '"ok":true'
chk tpl-list-has-fields "$($C req '{"cmd":"tpl_list"}')" '"fields":\[{"default":null,"name":"msg"},{"default":"main","name":"branch"}\]'
E1=$($C req '{"cmd":"tpl_expand","name":"gc","args":"msg=\"fix a bug\""}')
chk tpl-expand-named-and-default "$E1" 'git commit -m \\"fix a bug\\" # 20[0-9][0-9]-[0-9][0-9]-[0-9][0-9] [0-9:]* main'
chk tpl-expand-bare-words-fill-in-order "$($C req '{"cmd":"tpl_expand","name":"gc","args":"初回 dev"}')" 'git commit -m \\"初回\\" # .* dev'
chk tpl-unfilled-field-stays-visible "$($C req '{"cmd":"tpl_expand","name":"gc"}')" '\\"{{msg}}\\"'
chk tpl-unknown-is-error "$($C req '{"cmd":"tpl_expand","name":"nope"}')" '"ok":false'
chk tpl-bad-name-is-error "$($C req '{"cmd":"tpl_save","name":"a b","body":"x"}')" '"ok":false'
chk tpl-file-is-separate "$(cat data-test/cmd_templates.json)" '"name": "gc"'
chk tpl-launch-templates-untouched "$($C req '{"cmd":"config_get"}')" '"name":"fake-edit"'
chk tpl-delete "$($C req '{"cmd":"tpl_del","name":"gc"}')" '"ok":true'
chk tpl-deleted-gone "$($C req '{"cmd":"tpl_list"}')" '"templates":\[\]'
# --- prod19: scene preset storage (written only on a switch, never at startup), two-window split + context mapping, caps learned from a limit stop
if grep -q '"scene"' data-test/config.json; then echo "FAIL scene-absent-until-the-user-switches :: config.json already has a scene key"; fail=1; else echo "PASS scene-absent-until-the-user-switches"; fi
chk scene-config-set-focus "$($C req '{"cmd":"config_set","scene":"focus"}')" '"scene":"focus"'
chk scene-config-get "$($C req '{"cmd":"config_get"}')" '"scene":"focus"'
chk scene-invalid-refused "$($C req '{"cmd":"config_set","scene":"disco"}')" 'invalid scene'
chk scene-invalid-not-stored "$($C req '{"cmd":"config_get"}')" '"scene":"focus"'
LS=$($C req '{"cmd":"new","name":"limit","template":"fake"}' | sed 's/.*"sid":\([0-9]*\).*/\1/'); $C req "{\"cmd\":\"send\",\"sid\":$LS,\"text\":\"limitstop\"}" >/dev/null; sleep 1.5
U2=$($C req '{"cmd":"usage"}')
chk usage-split-main-sub "$U2" '"split":{"w5":{"main":11110,"sub":0},"w7":{"main":16665,"sub":0}}'
chk usage-context-keyed-by-host-session "$U2" '"ctx":{"1":{"max":1000000,"model":"claude-sonnet-5-5","models":\[{"main":0,"model":"claude-haiku-5-5","sub":3333}'
chk usage-context-newest-main-reply "$U2" '"tokens":90200'
if [ -f data-test/usage-caps.json ] && grep -q '"w5":11110' data-test/usage-caps.json; then echo "PASS limit-stop-records-window-totals-in-data-dir"; else echo "FAIL limit-stop-records-window-totals-in-data-dir :: $(cat data-test/usage-caps.json 2>&1)"; fail=1; fi
chk forecast-uses-the-learned-cap "$U2" '"f5":{"cap":11110'
# --- prod20: model / effort (explicit pick > template args > config default), settings keys, config safety
has(){ local sid=$1 line; shift; line=$($C req '{"cmd":"list"}' | tr '{' '\n' | grep -a "\"id\":$sid,"); for q in "$@"; do echo "$line" | grep -q -- "$q" || { echo 0; return; }; done; echo 1; } # JSON keys come back sorted, so each field is matched on its own
SM=$($C req '{"cmd":"new","template":"fake"}' | sid_of)
chk model-template-args-used "$(has $SM '"model":"sonnet"' '"effort":""' '"run_model":"sonnet"')" '^1$'
$C req '{"cmd":"config_set","model":"haiku","effort":"low"}' >/dev/null
SD=$($C req '{"cmd":"new","template":"fake"}' | sid_of)
chk effort-config-default-applies "$(has $SD '"effort":"low"' '"run_effort":"low"')" '^1$'
chk model-template-beats-config-default "$(has $SD '"model":"sonnet"' '"run_model":"sonnet"')" '^1$'
SX=$($C req '{"cmd":"new","template":"fake","model":"opus","effort":"high"}' | sid_of)
chk model-explicit-beats-template "$(has $SX '"model":"opus"' '"effort":"high"' '"run_model":"opus"' '"run_effort":"high"')" '^1$'
chk model-passed-to-claude "$($C watch 1 | grep -a "\"sid\":$SX" | grep -ac '"model":"opus"')" '^[1-9]'
chk model-invalid-rejected "$($C req '{"cmd":"new","template":"fake","model":"gpt-9"}')" '"ok":false'
chk effort-invalid-rejected "$($C req '{"cmd":"session_set","sid":1,"effort":"extreme"}')" '"ok":false'
chk effort-max-accepted-prod130 "$($C req '{"cmd":"session_set","sid":1,"effort":"max"}')" '"ok":true'
chk effort-xhigh-accepted-prod130 "$($C req '{"cmd":"session_set","sid":1,"effort":"xhigh"}')" '"ok":true'
$C req "{\"cmd\":\"session_set\",\"sid\":$SX,\"model\":\"haiku\"}" >/dev/null
chk session-set-pending-until-restart "$(has $SX '"model":"haiku"' '"effort":"high"' '"run_model":"opus"')" '^1$'
# prod27: permission mode + working folder picks (same pending-until-restart rule; bypassPermissions is never settable over the pipe)
chk p27-perm-bypass-rejected "$($C req "{\"cmd\":\"session_set\",\"sid\":$SX,\"perm_mode\":\"bypassPermissions\"}")" '"ok":false'
chk p27-cwd-missing-rejected "$($C req "{\"cmd\":\"session_set\",\"sid\":$SX,\"cwd\":\"$R/no-such-dir\"}")" '"ok":false'
$C req "{\"cmd\":\"session_set\",\"sid\":$SX,\"perm_mode\":\"acceptEdits\",\"cwd\":\"$R/src\"}" >/dev/null
PL=$($C req '{"cmd":"list"}' | tr '{' '
' | grep -a "\"id\":$SX,")
chk p27-perm-pick-kept "$PL" '"perm_mode":"acceptEdits"'; chk p27-perm-pending-for-live "$PL" '"run_perm":"default"'
chk p27-cwd-pick-kept "$PL" 'src"'; chk p27-cwd-pending-for-live "$PL" '"run_cwd":"[^"]*'"$(basename "$R")"'"'
chk p27-model-unchanged-by-perm-pick "$PL" '"model":"haiku"'
$C req '{"cmd":"config_set","model":"sonnet","effort":"medium"}' >/dev/null
# settings screen keys: loopback-only LLM url, folder must exist, unknown keys survive, nothing is written unless asked
chk settings-llm-url-loopback-only "$($C req '{"cmd":"config_set","title_llm_url":"http://192.168.1.5:8080"}')" '"ok":false'
chk settings-llm-url-saved "$($C req '{"cmd":"config_set","title_llm_url":"http://127.0.0.1:18089"}')" '"url":"http://127.0.0.1:18089"'
chk settings-cwd-must-exist "$($C req '{"cmd":"config_set","default_cwd":"C:/no/such/dir-prod20"}')" '"ok":false'
chk settings-keeps-templates "$($C req '{"cmd":"config_get"}')" '"name":"fake"'
chk theme-config-set "$($C req '{"cmd":"config_set","theme":"classic"}')" '"theme":"classic"'
chk theme-config-get "$($C req '{"cmd":"config_get"}')" '"theme":"classic"'
# --- prod22: who writes titles / summaries. Default (key absent) = Claude via a short `claude -p` call (stubbed here by fake-claude's print mode); "local" = the loopback model.
GH=$R/data-test-gen; GP=hachiware-test-gen; rm -rf "$GH"; mkdir -p "$GH/work"
echo "{\"default_cwd\":\"$R\",\"summary_claude_cmd\":\"$T/fake-claude.exe\",\"title_llm\":{\"url\":\"http://127.0.0.1:18089\",\"model\":\"\"},\"templates\":[{\"name\":\"fake\",\"command\":\"$T/fake-claude.exe\",\"args\":[]}]}" > "$GH/config.json"
HACHIWARE_HOME="$GH" HACHIWARE_PIPE=$GP "$T/hachiware-host.exe" 2> "$GH/host.log" & GHP=$!; sleep 1.2
G(){ HACHIWARE_PIPE=$GP "$C" "$@"; }
"$T/fake-llm.exe" 18089 & LP3=$!; sleep 0.5   # the local model is UP the whole time: the default source must still be Claude
chk gen-default-source-is-claude "$(G req '{"cmd":"config_get"}')" '"templates"'
G req '{"cmd":"new","template":"fake"}' >/dev/null
G req '{"cmd":"send","sid":1,"text":"READMEに追記して sk-ant-api03-ABCDEFGHIJKLMNOPQRSTUVWXYZ0123"}' >/dev/null; sleep 1.5
chk gen-title-from-claude-not-local "$(G req '{"cmd":"list"}')" 'テスト用Claudeタイトル'
G watch 4 '"ev":"summary"' > "$GH/sum1.txt" & GW=$!; sleep 0.4
G req '{"cmd":"summary","sid":1}' >/dev/null; wait $GW
chk gen-summary-from-claude-light-call-and-masked "$(cat "$GH/sum1.txt")" 'テスト用Claude要約\[軽い呼び方・秘密なし\]'
chk gen-claude-source-config-rejects-junk "$(G req '{"cmd":"config_set","summary_source":"gpt"}')" '"ok":false'
chk gen-switch-to-local-saves "$(G req '{"cmd":"config_set","summary_source":"local"}')" '"summary_source":"local"'
G req '{"cmd":"new","template":"fake"}' >/dev/null
G req '{"cmd":"send","sid":2,"text":"別の相談"}' >/dev/null; sleep 1.5
chk gen-local-title-unchanged "$(G req '{"cmd":"list"}')" 'テスト用ローカルタイトル'
G watch 4 '"ev":"summary"' > "$GH/sum2.txt" & GW=$!; sleep 0.4
G req '{"cmd":"summary","sid":2}' >/dev/null; wait $GW
chk gen-local-summary-unchanged "$(cat "$GH/sum2.txt")" 'テスト用ローカル要約'
# the chosen source does not answer: nothing is shown and the OTHER source is NOT used (local model is up, Claude command is missing)
# prod80: 音声モデルの設定は light / high だけを保存し、ほかは拒否する。保存しても他の設定キーは触らない
chk p80-voice-model-high-saves "$(G req '{"cmd":"config_set","voice_model":"high"}')" '"voice_model":"high"'
chk p80-voice-model-keeps-other-keys "$(G req '{"cmd":"config_get"}')" '"summary_source":"local"'
chk p80-voice-model-rejects-junk "$(G req '{"cmd":"config_set","voice_model":"medium"}')" 'invalid voice_model: medium'
chk p80-voice-model-light-saves "$(G req '{"cmd":"config_set","voice_model":"light"}')" '"voice_model":"light"'
G req '{"cmd":"config_set","summary_source":"claude"}' >/dev/null
G req "{\"cmd\":\"shutdown\"}" >/dev/null; sleep 0.8; kill $GHP 2>/dev/null
sed -i 's|"summary_claude_cmd": *"[^"]*"|"summary_claude_cmd":"hachiware-no-such-claude.exe"|' "$GH/config.json"; grep -q no-such-claude "$GH/config.json" || echo "FAIL gen-test-setup-config-edit"
HACHIWARE_HOME="$GH" HACHIWARE_PIPE=$GP "$T/hachiware-host.exe" 2> "$GH/host2.log" & GHP=$!; sleep 1.5
NS=$(G req '{"cmd":"new","template":"fake"}' | grep -ao '"sid":[0-9]*' | head -1 | cut -d: -f2)
G req "{\"cmd\":\"send\",\"sid\":$NS,\"text\":\"もう一つ\"}" >/dev/null; sleep 1.5
G watch 3 '"ev":"summary"' > "$GH/sum3.txt" & GW=$!; sleep 0.4
chk gen-claude-down-is-not-an-error "$(G req "{\"cmd\":\"summary\",\"sid\":$NS}" | head -c 200)" '"ok":true'
wait $GW; if grep -aq '"ev":"summary"' "$GH/sum3.txt"; then echo "FAIL gen-claude-down-emits-nothing-and-never-falls-back :: $(cat "$GH/sum3.txt")"; fail=1; else echo "PASS gen-claude-down-emits-nothing-and-never-falls-back"; fi
G req '{"cmd":"shutdown"}' >/dev/null; sleep 0.5; kill $GHP $LP3 2>/dev/null; cp "$GH/sum3.txt" data-test/gen-sum3.txt 2>/dev/null; rm -rf "$GH"
$C req '{"cmd":"shutdown"}' >/dev/null; sleep 0.5; kill $HP 2>/dev/null
echo "host log:"; cat data-test/host.log; exit $fail
