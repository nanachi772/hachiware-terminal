#!/bin/bash
# prod123: live proof on the PHONE PAGE (real Chrome at 390 px, real opencode): the new-session form lists OpenCode, the session is created
# from the form, the first message is sent, the real answer comes back in the chat, and the session is in the list. Screenshots in evidence/.
cd "$(dirname "$0")/.." || exit 1
R=$(pwd -W); . "$R/scripts/e2e-bin.sh"; use_bins
export HACHIWARE_CTL_FULL=1 HACHIWARE_HOME="$R/data-test-ocrlive" HACHIWARE_PIPE=hachiware-test-ocrlive HACHIWARE_REMOTE_BIND=127.0.0.1
export HACHIWARE_TRIGGER_HOME="$R/data-test-ocrlive/home" HACHIWARE_CLAUDE_DIR="$R/data-test-ocrlive/claude"
PORT=47665; B=http://127.0.0.1:$PORT
W="$(cd "${TMPDIR:-/tmp}" && pwd -W)/hachiware-e2e-ocrlive-work"; rm -rf data-test-ocrlive "$W"; mkdir -p data-test-ocrlive/home "$W"
echo "secret-token-from-file" > "$W/memo.txt"
C="$T/hachiware-ctl.exe"; fail=0
chk(){ if echo "$2" | grep -aq -- "$3"; then echo "PASS $1"; else echo "FAIL $1 :: $(echo "$2" | head -c 700)"; fail=1; fi; }
cat > "$HACHIWARE_HOME/config.json" <<JSON
{"workers":{"enabled":["claude","opencode","codex","antigravity"],"models":{"opencode":"opencode/deepseek-v4.1-flash-free"}},"default_cwd":"$W","summary_source":"local","title_llm":{"url":"http://127.0.0.1:18089","model":""},"templates":[{"name":"fake","command":"$T/fake-claude.exe","args":[]}]}
JSON
stop_stale "$C"; unset HACHIWARE_OPENCODE
"$T/hachiware-host.exe" 2> data-test-ocrlive/host.log & HP=$!; sleep 1.5
$C req "{\"cmd\":\"remote_set\",\"enabled\":true,\"port\":$PORT}" >/dev/null
TOK=$($C pair | grep -o '#p=[0-9a-f]*' | head -1 | cut -c4-)
PR=$(curl -s --max-time 5 -X POST -H 'X-HW: 1' -d "{\"token\":\"$TOK\",\"name\":\"live phone\"}" $B/api/pair)
KEY=$(echo "$PR" | sed 's/.*"key":"\([0-9a-f]*\)".*/\1/'); A="Authorization: Bearer $KEY"
mkdir -p "$R/evidence"
node scripts/phone-check-123.js "$B" "$KEY" "$R/evidence" 2>&1 | tee data-test-ocrlive/phone.txt
L=$(curl -s --max-time 8 -H "$A" $B/api/sessions)
chk list-shows-opencode "$L" '"agent":"opencode"'
chk list-shows-name "$L" '"name":"phone-live"'
chk session-has-turn "$L" '"turns":1'
chk answer-in-history "$(cat data-test-ocrlive/history/1.jsonl)" 'secret-token-from-file'
grep -aq '"answerSeen":true' data-test-ocrlive/phone.txt && echo "PASS browser-saw-answer" || { echo "FAIL browser-saw-answer"; fail=1; }
$C req '{"cmd":"shutdown"}' >/dev/null; sleep 1; kill $HP 2>/dev/null
rm -rf "$W"
echo "host log:"; head -c 800 data-test-ocrlive/host.log
exit $fail
