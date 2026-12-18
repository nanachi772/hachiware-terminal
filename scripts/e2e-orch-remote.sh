#!/bin/bash
# prod121: a 司令塔 created from the PHONE (remote API, same calls the phone page makes): offered in /api/choices, created via /api/create,
# delegates to REAL opencode workers, the "↳" worker cards show in the phone's /api/sessions, results come back. Orchestrator = fake Claude.
# Also checks the built-in 司令塔 is offered when config.json has no orchestrate template (and is not shown/editable in the template list).
cd "$(dirname "$0")/.." || exit 1
R=$(pwd -W); . "$R/scripts/e2e-bin.sh"; use_bins
export HACHIWARE_CTL_FULL=1 HACHIWARE_HOME="$R/data-test-orchr" HACHIWARE_PIPE=hachiware-test-orchr HACHIWARE_REMOTE_BIND=127.0.0.1
export HACHIWARE_TRIGGER_HOME="$R/data-test-orchr/home" HACHIWARE_CLAUDE_DIR="$R/data-test-orchr/claude"
PORT=47661; B=http://127.0.0.1:$PORT
W="$(cd "${TMPDIR:-/tmp}" && pwd -W)/hachiware-e2e-orchr-work"; rm -rf data-test-orchr "$W"; mkdir -p data-test-orchr/claude/projects data-test-orchr/home "$W"
echo "secret-token-from-file" > "$W/memo.txt"; echo "second-token-xyz" > "$W/other.txt"
C="$T/hachiware-ctl.exe"; fail=0
chk(){ if echo "$2" | grep -aq -- "$3"; then echo "PASS $1"; else echo "FAIL $1 :: $(echo "$2" | head -c 700)"; fail=1; fi; }
nchk(){ if echo "$2" | grep -aq -- "$3"; then echo "FAIL $1 :: unexpected '$3'"; fail=1; else echo "PASS $1"; fi; }
turns(){ $C req '{"cmd":"list"}' | grep -ao "\"id\":$1,[^}]*\"turns\":[0-9]*" | grep -ao '"turns":[0-9]*' | cut -d: -f2; }
wait_turns(){ for i in $(seq 1 $3); do [ "$(turns $1)" -ge "$2" ] 2>/dev/null && return 0; sleep 1; done; return 1; }
dump(){ $C watch 2 'NEVER-MATCHES' 2>/dev/null | grep -aE "\"sid\":$1[,}]"; }
cfg(){ cat > "$HACHIWARE_HOME/config.json" <<JSON
{"workers":{"enabled":["claude","opencode","codex","antigravity"],"models":{"opencode":"opencode/deepseek-v4.1-flash-free"}},"default_cwd":"$W","summary_source":"local","title_llm":{"url":"http://127.0.0.1:18089","model":""},"templates":[{"name":"fake","command":"$T/fake-claude.exe","args":[]}$1]}
JSON
}
stop_stale "$C"
unset HACHIWARE_OPENCODE
phase(){ cfg "$2"; "$T/hachiware-host.exe" 2> "$R/data-test-orchr/$1.log" & HP=$!; sleep 1.5
  $C req "{\"cmd\":\"remote_set\",\"enabled\":true,\"port\":$PORT}" >/dev/null
  TOK=$($C pair | grep -o '#p=[0-9a-f]*' | head -1 | cut -c4-); PR=$(curl -s --max-time 5 -X POST -H 'X-HW: 1' -d "{\"token\":\"$TOK\",\"name\":\"e2e phone\"}" $B/api/pair)
  KEY=$(echo "$PR" | sed 's/.*"key":"\([0-9a-f]*\)".*/\1/'); A="Authorization: Bearer $KEY"; }
stop(){ $C req '{"cmd":"shutdown"}' >/dev/null; sleep 1; kill $HP 2>/dev/null; }
api(){ curl -s --max-time 8 -H "$A" -H 'X-HW: 1' "$@"; }
post(){ printf '%s' "$2" > "$R/data-test-orchr/body.json"; api -X POST --data-binary "@$R/data-test-orchr/body.json" "$1"; }

echo "== phase 1: config 司令塔 template, created from the phone, real opencode workers =="
phase p1 ',{"name":"司令塔fake","command":"'$T'/fake-claude.exe","orchestrate":true,"args":[]}'
CH=$(api $B/api/choices); chk choices-offer-orch "$CH" '"name":"司令塔fake","orch":true'
nchk choices-no-duplicate-builtin "$CH" '"builtin":true,"cwd":null,"name":"司令塔"'
chk create-orch "$(post $B/api/create "{\"template\":\"司令塔fake\",\"cwd\":\"$W\",\"name\":\"phone司令塔\"}")" '"sid":1'
chk list-orch-flag "$(api $B/api/sessions)" '"orch":true'
J='[{"agent":"opencode","title":"メモ読み","prompt":"memo.txt を読んで、中身の文字列をそのまま答えて。"},{"agent":"opencode","title":"別ファイル","prompt":"other.txt を読んで、中身の文字列をそのまま答えて。"}]'
chk send-via-phone "$(post $B/api/send "{\"sid\":1,\"text\":\"delegate:${J//\"/\\\"}\"}")" '"ok":true'
wait_turns 1 2 180; dump 1 > data-test-orchr/p1-parent.txt; L=$(api $B/api/sessions)
chk worker-cards-in-phone-list "$L" '"name":"↳ メモ読み"'
chk worker-cards-2 "$L" '"name":"↳ 別ファイル"'
chk worker-count "$(echo "$L" | grep -ao '"parent":1' | wc -l)" '^2$'
chk results-collected "$(cat data-test-orchr/p1-parent.txt)" '委譲の結果'
chk result-1 "$(cat data-test-orchr/p1-parent.txt)" 'secret-token-from-file'
chk result-2 "$(cat data-test-orchr/p1-parent.txt)" 'second-token-xyz'
chk parent-turns-2 "$(turns 1)" '^2$'
echo "$L" > data-test-orchr/p1-list.json
[ -n "$PHONE_CHECK" ] && node scripts/phone-check-121.js "$B" "$KEY" 1 "$R/evidence" "$(echo "$L" | grep -ao '"id":[0-9]*,"name":"↳ メモ読み"' | grep -ao '[0-9]*' | head -1)"
stop

echo "== phase 2: no orchestrate template in config -> the built-in 司令塔 is offered and works =="
phase p2 ''
CH=$(api $B/api/choices); chk builtin-offered "$CH" '"name":"司令塔","orch":true'
chk builtin-flag "$CH" '"builtin":true'
chk create-builtin "$(post $B/api/create '{"template":"司令塔","name":"phone builtin"}')" '"ok":true,"sid"'
chk builtin-session-orch "$(api $B/api/sessions)" '"orch":true'
chk bad-perm-mode-refused "$(post $B/api/create '{"template":"司令塔","permission_mode":"bogus"}')" 'bad permission_mode'
chk unknown-template-refused "$(post $B/api/create '{"template":"nope"}')" 'template not offered'
chk unauth-refused "$(curl -s -o /dev/null -w '%{http_code}' --max-time 5 -X POST -H 'X-HW: 1' -d '{"template":"司令塔"}' $B/api/create)" '^401$'
stop
rm -rf "$W"
for f in data-test-orchr/p*.log; do echo "host log $f:"; head -c 1200 "$f"; done
exit $fail
