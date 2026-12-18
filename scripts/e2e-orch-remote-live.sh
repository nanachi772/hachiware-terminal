#!/bin/bash
# prod121 live: REAL Claude Code as the builtin 司令塔 created through the phone API (/api/create with a first message), REAL opencode workers.
# Uses some Claude quota (default model, 2 short turns). Not part of e2e-all.
cd "$(dirname "$0")/.." || exit 1
R=$(pwd -W); . "$R/scripts/e2e-bin.sh"; use_bins
export HACHIWARE_CTL_FULL=1 HACHIWARE_HOME="$R/data-test-orchl" HACHIWARE_PIPE=hachiware-test-orchl HACHIWARE_REMOTE_BIND=127.0.0.1
export HACHIWARE_TRIGGER_HOME="$R/data-test-orchl/home" HACHIWARE_CLAUDE_DIR="$R/data-test-orchl/claude"
PORT=47662; B=http://127.0.0.1:$PORT
W="$(cd "${TMPDIR:-/tmp}" && pwd -W)/hachiware-e2e-orchl-work"; rm -rf data-test-orchl "$W"; mkdir -p data-test-orchl/claude/projects data-test-orchl/home "$W"
echo "secret-token-from-file" > "$W/memo.txt"; echo "second-token-xyz" > "$W/other.txt"
cat > data-test-orchl/config.json <<JSON
{"workers":{"enabled":["claude","opencode","codex","antigravity"],"models":{"opencode":"opencode/deepseek-v4.1-flash-free"}},"default_cwd":"$W","default_permission_mode":"acceptEdits","summary_source":"local","title_llm":{"url":"http://127.0.0.1:18089","model":""},"templates":[{"name":"plain","command":"claude","args":["--model","haiku"]}]}
JSON
C="$T/hachiware-ctl.exe"; fail=0
chk(){ if echo "$2" | grep -aq -- "$3"; then echo "PASS $1"; else echo "FAIL $1 :: $(echo "$2" | head -c 600)"; fail=1; fi; }
stop_stale "$C"; unset HACHIWARE_OPENCODE
"$T/hachiware-host.exe" 2> data-test-orchl/host.log & HP=$!; sleep 1.5
$C req "{\"cmd\":\"remote_set\",\"enabled\":true,\"port\":$PORT}" >/dev/null
TOK=$($C pair | grep -o '#p=[0-9a-f]*' | head -1 | cut -c4-); PR=$(curl -s --max-time 5 -X POST -H 'X-HW: 1' -d "{\"token\":\"$TOK\",\"name\":\"e2e phone\"}" $B/api/pair)
KEY=$(echo "$PR" | sed 's/.*"key":"\([0-9a-f]*\)".*/\1/'); A="Authorization: Bearer $KEY"
api(){ curl -s --max-time 8 -H "$A" -H 'X-HW: 1' "$@"; }
chk builtin-offered "$(api $B/api/choices)" '"name":"司令塔","orch":true'
printf '%s' "{\"template\":\"司令塔\",\"name\":\"phone live\",\"text\":\"Automated test, no knowledge log needed. memo.txt と other.txt を、別々のワーカー（OpenCode）に読ませて、2つの中身をまとめて報告して。\"}" > data-test-orchl/body.json
CR=$(api -X POST --data-binary "@$R/data-test-orchl/body.json" $B/api/create); chk phone-create "$CR" '"sid":1'; chk first-message-sent "$CR" '"sent":true'
for i in $(seq 1 240); do L=$(api $B/api/sessions); n=$(echo "$L" | grep -ao '"parent":1' | wc -l); [ "$n" -ge 2 ] && break; sleep 1; done
chk workers-in-phone-list "$L" '"name":"↳ '
chk worker-count "$n" '^[2-9]'
for i in $(seq 1 240); do $C req '{"cmd":"list"}' | grep -ao '"id":1,[^}]*"turns":[0-9]*' | grep -aoq '"turns":[2-9]' && break; sleep 1; done
$C watch 2 'NEVER' 2>/dev/null | grep -aE '"sid":1[,}]' > data-test-orchl/parent.txt
chk parent-got-results "$(cat data-test-orchl/parent.txt)" 'hachiware_orch'
chk result-1 "$(cat data-test-orchl/parent.txt)" 'secret-token-from-file'
chk result-2 "$(cat data-test-orchl/parent.txt)" 'second-token-xyz'
echo "$L" > data-test-orchl/phone-sessions.json
E=$R/evidence; "$T/hachiware.exe" --png "$E/ui-p121-live-orch.png" --sid 1 >/dev/null 2>&1
$C req '{"cmd":"shutdown"}' >/dev/null; sleep 1; kill $HP 2>/dev/null
rm -rf "$W"; head -c 800 data-test-orchl/host.log; exit $fail
