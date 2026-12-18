#!/bin/bash
# prod123: an OpenCode session created from the PHONE (remote API, the same calls the phone page makes): the built-in OpenCode is offered
# in /api/choices when config.json has no OpenCode template, /api/create starts it, /api/send gets a real answer back through the phone's
# SSE stream, the session shows in /api/sessions, the four permission modes are forwarded, and 毎回確認 asks the phone (deny), 編集は自動 writes.
# Real opencode (needs network + the free provider). The Claude path is checked in the same run so it is proven unchanged.
cd "$(dirname "$0")/.." || exit 1
R=$(pwd -W); . "$R/scripts/e2e-bin.sh"; use_bins
export HACHIWARE_CTL_FULL=1 HACHIWARE_HOME="$R/data-test-ocr" HACHIWARE_PIPE=hachiware-test-ocr HACHIWARE_REMOTE_BIND=127.0.0.1
export HACHIWARE_TRIGGER_HOME="$R/data-test-ocr/home" HACHIWARE_CLAUDE_DIR="$R/data-test-ocr/claude"
PORT=47663; B=http://127.0.0.1:$PORT
# outside any git repo: inside one, OpenCode resolves file tools against the repo root, not the session folder
W="$(cd "${TMPDIR:-/tmp}" && pwd -W)/hachiware-e2e-ocr-work"; rm -rf data-test-ocr "$W"; mkdir -p data-test-ocr/home "$W"
echo "secret-token-from-file" > "$W/memo.txt"
C="$T/hachiware-ctl.exe"; fail=0
chk(){ if echo "$2" | grep -aq -- "$3"; then echo "PASS $1"; else echo "FAIL $1 :: $(echo "$2" | head -c 700)"; fail=1; fi; }
turns(){ $C req '{"cmd":"list"}' | grep -ao "\"id\":$1,[^}]*\"turns\":[0-9]*" | grep -ao '"turns":[0-9]*' | cut -d: -f2; }
pend(){ $C req '{"cmd":"list"}' | grep -ao "\"id\":$1,[^}]*\"pending\":[0-9]*" | grep -ao '"pending":[0-9]*' | cut -d: -f2; }
wait_turns(){ for i in $(seq 1 $3); do [ "$(turns $1)" -ge "$2" ] 2>/dev/null && return 0; sleep 1; done; return 1; }
cfg(){ cat > "$HACHIWARE_HOME/config.json" <<JSON
{"workers":{"enabled":["claude","opencode","codex","antigravity"],"models":{"opencode":"opencode/deepseek-v4.1-flash-free"}},"default_cwd":"$W","summary_source":"local","title_llm":{"url":"http://127.0.0.1:18089","model":""},"templates":[{"name":"fake","command":"$T/fake-claude.exe","args":[]}$1]}
JSON
}
stop_stale "$C"
unset HACHIWARE_OPENCODE
cfg ''
"$T/hachiware-host.exe" 2> data-test-ocr/host.log & HP=$!; sleep 1.5
$C req "{\"cmd\":\"remote_set\",\"enabled\":true,\"port\":$PORT}" >/dev/null
TOK=$($C pair | grep -o '#p=[0-9a-f]*' | head -1 | cut -c4-)
PR=$(curl -s --max-time 5 -X POST -H 'X-HW: 1' -d "{\"token\":\"$TOK\",\"name\":\"e2e phone\"}" $B/api/pair)
KEY=$(echo "$PR" | sed 's/.*"key":"\([0-9a-f]*\)".*/\1/'); A="Authorization: Bearer $KEY"
api(){ curl -s --max-time 8 -H "$A" -H 'X-HW: 1' "$@"; }
post(){ printf '%s' "$2" > "$R/data-test-ocr/body.json"; api -X POST --data-binary "@$R/data-test-ocr/body.json" "$1"; }
curl -sN --max-time 600 -H "$A" $B/api/events > data-test-ocr/sse.txt & SP=$!
sleep 1

echo "== phase 1: built-in OpenCode offered on the phone, created, answered =="
CH=$(api $B/api/choices)
chk opencode-offered "$CH" '"agent":"opencode","builtin":true'
chk opencode-name "$CH" '"name":"OpenCode"'
chk claude-template-still-offered "$CH" '"name":"fake"'
chk create-from-phone "$(post $B/api/create "{\"template\":\"OpenCode\",\"cwd\":\"$W\",\"name\":\"phone-opencode\",\"text\":\"memo.txt を読んで、中身の文字列をそのまま答えて。\"}")" '"sent":true,"sid":1'
L=$(api $B/api/sessions)
chk list-shows-opencode "$L" '"agent":"opencode"'
chk list-shows-name "$L" '"name":"phone-opencode"'
chk list-default-mode "$L" '"perm_mode":"default"'
wait_turns 1 1 240; chk turn1-done "$(turns 1)" '^1$'
chk sse-tool-row "$(cat data-test-ocr/sse.txt)" '"type":"tool_use"'
chk sse-answer "$(cat data-test-ocr/sse.txt)" 'secret-token-from-file'
chk sse-result-ok "$(cat data-test-ocr/sse.txt)" '"is_error":false'
chk send-from-phone "$(post $B/api/send '{"sid":1,"text":"さっき読んだファイル名だけ答えて。"}')" '"ok":true'
wait_turns 1 2 240; chk turn2-done "$(turns 1)" '^2$'
chk sse-second-turn "$(cat data-test-ocr/sse.txt)" 'memo.txt'

