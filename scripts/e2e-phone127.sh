#!/bin/bash
# prod127: the phone page's new-session form in a real headless Chrome at 390 px (needs Chrome). Creates OpenCode + 全部自動, 司令塔 + 全部自動 and
# Claude Opus + 毎回確認 through the form and reads the sessions back. Claude is the fake; the OpenCode session starts the real adapter but is never sent a message.
cd "$(dirname "$0")/.." || exit 1
R=$(pwd -W); . "$R/scripts/e2e-bin.sh"; use_bins
export HACHIWARE_CTL_FULL=1 HACHIWARE_HOME="$R/data-test-ph127" HACHIWARE_PIPE=hachiware-test-ph127 HACHIWARE_REMOTE_BIND=127.0.0.1
export HACHIWARE_AGY="$T/fake-cli.exe"
export HACHIWARE_TRIGGER_HOME="$R/data-test-ph127/home" HACHIWARE_CLAUDE_DIR="$R/data-test-ph127/claude"
PORT=47672; B=http://127.0.0.1:$PORT
W="$(cd "${TMPDIR:-/tmp}" && pwd -W)/hachiware-e2e-ph127-work"; rm -rf data-test-ph127 "$W"; mkdir -p data-test-ph127/claude/projects data-test-ph127/home "$W"
C="$T/hachiware-ctl.exe"; fail=0
chk(){ if echo "$2" | grep -aq -- "$3"; then echo "PASS $1"; else echo "FAIL $1 :: $(echo "$2" | head -c 600)"; fail=1; fi; }
cat > "$HACHIWARE_HOME/config.json" <<JSON
{"workers":{"enabled":["claude","opencode","codex","antigravity"]},"default_cwd":"$W","summary_source":"local","title_llm":{"url":"http://127.0.0.1:18089","model":""},"templates":[
{"name":"標準","command":"$T/fake-claude.exe","args":["--model","sonnet"],"advisor":"opus"},
{"name":"全部自動 ⚠","command":"$T/fake-claude.exe","args":["--model","sonnet"],"advisor":"opus","permission_mode":"bypassPermissions"},
{"name":"慎重 (effort medium)","command":"$T/fake-claude.exe","args":["--model","sonnet","--effort","medium"],"advisor":"opus"}]}
JSON
stop_stale "$C"
"$T/hachiware-host.exe" 2> data-test-ph127/host.log & HP=$!; sleep 1.5
$C req "{\"cmd\":\"remote_set\",\"enabled\":true,\"port\":$PORT}" >/dev/null
TOK=$($C pair | grep -o '#p=[0-9a-f]*' | head -1 | cut -c4-); PR=$(curl -s --max-time 5 -X POST -H 'X-HW: 1' -d "{\"token\":\"$TOK\",\"name\":\"e2e phone\"}" $B/api/pair)
KEY=$(echo "$PR" | sed 's/.*"key":"\([0-9a-f]*\)".*/\1/')
mkdir -p "$R/evidence"
$C req '{"cmd":"config_get"}' >/dev/null; sleep 6 # prod141: let the background detection read the model list
OUT=$(node scripts/phone-check-127.js "$B" "$KEY" "$R/evidence" 2>&1); echo "$OUT" > data-test-ph127/check.json
chk form-opened "$OUT" '"formOpened": true'
chk no-horizontal-scroll "$OUT" '"noHorizontalScroll": true'
chk five-models "$OUT" 'Claude Sonnet' ; chk opus-offered "$OUT" 'Claude Opus'; chk opencode-offered "$OUT" 'OpenCode'
chk preset-fills-permission "$OUT" '"presetFillsPerm": "bypassPermissions"'
chk preset-fills-effort "$OUT" '"presetFillsEffort": "medium"'
chk builtin-presets-not-listed "$OUT" '"builtinPresetsHidden": true'
chk model-group-picks-opencode "$OUT" '"presetFillsOpenCode": "opencode"'
chk claude-only-switches-disabled-for-opencode "$OUT" '"orchDisabledForOpenCode": true'
chk combo-opencode-bypass "$(echo "$OUT" | tr -d ' \n')" '"combo1":\["opencode",false,"bypassPermissions"'
chk combo-orch-bypass "$(echo "$OUT" | tr -d ' \n')" '"combo2":\["claude",true,"bypassPermissions","sonnet","xhigh"'
chk combo-opus-default "$(echo "$OUT" | tr -d ' \n')" '"combo3":\["claude",false,"default","opus","max"\]'
J=$(echo "$OUT" | tr -d ' \n')
chk group-order-orch-perm-model-effort "$J" '"groupOrder":\["nf-tpl","nf-orch","nf-perm","nf-model","nf-eff","nf-cwd"\]'
chk template-form-same-order "$J" '"tplFormGroupOrder":\["nf-orch","nf-perm","nf-model","nf-eff","nf-cwd"\]'
chk effort-offers-default-plus-five "$J" '"efforts":\["既定","low","medium","high","xhigh","max"\]'
chk no-native-select "$OUT" '"noNativeSelect": true'; chk no-mixed-axes "$OUT" '"noMixedAxes": true'; chk tap-targets-44 "$OUT" '"optTapTargets": true'
chk web-desktop-same-order "$J" '"desktopGroupOrder":\["nf-tpl","nf-orch","nf-perm","nf-model","nf-eff","nf-cwd"\]'; chk web-desktop-no-overflow "$OUT" '"desktopNoOverflow": true'
chk template-form-has-unset-permission "$OUT" '指定なし'
chk agy-models-listed "$J" '"agyModels":\["既定（指定しない）","gemini-4-neon","gemini-4-carbon"'
chk agy-no-depth-before-model "$OUT" '"agyNoDepthWithoutModel": true'; chk agy-depths-of-model "$J" '"agyDepths":\["high","xhigh"\]'
chk agy-order-same "$J" '"agyOrder":\["nf-tpl","nf-orch","nf-perm","nf-model","nf-agy","nf-eff","nf-cwd"\]'; chk agy-no-horizontal-scroll "$OUT" '"agyNoHorizontalScroll": true'
chk agy-session-model "$J" '"agySession":\["antigravity","gemini-4-neon-xhigh"\]'; chk agy-template-keeps-model "$OUT" '"agyTemplate": "gemini-pro-orchestrator"'
$C req '{"cmd":"shutdown"}' >/dev/null; sleep 1; kill $HP 2>/dev/null
echo "$([ $fail -eq 0 ] && echo ALL PASS || echo SOME FAILED) (phone 127)"; exit $fail
