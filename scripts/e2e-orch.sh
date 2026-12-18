#!/bin/bash
# prod120: E2E for the orchestrator (司令塔). The orchestrator is the fake Claude (it ends a turn with a delegation block when told to);
# the workers are the REAL opencode (needs network + the free provider) except the failure / timeout phases, which break opencode on purpose.
# prod138: the real-opencode phases pin the model on purpose. Unpinned, this PC's opencode serve picks big-pickle (not the TUI's recent model), which sometimes runs `ls` through the shell and then waits for an approval this script does not give.
cd "$(dirname "$0")/.." || exit 1
R=$(pwd -W); . "$R/scripts/e2e-bin.sh"; use_bins
export HACHIWARE_CTL_FULL=1 HACHIWARE_PIPE=hachiware-test-orch
W="$(cd "${TMPDIR:-/tmp}" && pwd -W)/hachiware-e2e-orch-work"; rm -rf data-test-orch "$W"; mkdir -p data-test-orch "$W"
echo "secret-token-from-file" > "$W/memo.txt"; echo "second-token-xyz" > "$W/other.txt"
C="$T/hachiware-ctl.exe"; fail=0
chk(){ if echo "$2" | grep -aq -- "$3"; then echo "PASS $1"; else echo "FAIL $1 :: $(echo "$2" | head -c 700)"; fail=1; fi; }
nchk(){ if echo "$2" | grep -aq -- "$3"; then echo "FAIL $1 :: unexpected '$3'"; fail=1; else echo "PASS $1"; fi; }
cfg(){ cat > "$1/config.json" <<JSON
{"workers":{"enabled":["claude","opencode","codex","antigravity"],"models":{"opencode":"opencode/deepseek-v4.1-flash-free"}},"default_cwd":"$W","summary_source":"local","title_llm":{"url":"http://127.0.0.1:18089","model":""},"templates":[{"name":"fake","command":"$T/fake-claude.exe","args":[]},{"name":"orch-fake","command":"$T/fake-claude.exe","orchestrate":true,"args":[]}]}
JSON
}
turns(){ $C req '{"cmd":"list"}' | grep -ao "\"id\":$1,[^}]*\"turns\":[0-9]*" | grep -ao '"turns":[0-9]*' | cut -d: -f2; }
wait_turns(){ for i in $(seq 1 $3); do [ "$(turns $1)" -ge "$2" ] 2>/dev/null && return 0; sleep 1; done; return 1; }
dump(){ $C watch 2 'NEVER-MATCHES' 2>/dev/null | grep -aE "\"sid\":$1[,}]"; }
stop_stale "$C"
start(){ export HACHIWARE_HOME="$R/data-test-orch/$1"; mkdir -p "$HACHIWARE_HOME"; cfg "$HACHIWARE_HOME"; "$T/hachiware-host.exe" 2> "$R/data-test-orch/$1.log" & HP=$!; sleep 1; }
stop(){ $C req '{"cmd":"shutdown"}' >/dev/null; sleep 1; kill $HP 2>/dev/null; }

