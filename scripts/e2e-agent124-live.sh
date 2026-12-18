#!/bin/bash
# prod124: the REAL Codex CLI and Antigravity CLI through the adapter while NOT signed in (nothing is billed, no login is attempted).
# Proves the failure path end to end: a session can be created, the message goes to the real CLI, and the screen gets an honest error in bounded time
# (agy must not hang waiting for an auth code, and must not be handed the prompt). A SUCCESS reply needs a signed-in account: not tested.
cd "$(dirname "$0")/.." || exit 1
R=$(pwd -W); . "$R/scripts/e2e-bin.sh"; use_bins
export HACHIWARE_CTL_FULL=1 HACHIWARE_HOME="$R/data-test-agent124live" HACHIWARE_PIPE=hachiware-test-agent124live
unset HACHIWARE_CODEX HACHIWARE_AGY
W="$(cd "${TMPDIR:-/tmp}" && pwd -W)/hachiware-e2e-agent124live-work"; rm -rf data-test-agent124live "$W"; mkdir -p data-test-agent124live "$W"
cat > data-test-agent124live/config.json <<JSON
{"workers":{"enabled":["claude","opencode","codex","antigravity"]},"default_cwd":"$W","summary_source":"local","title_llm":{"url":"http://127.0.0.1:18089","model":""},"templates":[]}
JSON
C="$T/hachiware-ctl.exe"; fail=0
chk(){ if echo "$2" | grep -aq -- "$3"; then echo "PASS $1"; else echo "FAIL $1 :: $(echo "$2" | head -c 600)"; fail=1; fi; }
stop_stale "$C"
turns(){ $C req '{"cmd":"list"}' | grep -ao "\"id\":$1,[^}]*\"turns\":[0-9]*" | grep -ao '"turns":[0-9]*' | cut -d: -f2; }
wait_turns(){ for i in $(seq 1 $3); do [ "$(turns $1)" -ge "$2" ] 2>/dev/null && return 0; sleep 1; done; return 1; }
dump(){ $C watch 2 'NEVER-MATCHES' 2>/dev/null; }
snd(){ $C req "$(printf '{"cmd":"send","sid":%s,"text":"%s"}' "$1" "$2")" >/dev/null; }
"$T/hachiware-host.exe" 2> data-test-agent124live/host.log & HP=$!
sleep 1
$C req '{"cmd":"new","agent":"antigravity","name":"ag-live"}' >/dev/null; t0=$(date +%s); snd 1 'hi'; wait_turns 1 1 90; t1=$(date +%s)
dump > data-test-agent124live/ag.txt
chk agy-live-ends-in-bounded-time "$((t1-t0))" '^[0-9]$\|^[1-5][0-9]$'
chk agy-live-honest-error "$(grep -a 'ログインしていません' data-test-agent124live/ag.txt | head -1)" 'ログインしていません'
chk agy-live-is-error "$(grep -a '"type":"result"' data-test-agent124live/ag.txt | tail -1)" '"is_error":true'
$C req '{"cmd":"new","agent":"codex","name":"cx-live"}' >/dev/null; t0=$(date +%s); snd 2 'hi'; wait_turns 2 1 120; t1=$(date +%s)
dump > data-test-agent124live/cx.txt
chk codex-live-ends-in-bounded-time "$((t1-t0))" '^[0-9]$\|^[1-9][0-9]$\|^1[01][0-9]$'
chk codex-live-honest-error "$(grep -a '"is_error":true' data-test-agent124live/cx.txt | tail -1)" '401 Unauthorized'
chk codex-live-reconnect-noise-not-the-error "$(grep -a '"is_error":true' data-test-agent124live/cx.txt | tail -1 | grep -ac 'Reconnecting')" '^0$'
chk codex-live-thread-id "$(grep -a '"type":"result"' data-test-agent124live/cx.txt | tail -1)" 'session_id":"'
$C req '{"cmd":"shutdown"}' >/dev/null; sleep 0.5; kill $HP 2>/dev/null
rm -rf "$W"
echo "host log:"; cat data-test-agent124live/host.log; exit $fail
