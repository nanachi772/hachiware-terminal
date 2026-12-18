#!/bin/bash
# prod138: 子ワーカー（このPCで使えるAIの定義）。ホスト単位のE2E。
#  A: 定義なし（既定 = Claude のみ）で、OpenCode / Codex / Antigravity が手動でも司令塔からも起動できない・指示文に名前が出ない・スマホの選択肢にも出ない
#  B: 定義あり（claude + opencode）で従来どおり動く。モデルは強制されない（引数に -m が無い／実OpenCodeがモデル未指定の serve 経路で答える）
#  C: 検出は状態表示だけ（config_get の _detect）。定義を増減させない。設定の検証（空・不正値）
cd "$(dirname "$0")/.." || exit 1
R=$(pwd -W); . "$R/scripts/e2e-bin.sh"; use_bins
export HACHIWARE_CTL_FULL=1 HACHIWARE_PIPE=hachiware-test-workers
W="$(cd "${TMPDIR:-/tmp}" && pwd -W)/hachiware-e2e-workers-work"; rm -rf data-test-workers "$W"; mkdir -p data-test-workers "$W"
echo "secret-token-from-file" > "$W/memo.txt"
C="$T/hachiware-ctl.exe"; fail=0
chk(){ if echo "$2" | grep -aq -- "$3"; then echo "PASS $1"; else echo "FAIL $1 :: $(echo "$2" | head -c 700)"; fail=1; fi; }
nchk(){ if echo "$2" | grep -aiq -- "$3"; then echo "FAIL $1 :: unexpected '$3' in $(echo "$2" | head -c 300)"; fail=1; else echo "PASS $1"; fi; }
turns(){ $C req '{"cmd":"list"}' | grep -ao "\"id\":$1,[^}]*\"turns\":[0-9]*" | grep -ao '"turns":[0-9]*' | cut -d: -f2; }
wait_turns(){ for i in $(seq 1 $3); do [ "$(turns $1)" -ge "$2" ] 2>/dev/null && return 0; sleep 1; done; return 1; }
dump(){ $C watch 2 'NEVER-MATCHES' 2>/dev/null; }
pend(){ $C req '{"cmd":"list"}' | grep -ao "\"id\":$1,[^}]*\"pending\":[0-9]*" | grep -ao '"pending":[0-9]*' | cut -d: -f2; }
cfg(){ cat > "$HACHIWARE_HOME/config.json" <<JSON
{$1"default_cwd":"$W","summary_source":"local","title_llm":{"url":"http://127.0.0.1:18089","model":""},"templates":[{"name":"fake","command":"$T/fake-claude.exe","args":[]},{"name":"orch-fake","command":"$T/fake-claude.exe","orchestrate":true,"args":[]}]}
JSON
}
start(){ export HACHIWARE_HOME="$R/data-test-workers/$1"; mkdir -p "$HACHIWARE_HOME"; cfg "$2"; "$T/hachiware-host.exe" 2> "$R/data-test-workers/$1.log" & HP=$!; sleep 1.5; }
stop(){ $C req '{"cmd":"shutdown"}' >/dev/null; sleep 1; kill $HP 2>/dev/null; }
stop_stale "$C"
unset HACHIWARE_OPENCODE
export HACHIWARE_CODEX="$T/fake-cli.exe" HACHIWARE_AGY="$T/fake-cli.exe"

