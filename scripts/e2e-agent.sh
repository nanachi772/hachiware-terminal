#!/bin/bash
# prod119: host-level E2E for the CLI-agent adapter with the REAL opencode (needs network + the free provider).
# Claude Code path (fake-claude) is checked in the same run so the two agents are proven side by side.
cd "$(dirname "$0")/.." || exit 1
R=$(pwd -W); . "$R/scripts/e2e-bin.sh"; use_bins
export HACHIWARE_CTL_FULL=1 HACHIWARE_HOME="$R/data-test-agent" HACHIWARE_PIPE=hachiware-test-agent
# the work folder is outside any git repo: inside one, OpenCode resolves file tools against the repo root, not the session folder
W="$(cd "${TMPDIR:-/tmp}" && pwd -W)/hachiware-e2e-agent-work"; rm -rf data-test-agent "$W"; mkdir -p data-test-agent "$W"
echo "secret-token-from-file" > "$W/memo.txt"
cat > data-test-agent/config.json <<JSON
{"workers":{"enabled":["claude","opencode","codex","antigravity"],"models":{"opencode":"opencode/deepseek-v4.1-flash-free"}},"default_cwd":"$W","summary_source":"local","title_llm":{"url":"http://127.0.0.1:18089","model":""},"templates":[{"name":"fake","command":"$T/fake-claude.exe","args":[]}]}
JSON
C="$T/hachiware-ctl.exe"; fail=0
chk(){ if echo "$2" | grep -aq -- "$3"; then echo "PASS $1"; else echo "FAIL $1 :: $(echo "$2" | head -c 600)"; fail=1; fi; }
stop_stale "$C"
# the host replays old chat lines on every watch, so completion is read from the session's turn counter, and the text from a dump
turns(){ $C req '{"cmd":"list"}' | grep -ao "\"id\":$1,[^}]*\"turns\":[0-9]*" | grep -ao '"turns":[0-9]*' | cut -d: -f2; }
wait_turns(){ for i in $(seq 1 $3); do [ "$(turns $1)" -ge "$2" ] 2>/dev/null && return 0; sleep 1; done; return 1; }
dump(){ $C watch 2 'NEVER-MATCHES' 2>/dev/null; }
# prod122: 毎回確認 / 編集は自動 now ASK from the screen. pend = open asks of a session; answer_until answers every ask (true = allow, false = deny) until its turn counter reaches N.
pend(){ $C req '{"cmd":"list"}' | grep -ao "\"id\":$1,[^}]*\"pending\":[0-9]*" | grep -ao '"pending":[0-9]*' | cut -d: -f2; }
last_rid(){ dump | grep -a control_request | grep -ao '"request_id":"per_[A-Za-z0-9]*"' | tail -1 | cut -d'"' -f4; }
ASKS=0
snd(){ $C req "$(printf '{"cmd":"send","sid":%s,"text":"%s"}' "$1" "$2")" >/dev/null; }
st_of(){ $C req '{"cmd":"list"}' | grep -ao "\"id\":$1,[^}]*"; } # the session's fields (keys are sorted: pending ... state)
answer_until(){ for i in $(seq 1 150); do [ "$(turns $1)" -ge "$3" ] 2>/dev/null && return 0; if [ "$(pend $1)" -ge 1 ] 2>/dev/null; then local r; r=$(last_rid); $C req "{\"cmd\":\"answer\",\"sid\":$1,\"request_id\":\"$r\",\"allow\":$2,\"input\":{}}" >/dev/null; ASKS=$((ASKS+1)); fi; sleep 1; done; return 1; }
"$T/hachiware-host.exe" 2> data-test-agent/host.log & HP=$!
sleep 1
# 1. Claude Code (fake) still works
S=$($C req '{"cmd":"new","template":"fake","name":"claude-side"}'); chk claude-new "$S" '"sid":1'
$C req '{"cmd":"send","sid":1,"text":"hello"}' >/dev/null; wait_turns 1 1 10; dump > data-test-agent/claude.txt
chk claude-reply "$(cat data-test-agent/claude.txt)" 'こんにちは、OK です'
chk claude-agent-field "$($C req '{"cmd":"list"}')" '"agent":"claude"'
# 2. OpenCode through the adapter: create (agent only, no template), send, read the answer, completion
S=$($C req '{"cmd":"new","agent":"opencode","name":"oc-side"}'); chk opencode-new "$S" '"sid":2'
chk opencode-agent-field "$($C req '{"cmd":"list"}')" '"agent":"opencode"'
$C req '{"cmd":"send","sid":2,"text":"memo.txt を読んで、中身の文字列をそのまま答えて。"}' >/dev/null; answer_until 2 true 1; dump > data-test-agent/oc1.txt
chk opencode-tool-row "$(cat data-test-agent/oc1.txt)" '"type":"tool_use"'
chk opencode-answer "$(cat data-test-agent/oc1.txt)" 'secret-token-from-file'
chk opencode-result-success "$(cat data-test-agent/oc1.txt)" '"is_error":false'
chk opencode-usage-own "$(cat data-test-agent/oc1.txt)" '"agent":"opencode"'
chk opencode-session-id-known "$(cat data-test-agent/oc1.txt)" 'session_id":"ses_'
# 3. second turn continues the same OpenCode session (memory of turn 1)
$C req '{"cmd":"send","sid":2,"text":"さっき読んだファイル名は何でしたか？ファイル名だけ答えて。"}' >/dev/null; answer_until 2 true 2; dump > data-test-agent/oc2.txt
chk opencode-second-turn "$(cat data-test-agent/oc2.txt)" 'memo.txt'
chk opencode-state-waiting "$($C req '{"cmd":"list"}')" '"state":"waiting"'
# 4. end the session, resume it (host id kept, same OpenCode session via --resume), and it still remembers
$C req '{"cmd":"kill","sid":2}' >/dev/null; for i in 1 2 3 4 5 6 7 8 9 10; do $C req '{"cmd":"list"}' | grep -aq '"resumable":true' && break; sleep 1; done
chk opencode-resumable "$($C req '{"cmd":"list"}')" '"resumable":true'
$C req '{"cmd":"resume","sid":2}' >/dev/null; sleep 1
$C req '{"cmd":"send","sid":2,"text":"最初に読んだファイルの中身の文字列を、もう一度そのまま答えて。"}' >/dev/null; answer_until 2 true 3; dump > data-test-agent/oc3.txt
chk opencode-resume-remembers "$(grep -a 'secret-token-from-file' data-test-agent/oc3.txt | grep -ac 'text')" '[2-9]'
# 4b. prod122 permission questions from the screen. 毎回確認 (default): a write ASKS (承認待ち), a deny leaves no file and the turn still ends; an allow runs it.
S=$($C req '{"cmd":"new","agent":"opencode","name":"oc-ask"}'); A=$(echo "$S" | grep -ao '"sid":[0-9]*' | cut -d: -f2); chk ask-new "$S" '"sid":[0-9]'
snd $A 'blocked.txt というファイルを作って、中身は x にして。'
for i in $(seq 1 90); do [ "$(pend $A)" -ge 1 ] 2>/dev/null && break; sleep 1; done
chk ask-waiting-state "$(st_of $A)" '"state":"waiting"'
chk ask-pending-count "$(pend $A)" '^[1-9]'
dump > data-test-agent/ask1.txt; chk ask-control-request "$(cat data-test-agent/ask1.txt)" '"subtype":"can_use_tool"'
E=$R/evidence; mkdir -p "$E"; "$T/hachiware.exe" --png "$E/ui-p122-ask.png" --sid $A >/dev/null 2>&1 # the 承認待ち card on screen
chk ask-tool-name "$(grep -a control_request data-test-agent/ask1.txt)" '"tool_name":"edit"'
answer_until $A false 1; dump > data-test-agent/ask1.txt
[ -e "$W/blocked.txt" ] && { echo "FAIL ask-deny-no-write :: blocked.txt exists"; fail=1; } || echo "PASS ask-deny-no-write"
chk ask-deny-recorded "$(cat data-test-agent/ask1.txt)" '"allow":false[^}]*hachiware_answer'
chk ask-deny-row-failed "$(grep -a 'denied from' data-test-agent/ask1.txt)" '"is_error":true'
chk ask-deny-turn-ended "$(turns $A)" '^[1-9]'; chk ask-deny-state-waiting "$(st_of $A)" '"pending":0'
snd $A 'allowed.txt というファイルを作って、中身は ok にして。'; answer_until $A true 2; dump > data-test-agent/ask2.txt
[ -e "$W/allowed.txt" ] && echo "PASS ask-allow-writes" || { echo "FAIL ask-allow-writes"; fail=1; }
chk ask-allow-recorded "$(cat data-test-agent/ask2.txt)" '"allow":true[^}]*hachiware_answer'
# 編集は自動 (acceptEdits): the write does NOT ask, a shell command does; and the serve's password is not in the model's environment
S=$($C req '{"cmd":"new","agent":"opencode","name":"oc-edit","permission_mode":"acceptEdits"}'); B=$(echo "$S" | grep -ao '"sid":[0-9]*' | cut -d: -f2); chk opencode-new-acceptedits "$S" '"sid":[0-9]'
snd $B 'edited.txt というファイルを作って、中身は y にして。'; answer_until $B false 1
[ -e "$W/edited.txt" ] && echo "PASS acceptEdits-write-no-ask" || { echo "FAIL acceptEdits-write-no-ask"; fail=1; }
snd $B 'シェルコマンド `echo bashmark > bash-ran.txt` を実行して。'
for i in $(seq 1 90); do [ "$(pend $B)" -ge 1 ] 2>/dev/null && break; sleep 1; done
chk acceptEdits-shell-asks "$(pend $B)" '^[1-9]'; [ -e "$W/bash-ran.txt" ] && { echo "FAIL acceptEdits-shell-held-until-answer"; fail=1; } || echo "PASS acceptEdits-shell-held-until-answer"
answer_until $B true 2
[ -e "$W/bash-ran.txt" ] && echo "PASS acceptEdits-shell-runs-after-allow" || { echo "FAIL acceptEdits-shell-runs-after-allow"; fail=1; }
snd $B 'シェルで `set` を実行して、OPENCODE を含む変数名だけ答えて。'; answer_until $B true 3; dump > data-test-agent/ask3.txt
chk env-ran "$(grep -a '"tool_use"' data-test-agent/ask3.txt | grep -a 'set')" 'tool_use'
chk env-no-password-var "$(grep -ac 'SERVER_PASSWORD' data-test-agent/ask3.txt | sed 's/^0$/none/')" '^none$'
chk asks-were-answered "$ASKS" '^[1-9]'
# 5. what the window shows (offscreen UI against this host): the OpenCode session, then the Claude one next to it in the list
E=$R/evidence; mkdir -p "$E"
"$T/hachiware.exe" --png "$E/ui-p119-opencode.png" --sid 2 >/dev/null 2>&1; "$T/hachiware.exe" --png "$E/ui-p119-claude.png" --sid 1 >/dev/null 2>&1
ls -l "$E"/ui-p119-*.png
$C req '{"cmd":"shutdown"}' >/dev/null; sleep 0.5; kill $HP 2>/dev/null
rm -rf "$W"
echo "host log:"; cat data-test-agent/host.log; exit $fail
