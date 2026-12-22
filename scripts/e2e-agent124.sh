#!/bin/bash
# prod124: host-level E2E for the Codex / Antigravity adapters with a test double (src/bin/fake_cli.rs): no network, no sign-in, no cost.
# What it proves: sessions of each agent are created from the agent name alone, a message gets a reply, the permission mode reaches the CLI as
# the sandbox / mode it can enforce, a resumed session keeps its id, a failure shows as an error, and a signed-out agy never gets the prompt.
# What it can NOT prove: that the real CLIs answer (they need a signed-in account) - see e2e-agent124-live.sh and report-prod124.md.
cd "$(dirname "$0")/.." || exit 1
R=$(pwd -W); . "$R/scripts/e2e-bin.sh"; use_bins
export HACHIWARE_CTL_FULL=1 HACHIWARE_HOME="$R/data-test-agent124" HACHIWARE_PIPE=hachiware-test-agent124
export HACHIWARE_CODEX="$T/fake-cli.exe" HACHIWARE_AGY="$T/fake-cli.exe" FAKE_AGY_AUTH_FILE="$R/data-test-agent124/auth-on"
W="$(cd "${TMPDIR:-/tmp}" && pwd -W)/hachiware-e2e-agent124-work"; rm -rf data-test-agent124 "$W"; mkdir -p data-test-agent124 "$W"
cat > data-test-agent124/config.json <<JSON
{"workers":{"enabled":["claude","opencode","codex","antigravity"]},"default_cwd":"$W","summary_source":"local","title_llm":{"url":"http://127.0.0.1:18089","model":""},"templates":[]}
JSON
C="$T/hachiware-ctl.exe"; fail=0
chk(){ if echo "$2" | grep -aq -- "$3"; then echo "PASS $1"; else echo "FAIL $1 :: $(echo "$2" | head -c 600)"; fail=1; fi; }
stop_stale "$C"
turns(){ $C req '{"cmd":"list"}' | grep -ao "\"id\":$1,[^}]*\"turns\":[0-9]*" | grep -ao '"turns":[0-9]*' | cut -d: -f2; }
wait_turns(){ for i in $(seq 1 $3); do [ "$(turns $1)" -ge "$2" ] 2>/dev/null && return 0; sleep 1; done; return 1; }
dump(){ $C watch 2 'NEVER-MATCHES' 2>/dev/null; }
snd(){ $C req "$(printf '{"cmd":"send","sid":%s,"text":"%s"}' "$1" "$2")" >/dev/null; }
"$T/hachiware-host.exe" 2> data-test-agent124/host.log & HP=$!
sleep 1
# 1. Codex: created from the agent name alone (built-in template), default mode = read-only sandbox, approval never
S=$($C req '{"cmd":"new","agent":"codex","name":"cx"}'); chk codex-new "$S" '"sid":1'
chk codex-agent-field "$($C req '{"cmd":"list"}')" '"agent":"codex"'
snd 1 'hello codex'; wait_turns 1 1 20; dump > data-test-agent124/cx1.txt
chk codex-reply "$(cat data-test-agent124/cx1.txt)" 'codex says: hello codex'
chk codex-default-readonly "$(cat data-test-agent124/cx1.txt)" 'sandbox=read-only'
chk codex-tool-row "$(cat data-test-agent124/cx1.txt)" '"name":"shell"'
chk codex-usage-own "$(cat data-test-agent124/cx1.txt)" '"agent":"codex"'
chk codex-thread-id-known "$(cat data-test-agent124/cx1.txt)" 'session_id":"fake-thread-1'
snd 1 'second'; wait_turns 1 2 20; dump > data-test-agent124/cx2.txt
chk codex-second-turn-resumes "$(cat data-test-agent124/cx2.txt)" 'resumed=fake-thread-1'
snd 1 'FAIL please'; wait_turns 1 3 20; dump > data-test-agent124/cx3.txt
chk codex-failure-shown "$(cat data-test-agent124/cx3.txt)" 'fake codex failure'
S=$($C req '{"cmd":"new","agent":"codex","name":"cx-edit","permission_mode":"acceptEdits"}'); snd 2 'e'; wait_turns 2 1 20; chk codex-acceptedits-workspace "$(dump)" 'sandbox=workspace-write'
S=$($C req '{"cmd":"new","agent":"codex","name":"cx-plan","permission_mode":"plan"}'); snd 3 'p'; wait_turns 3 1 20; chk codex-plan-readonly "$(dump)" 'sandbox=read-only'
# 2. Antigravity: same, mode pinned to "ask" (agentMode ""), fragments joined, per-turn conversation id
S=$($C req '{"cmd":"new","agent":"antigravity","name":"ag"}'); chk agy-new "$S" '"sid":4'
chk agy-agent-field "$($C req '{"cmd":"list"}')" '"agent":"antigravity"'
snd 4 'hello agy'; wait_turns 4 1 20; dump > data-test-agent124/ag1.txt
chk agy-reply-joined "$(cat data-test-agent124/ag1.txt)" 'agy says: hello agy'
chk agy-default-mode-ask "$(cat data-test-agent124/ag1.txt)" 'mode=request-review'
chk agy-tool-row "$(cat data-test-agent124/ag1.txt)" '"name":"run_command"'
chk agy-usage-own "$(cat data-test-agent124/ag1.txt)" '"agent":"antigravity"'
snd 4 'again'; wait_turns 4 2 20; chk agy-second-turn-same-conversation "$(dump | grep -a 'agy says: again')" 'conversation=fake-conv-1'
snd 4 'FAIL please'; wait_turns 4 3 20; chk agy-failure-shown "$(dump)" 'fake agy failure'
# bypass can only come from a config.json template (a plain client may not ask for it); the host re-reads config.json per new session
cat > data-test-agent124/config.json <<JSON
{"workers":{"enabled":["claude","opencode","codex","antigravity"]},"default_cwd":"$W","summary_source":"local","title_llm":{"url":"http://127.0.0.1:18089","model":""},"templates":[{"name":"agy-bypass","agent":"antigravity","permission_mode":"bypassPermissions"}]}
JSON
$C req '{"cmd":"new","template":"agy-bypass","name":"ag-bypass"}' >/dev/null; snd 5 'b'; wait_turns 5 1 20; chk agy-bypass-flag "$(dump)" 'mode=always-proceed'
# 3. fork: Codex can (thread id known), Antigravity cannot (agy has no fork) - the card menu must not offer it
chk codex-forkable "$($C req '{"cmd":"list"}' | grep -ao '"forkable":[a-z]*,"id":1,')" '"forkable":true'
chk agy-not-forkable "$($C req '{"cmd":"list"}' | grep -ao '"forkable":[a-z]*,"id":4,')" '"forkable":false'
# 4. a signed-out agy (auth file present): the prompt is never written to it, the user is told to sign in, and the turn ends
touch "$R/data-test-agent124/auth-on"
$C req '{"cmd":"new","agent":"antigravity","name":"ag-out"}' >/dev/null; snd 6 'TOPSECRET-PROMPT'; wait_turns 6 1 40; dump > data-test-agent124/ag-out.txt
chk agy-signedout-message "$(grep -a 'ログインしていません' data-test-agent124/ag-out.txt | head -1)" 'ログインしていません'
[ -e "$R/data-test-agent124/auth-on.leak" ] && { echo "FAIL agy-signedout-prompt-not-leaked :: $(cat "$R/data-test-agent124/auth-on.leak")"; fail=1; } || echo "PASS agy-signedout-prompt-not-leaked"
chk agy-signedout-is-error "$(grep -a '"type":"result"' data-test-agent124/ag-out.txt | tail -1)" '"is_error":true'
# 5. the screen (offscreen UI): the "＋ CLI" door open, and each agent's session without Claude's gauge / model menu. New evidence names only.
E=$R/evidence; mkdir -p "$E"
"$T/hachiware.exe" --png "$E/ui-p124-menu.png" --agent-menu >/dev/null 2>&1
"$T/hachiware.exe" --png "$E/ui-p124-codex.png" --sid 1 >/dev/null 2>&1; "$T/hachiware.exe" --png "$E/ui-p124-antigravity.png" --sid 4 >/dev/null 2>&1
ls -l "$E"/ui-p124-*.png
# prod141: every id `agy models` lists reaches agy as --model, unchanged; nothing picked = no --model.
rm -f "$R/data-test-agent124/auth-on" # signed in again
sleep 1
# the list is read behind, and a signed-out read is kept: ask for a fresh look (as the settings screen does), then until it is there
$C req '{"cmd":"workers_detect"}' >/dev/null
for i in $(seq 1 90); do [ $((i % 15)) = 0 ] && $C req '{"cmd":"workers_detect"}' >/dev/null; CH=$($C req '{"cmd":"remote_choices"}'); echo "$CH" | grep -aq gemini-4-neon-high && break; sleep 1; done
chk agy-none-picked-no-model "$(cat data-test-agent124/ag1.txt)" 'model=none'
IDS="gemini-4-neon-high gemini-4-neon-xhigh gemini-4-carbon-medium gemini-4-hydrogen-low gemini-pro-orchestrator gemini-pro-orchestrator-neon claude-sonnet-5-5-high"
for id in $IDS; do
  chk "agy-offered-$id" "$CH" "\"$id\""
  SID=$($C req "{\"cmd\":\"new\",\"agent\":\"antigravity\",\"model\":\"$id\",\"orch\":false,\"name\":\"m\"}" | grep -ao '"sid":[0-9]*' | cut -d: -f2)
  snd "$SID" "pick $id"; wait_turns "$SID" 1 20; chk "agy-model-$id" "$(dump | grep -a "agy says: pick $id " )" "model=$id\]"
done
$C req '{"cmd":"shutdown"}' >/dev/null; sleep 0.5; kill $HP 2>/dev/null
rm -rf "$W"
echo "host log:"; cat data-test-agent124/host.log; exit $fail