echo "== A: no definition = Claude only =="
start a ""
chk a-defined-claude-only "$($C req '{"cmd":"config_get"}')" '"_workers":\["claude"\]'
for ag in opencode codex antigravity; do chk a-manual-$ag-refused "$($C req "{\"cmd\":\"new\",\"agent\":\"$ag\",\"name\":\"x\"}")" '定義されていません'; done
chk a-claude-ok "$($C req '{"cmd":"new","template":"fake","name":"c"}')" '"sid":1'
nchk a-no-session-for-others "$($C req '{"cmd":"list"}')" '"agent":"opencode"'
CH=$($C req '{"cmd":"remote_choices"}')
chk a-phone-offers-claude "$CH" '"id":"claude"'
nchk a-phone-no-opencode "$CH" 'opencode'; nchk a-phone-no-codex "$CH" 'codex'; nchk a-phone-no-antigravity "$CH" 'antigravity'; nchk a-phone-no-deepseek "$CH" 'DeepSeek'
# the 司令塔: its instructions name no other CLI; a block that names one is refused with the reason and nothing starts
S=$($C req '{"cmd":"new","template":"orch-fake","name":"司令塔"}'); chk a-orch-new "$S" '"sid":2'
$C req '{"cmd":"send","sid":2,"text":"show-sysprompt"}' >/dev/null; wait_turns 2 1 15; dump > data-test-workers/a-prompt.txt
chk a-prompt-has-block-format "$(cat data-test-workers/a-prompt.txt)" 'hachiware-delegate'
nchk a-prompt-no-opencode "$(grep -a 'SYSPROMPT' data-test-workers/a-prompt.txt)" 'opencode'
nchk a-prompt-no-codex "$(grep -a 'SYSPROMPT' data-test-workers/a-prompt.txt)" 'codex'
nchk a-prompt-no-free-deepseek "$(grep -a 'SYSPROMPT' data-test-workers/a-prompt.txt)" '無料'
J='[{"agent":"opencode","title":"x","prompt":"memo.txt を読んで"}]'
$C req "{\"cmd\":\"send\",\"sid\":2,\"text\":\"delegate:${J//\"/\\\"}\"}" >/dev/null; wait_turns 2 3 30; dump > data-test-workers/a-refused.txt
chk a-undefined-worker-refused "$(cat data-test-workers/a-refused.txt)" '定義されていません'
nchk a-no-worker-started "$($C req '{"cmd":"list"}')" '"parent":2'
# an omitted agent = claude (the only defined one), never opencode
J='[{"title":"y","prompt":"hello"}]'
$C req "{\"cmd\":\"send\",\"sid\":2,\"text\":\"delegate:${J//\"/\\\"}\"}" >/dev/null; wait_turns 2 5 30
L=$($C req '{"cmd":"list"}'); chk a-omitted-agent-is-claude "$L" '"parent":2'; nchk a-omitted-agent-not-opencode "$L" '"agent":"opencode"'
# prod140: a worker that has answered is ended by the host (state done, archived) - no manual kill
for i in $(seq 1 15); do $C req '{"cmd":"list"}' | grep -aq '"parent":2[^}]*"state":"done"\|"state":"done"[^}]*"parent":2' && break; sleep 1; done
chk a-worker-ended-after-answer "$($C req '{"cmd":"list"}' | grep -ao '"id":[0-9]*,[^}]*"parent":2[^}]*')" '"state":"done"'
# validation of the setting itself
chk a-empty-refused "$($C req '{"cmd":"config_set","workers_enabled":[]}')" '"ok":false'
chk a-junk-refused "$($C req '{"cmd":"config_set","workers_enabled":["gpt"]}')" '"ok":false'
chk a-bad-model-refused "$($C req '{"cmd":"config_set","worker_model":{"agent":"opencode","model":"a b;c"}}')" '"ok":false'
chk a-claude-model-refused "$($C req '{"cmd":"config_set","worker_model":{"agent":"claude","model":"x"}}')" '"ok":false'
chk a-long-policy-refused "$($C req "{\"cmd\":\"config_set\",\"worker_policy\":\"$(printf 'あ%.0s' $(seq 1 401))\"}")" '"ok":false'
chk a-still-claude-only "$($C req '{"cmd":"config_get"}')" '"_workers":\["claude"\]'
stop