echo "== phase 2: the four permission modes are forwarded from the phone =="
for m in default acceptEdits plan bypassPermissions; do
  chk create-$m "$(post $B/api/create "{\"template\":\"OpenCode\",\"permission_mode\":\"$m\",\"name\":\"mode-$m\"}")" '"ok":true,"sid":'
done
L=$(api $B/api/sessions)
chk mode-default "$L" '"run_perm":"default"'
chk mode-acceptEdits "$L" '"run_perm":"acceptEdits"'
chk mode-plan "$L" '"run_perm":"plan"'
chk mode-bypass "$L" '"run_perm":"bypassPermissions"'

echo "== phase 3: 毎回確認 asks the phone (deny writes nothing); 編集は自動 writes without asking =="
N0=$(wc -l < data-test-ocr/sse.txt)
chk ask-send "$(post $B/api/send '{"sid":1,"text":"blocked.txt というファイルを作って、中身は x にして。"}')" '"ok":true'
ASK=""
for i in $(seq 1 300); do ASK=$(tail -n +$((N0 + 1)) data-test-ocr/sse.txt | grep -a 'can_use_tool' | grep -a '"sid":1' | tail -1); [ -n "$ASK" ] && break; sleep 1; done
chk ask-on-phone "$ASK" 'can_use_tool'
chk ask-tool-edit "$ASK" '"tool_name":"edit"'
RID=$(echo "$ASK" | grep -ao '"request_id":"[^"]*"' | tail -1 | cut -d'"' -f4)
chk ask-answer-from-phone "$(post $B/api/answer "{\"sid\":1,\"request_id\":\"$RID\",\"allow\":false}")" '"ok":true'
wait_turns 1 3 300
[ -e "$W/blocked.txt" ] && { echo "FAIL deny-writes-nothing :: blocked.txt exists"; fail=1; } || echo "PASS deny-writes-nothing"
for i in $(seq 1 20); do grep -aq '"allow":false' data-test-ocr/sse.txt && break; sleep 1; done
chk deny-recorded "$(cat data-test-ocr/sse.txt)" '"allow":false'
# 編集は自動: its own session, so the id comes from the create response
AE=$(post $B/api/create "{\"template\":\"OpenCode\",\"permission_mode\":\"acceptEdits\",\"name\":\"edit-test\"}")
AS=$(echo "$AE" | grep -o '"sid":[0-9]*' | cut -d: -f2)
chk acceptEdits-create "$AE" '"sid":'
chk acceptEdits-send "$(post $B/api/send "{\"sid\":$AS,\"text\":\"edited.txt というファイルを作って、中身は y にして。\"}")" '"ok":true'
wait_turns $AS 1 300
[ -e "$W/edited.txt" ] && echo "PASS acceptEdits-writes-without-ask" || { echo "FAIL acceptEdits-writes-without-ask"; fail=1; }
chk acceptEdits-no-ask "$(pend $AS)" '^0$'

echo "== phase 4: the existing remote restrictions still hold =="
chk bad-perm-mode-refused "$(post $B/api/create '{"template":"OpenCode","permission_mode":"bogus"}')" 'bad permission_mode'
chk unknown-template-refused "$(post $B/api/create '{"template":"nope"}')" 'template not offered'
chk wrong-folder-refused "$(post $B/api/create '{"template":"OpenCode","cwd":".."}')" 'folder not offered'
chk unauth-refused "$(curl -s -o /dev/null -w '%{http_code}' --max-time 5 -X POST -H 'X-HW: 1' -d '{"template":"OpenCode"}' $B/api/create)" '^401$'

kill $SP 2>/dev/null; wait $SP 2>/dev/null
$C req '{"cmd":"shutdown"}' >/dev/null; sleep 1; kill $HP 2>/dev/null
cp data-test-ocr/sse.txt data-test-ocr/sse-final.txt 2>/dev/null
rm -rf "$W"
echo "host log:"; head -c 1500 data-test-ocr/host.log
exit $fail