echo "== phase 1: real opencode, two tasks in one round =="
unset HACHIWARE_OPENCODE; start p1
S=$($C req '{"cmd":"new","agent":"orchestrator","name":"司令塔"}'); chk orch-new "$S" '"sid":1'
chk orch-flag "$($C req '{"cmd":"list"}')" '"orch":true'
J='[{"agent":"opencode","title":"メモ読み","prompt":"memo.txt を読んで、中身の文字列をそのまま答えて。"},{"agent":"opencode","title":"別ファイル","prompt":"other.txt を読んで、中身の文字列をそのまま答えて。"}]'
$C req "{\"cmd\":\"send\",\"sid\":1,\"text\":\"delegate:${J//\"/\\\"}\"}" >/dev/null
wait_turns 1 2 180; dump 1 > data-test-orch/p1-parent.txt; L=$($C req '{"cmd":"list"}')
chk workers-created "$L" '"parent":1'
chk worker-count "$(echo "$L" | grep -ao '"parent":1' | wc -l)" '^2$'
chk parent-got-results "$(cat data-test-orch/p1-parent.txt)" '委譲の結果'
chk result-1 "$(cat data-test-orch/p1-parent.txt)" 'secret-token-from-file'
chk result-2 "$(cat data-test-orch/p1-parent.txt)" 'second-token-xyz'
chk orch-lines "$(cat data-test-orch/p1-parent.txt)" 'hachiware_orch'
chk parent-turns-2 "$(turns 1)" '^2$'
E=$R/evidence; mkdir -p "$E"; "$T/hachiware.exe" --png "$E/ui-p120-orch.png" --sid 1 >/dev/null 2>&1; "$T/hachiware.exe" --png "$E/ui-p120-worker.png" --sid 2 >/dev/null 2>&1
# a malformed block comes back to Claude as a reason, never silently
$C req '{"cmd":"send","sid":1,"text":"delegate:this is not json"}' >/dev/null; wait_turns 1 4 30; dump 1 > data-test-orch/p1-bad.txt
chk bad-block-reported "$(cat data-test-orch/p1-bad.txt)" '委譲できませんでした'
# a plain Claude session never delegates (its block is just text)
S=$($C req '{"cmd":"new","template":"fake","name":"plain"}'); PS=$(echo "$S" | grep -ao '[0-9]*' | tail -1)
$C req "{\"cmd\":\"send\",\"sid\":$PS,\"text\":\"delegate:${J//\"/\\\"}\"}" >/dev/null; wait_turns $PS 1 10; sleep 2
nchk plain-claude-no-delegation "$($C req '{"cmd":"list"}' | grep -ao "\"parent\":$PS")" "parent"
chk plain-claude-works "$(turns $PS)" '^1$'
stop

echo "== phase 2: opencode missing -> the failure reaches Claude =="
export HACHIWARE_OPENCODE=opencode-does-not-exist; start p2
$C req '{"cmd":"new","agent":"orchestrator","name":"司令塔"}' >/dev/null
$C req "{\"cmd\":\"send\",\"sid\":1,\"text\":\"delegate:${J//\"/\\\"}\"}" >/dev/null
wait_turns 1 2 40; dump 1 > data-test-orch/p2.txt
chk failure-reaches-claude "$(cat data-test-orch/p2.txt)" '失敗'
chk failure-reason "$(cat data-test-orch/p2.txt)" '理由:'
chk parent-answered-after-failure "$(turns 1)" '^2$'
stop