echo "== B: claude + opencode defined (real opencode, no model forced) =="
start b '"workers":{"enabled":["claude","opencode"],"policy":"軽い作業は opencode を先に使う"},'
chk b-defined "$($C req '{"cmd":"config_get"}')" '"_workers":\["claude","opencode"\]'
chk b-codex-still-refused "$($C req '{"cmd":"new","agent":"codex","name":"x"}')" '定義されていません'
CH=$($C req '{"cmd":"remote_choices"}'); chk b-phone-offers-opencode "$CH" '"id":"opencode"'; nchk b-phone-no-codex "$CH" '"id":"codex"'; nchk b-phone-label-no-deepseek "$CH" 'DeepSeek'
S=$($C req '{"cmd":"new","template":"orch-fake","name":"司令塔"}'); chk b-orch-new "$S" '"sid":1'
$C req '{"cmd":"send","sid":1,"text":"show-sysprompt"}' >/dev/null; wait_turns 1 1 15; dump > data-test-workers/b-prompt.txt
P=$(grep -a 'SYSPROMPT' data-test-workers/b-prompt.txt)
chk b-prompt-names-opencode "$P" 'opencode:'; nchk b-prompt-no-codex "$P" 'codex'; chk b-prompt-has-policy "$P" '利用者の振り分け方針'; chk b-prompt-policy-text "$P" '軽い作業は opencode を先に使う'
nchk b-prompt-no-baked-preference "$P" '使用枠'
# opencode started with no model: the session shows no model and answers (serve path = default permission mode; reading memo.txt asks nothing)
S=$($C req '{"cmd":"new","agent":"opencode","name":"oc"}'); chk b-opencode-new "$S" '"sid":2'
chk b-no-forced-model "$($C req '{"cmd":"list"}' | grep -ao '"id":2,[^}]*')" '"model":""'
$C req '{"cmd":"send","sid":2,"text":"memo.txt を読んで、中身の文字列をそのまま答えて。"}' >/dev/null; wait_turns 2 1 120; dump > data-test-workers/b-oc.txt
chk b-opencode-answers-without-model "$(cat data-test-workers/b-oc.txt)" 'secret-token-from-file'
nchk b-no-deepseek-in-init "$(grep -a '"subtype":"init"' data-test-workers/b-oc.txt | grep -a '"agent":"opencode"')" 'deepseek'
# the orchestrator delegates to the defined opencode as before
J='[{"agent":"opencode","title":"メモ読み","prompt":"memo.txt を読んで、中身の文字列をそのまま答えて。"}]'
$C req "{\"cmd\":\"send\",\"sid\":1,\"text\":\"delegate:${J//\"/\\\"}\"}" >/dev/null; wait_turns 1 3 180; dump > data-test-workers/b-deleg.txt
chk b-delegation-result "$(cat data-test-workers/b-deleg.txt)" 'secret-token-from-file'
# a pinned model is passed, and cleared again
chk b-pin "$($C req '{"cmd":"config_set","worker_model":{"agent":"opencode","model":"opencode/deepseek-v4.1-flash-free"}}')" '"opencode":"opencode/deepseek-v4.1-flash-free"'
S=$($C req '{"cmd":"new","agent":"opencode","name":"oc-pin"}'); N=$(echo "$S" | grep -ao '"sid":[0-9]*' | cut -d: -f2)
chk b-pinned-model-used "$($C req '{"cmd":"list"}' | grep -ao "\"id\":$N,[^}]*")" '"model":"opencode/deepseek-v4.1-flash-free"'
chk b-unpin "$($C req '{"cmd":"config_set","worker_model":{"agent":"opencode","model":""}}')" '"ok":true'
nchk b-unpinned "$($C req '{"cmd":"config_get"}')" '"models":{"opencode"'
# Codex gets defined (fake): from now on it can be started
chk b-define-codex "$($C req '{"cmd":"config_set","workers_enabled":["claude","opencode","codex"]}')" '"enabled":\["claude","opencode","codex"\]'
chk b-codex-new "$($C req '{"cmd":"new","agent":"codex","name":"cx"}')" '"sid":'
stop

echo "== B2: the run path (plan mode) passes no -m to opencode =="
cat > "$R/data-test-workers/fake-oc.cmd" <<'CMD'
@echo off
echo %*>> "%FAKE_OC_LOG%"
exit /b 0
CMD
export HACHIWARE_OPENCODE="$R/data-test-workers/fake-oc.cmd" FAKE_OC_LOG="$R/data-test-workers/oc-args.log"; rm -f "$FAKE_OC_LOG"
start b2 '"workers":{"enabled":["claude","opencode"]},'
S=$($C req '{"cmd":"new","agent":"opencode","permission_mode":"plan","name":"plan"}'); chk b2-new "$S" '"sid":1'
$C req '{"cmd":"send","sid":1,"text":"hello"}' >/dev/null; for i in $(seq 1 15); do [ -s "$FAKE_OC_LOG" ] && break; sleep 1; done
chk b2-opencode-was-run "$(cat "$FAKE_OC_LOG" 2>/dev/null)" 'run'
nchk b2-no-model-flag "$(cat "$FAKE_OC_LOG" 2>/dev/null)" ' -m '
nchk b2-no-deepseek "$(cat "$FAKE_OC_LOG" 2>/dev/null)" 'deepseek'
stop; unset HACHIWARE_OPENCODE FAKE_OC_LOG

echo "== C: detection is only a lamp =="
export HACHIWARE_OPENCODE=opencode-does-not-exist
start c '"workers":{"enabled":["claude","opencode"]},'
for i in $(seq 1 20); do $C req '{"cmd":"config_get"}' | grep -aq '"done":true' && break; sleep 1; done
G=$($C req '{"cmd":"config_get"}')
chk c-detect-done "$G" '"done":true'; chk c-opencode-not-found "$G" '"opencode":{"found":false'
chk c-definition-unchanged "$G" '"_workers":\["claude","opencode"\]'   # a missing CLI never removes it from the definition
chk c-refresh-ok "$($C req '{"cmd":"workers_detect"}')" '"ok":true'
stop
echo; [ $fail = 0 ] && echo "ALL PASS" || echo "SOME FAILED"; exit $fail