SL='[{"agent":"opencode","title":"slow","prompt":"x"}]'
echo "== phase 3: a worker that never answers is stopped by the time limit =="
printf '@echo off\r\nping -n 40 127.0.0.1 >nul\r\n' > "$R/data-test-orch/slow.cmd"
export HACHIWARE_OPENCODE="$R/data-test-orch/slow.cmd" HACHIWARE_ORCH_TIMEOUT=4; start p3
$C req '{"cmd":"new","agent":"orchestrator","name":"司令塔"}' >/dev/null
$C req "{\"cmd\":\"send\",\"sid\":1,\"text\":\"delegate:${SL//\"/\\\"}\"}" >/dev/null
wait_turns 1 2 30; dump 1 > data-test-orch/p3.txt
chk timeout-reported "$(cat data-test-orch/p3.txt)" '時間切れ'
stop; unset HACHIWARE_OPENCODE HACHIWARE_ORCH_TIMEOUT
echo "== phase 4 (prod125): the 4th delegation of one instruction is not run, the card says so; a new instruction starts a fresh count =="
export HACHIWARE_OPENCODE=opencode-does-not-exist; start p4
$C req '{"cmd":"new","agent":"orchestrator","name":"司令塔"}' >/dev/null
$C req "{\"cmd\":\"send\",\"sid\":1,\"text\":\"delegateloop:${SL//\"/\\\"}\"}" >/dev/null
wait_turns 1 4 40; sleep 2
L=$($C req '{"cmd":"list"}')
chk limit-3-workers-only "$(echo "$L" | grep -ao '"parent":1' | wc -l)" '^3$'
chk limit-4-turns "$(turns 1)" '^4$'
chk limit-card-note "$L" '委譲は1回の指示につき3回まで'
chk limit-parent-idle "$L" '"id":1,[^}]*"state":"waiting"'
"$T/hachiware.exe" --png "$E/ui-p125-limit.png" --sid 1 >/dev/null 2>&1
dump 1 > data-test-orch/p4.txt
chk limit-3-result-messages "$(grep -ao '委譲の結果' data-test-orch/p4.txt | wc -l)" '^[3-9]$'
# a new instruction resets the budget: one more full set of rounds runs
$C req "{\"cmd\":\"send\",\"sid\":1,\"text\":\"delegateloop:${SL//\"/\\\"}\"}" >/dev/null
wait_turns 1 8 40; sleep 2
chk limit-resets-on-new-instruction "$($C req '{"cmd":"list"}' | grep -ao '"parent":1' | wc -l)" '^6$'
# the plain (non-dot) look's header door (--flat paints it; every shipped theme is dot): drawn, clear of the label and its neighbours, and it makes a 司令塔
"$T/hachiware.exe" --png "$E/ui-p125-flat-theme.png" --flat --dump-hits 2>/dev/null > data-test-orch/p4-hits.txt
chk flat-door-hit "$(cat data-test-orch/p4-hits.txt)" 'hit 196 44 228 68 new_orch'
chk flat-cli-door-moved-clear "$(cat data-test-orch/p4-hits.txt)" 'hit 124 44 156 68 agent_menu'
chk flat-click-makes-orch "$("$T/hachiware.exe" --png "$E/ui-p125-flat-after-click.png" --flat --click 212,56 2>/dev/null)" 'click (212,56) -> new_orch'
chk flat-orch-session-exists "$($C req '{"cmd":"list"}' | grep -ao '"id":[0-9]*,[^}]*"orch":true' | wc -l)" '^[2-9]$'
stop; unset HACHIWARE_OPENCODE

echo "== phase 5 (prod129): the orchestrator picks the worker per task - omitted agent = the first defined worker (claude), claude = a Claude worker (fake Claude here: no Pro quota used) =="
export HACHIWARE_OPENCODE=opencode-does-not-exist; start p5
$C req '{"cmd":"new","agent":"orchestrator","name":"司令塔"}' >/dev/null
MX='[{"title":"既定","prompt":"x"},{"agent":"claude","title":"難所","prompt":"y"},{"agent":"gpt","title":"x","prompt":"z"}]'
$C req "{\"cmd\":\"send\",\"sid\":1,\"text\":\"delegate:${MX//\"/\\\"}\"}" >/dev/null
wait_turns 1 2 30; dump 1 > data-test-orch/p5-bad.txt
chk unknown-agent-reported "$(cat data-test-orch/p5-bad.txt)" '定義されていません'
MX='[{"title":"既定","prompt":"x"},{"agent":"claude","title":"難所","prompt":"y"}]'
$C req "{\"cmd\":\"send\",\"sid\":1,\"text\":\"delegate:${MX//\"/\\\"}\"}" >/dev/null
wait_turns 1 4 40; sleep 1; dump 1 > data-test-orch/p5.txt
chk omitted-agent-is-first-defined-claude "$(cat data-test-orch/p5.txt)" '既定（claude・成功）' # prod138: omitted = the first DEFINED worker, no longer a hard-wired opencode
chk claude-worker-ran "$(cat data-test-orch/p5.txt)" '難所（claude・成功）'
chk claude-worker-started "$($C req '{"cmd":"list"}' | grep -ao '"parent":1' | wc -l)" '^2$'
stop; unset HACHIWARE_OPENCODE

rm -rf "$W"
for f in data-test-orch/p*.log; do echo "host log $f:"; head -c 1500 "$f"; done
exit $fail
