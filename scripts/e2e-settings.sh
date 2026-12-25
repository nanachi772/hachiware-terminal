#!/bin/bash
# prod139 E2E: the settings screen reaches every config.json key. Host + offscreen UI renders (own data dir / pipe, loopback phone link so no
# Tailscale address or real pairing token ever lands in an evidence image). Run: HACHIWARE_BIN=target-dev139/release bash scripts/e2e-settings.sh
cd "$(dirname "$0")/.." || exit 1
R=$(pwd -W); . "$R/scripts/e2e-bin.sh"; use_bins; E=$R/evidence
export HACHIWARE_HOME="$R/data-test-set139" HACHIWARE_PIPE=hachiware-test-set139 HACHIWARE_REMOTE_BIND=127.0.0.1
rm -rf data-test-set139; mkdir -p data-test-set139 evidence
cat > data-test-set139/config.json <<JSON
{"default_cwd":"$R","remote":{"enabled":true,"port":47639},"workers":{"enabled":["claude","opencode"]},"templates":[{"name":"標準","command":"claude","args":["--model","sonnet"],"advisor":"opus"},{"name":"編集は自動","command":"claude","args":["--model","sonnet","--append-system-prompt","a b c"],"permission_mode":"acceptEdits"},{"name":"司令塔","command":"claude","args":[],"orchestrate":true}]}
JSON
C="$T/hachiware-ctl.exe"; UI="$T/hachiware.exe"
stop_stale "$C"
"$T/hachiware-host.exe" 2> data-test-set139/host.log & HP=$!
sleep 1.5
fail=0
chk(){ if echo "$2" | grep -aq -- "$3"; then echo "PASS $1"; else echo "FAIL $1 :: $(echo "$2" | head -c 300)"; fail=1; fi; }
cfg(){ $C req '{"cmd":"config_get"}'; }
# 1. host: every new key round-trips; empty puts the default back; bad values are refused
$C req '{"cmd":"config_set","default_model":"opus","default_effort":"high","title_llm_model":"qwen-x","summary_claude_cmd":"claude2","usage_anchor_5h":"2026-11-27T07:00:00+09:00","usage_anchor_week":"2026-12-01T12:00:00+09:00","default_template":"編集は自動"}' >/dev/null
J=$(cfg)
chk keys-saved "$J" '"default_model": *"opus"'; chk effort-saved "$J" '"default_effort": *"high"'; chk llm-model "$J" '"model": *"qwen-x"'; chk claude-cmd "$J" '"summary_claude_cmd": *"claude2"'
chk anchor "$J" '"usage_anchor_5h": *"2026-11-27T07:00:00+09:00"'; chk default-tpl "$J" '"default_template": *"編集は自動"'
chk builtins-listed "$J" '"_builtins"'; chk remote-view "$J" '"_remote"'
chk bad-model-refused "$($C req '{"cmd":"config_set","default_model":"gpt"}')" '"ok": *false'
chk bad-anchor-refused "$($C req '{"cmd":"config_set","usage_anchor_5h":"yesterday"}')" '"ok": *false'
chk bad-default-tpl-refused "$($C req '{"cmd":"config_set","default_template":"nope"}')" '"ok": *false'
$C req '{"cmd":"config_set","default_model":"","default_effort":"","summary_claude_cmd":"","usage_anchor_5h":"","default_template":""}' >/dev/null
J=$(cfg); chk empty-resets "$(echo "$J" | grep -ac 'default_model\|default_effort\|summary_claude_cmd\|usage_anchor_5h\|"default_template"')" '^0$'
$UI --png "$E/ui-p139-tpl-builtin.png" --settings --tpl 3 >/dev/null 2>&1
# prod142: the accent-coloured window border is on by default (no key) and both choices round-trip
$C req '{"cmd":"config_set","accent_border":false}' >/dev/null; chk accent-border-off "$(cfg)" '"accent_border": *false'
$C req '{"cmd":"config_set","accent_border":true}' >/dev/null; chk accent-border-on "$(cfg)" '"accent_border": *true'
# 2. host: the template editor commands (only the UI token may send bypassPermissions; command/args never come from the phone)
chk tpl-add "$($C req '{"cmd":"launch_tpl_save","template":{"name":"新規","command":"claude","args":["--model","haiku"]}}')" '"ok": *true'
chk tpl-dup-name "$($C req '{"cmd":"launch_tpl_save","template":{"name":"新規","command":"claude"}}')" '"ok": *false'
chk tpl-edit-rename "$($C req '{"cmd":"launch_tpl_save","orig":"新規","template":{"name":"新規2","command":"claude","args":["--model","haiku","--effort","low"],"permission_mode":"plan","cwd":"'"$R"'"}}')" '"ok": *true'
J=$(cfg); chk tpl-edit-saved "$J" '"新規2"'; chk tpl-edit-kept-args "$J" '"low"'
chk tpl-bypass-needs-ui-token "$($C req '{"cmd":"launch_tpl_save","orig":"新規2","template":{"name":"新規2","command":"claude","permission_mode":"bypassPermissions"}}')" '"ok": *false'
chk tpl-bad-agent "$($C req '{"cmd":"launch_tpl_save","template":{"name":"x","agent":"codex"}}')" '"ok": *false'
chk tpl-orch-not-codex "$($C req '{"cmd":"launch_tpl_save","template":{"name":"y","agent":"opencode","orchestrate":true}}')" '"ok": *false'
chk tpl-dup "$($C req '{"cmd":"launch_tpl_dup","name":"標準"}')" '"name": *"標準 コピー"'
chk tpl-dup-builtin "$($C req '{"cmd":"launch_tpl_dup","name":"OpenCode"}')" '"ok": *true'
chk tpl-del "$($C req '{"cmd":"launch_tpl_del","name":"新規2"}')" '"ok": *true'
# 3. screens
$UI --png "$E/ui-p139-settings.png" --sid 0 --settings >/dev/null 2>&1
H=$($UI --png data-test-set139/h.png --settings --h 1500 --dump-hits 2>&1)
chk keys-row-is-a-row "$H" 'set_row 17$'; chk tpl-row "$H" 'set_row 21$'; chk remote-row "$H" 'set_row 22$'
$UI --png "$E/ui-p139-settings-scrolled.png" --settings --set-top 99 >/dev/null 2>&1
$UI --png "$E/ui-p139-tpl.png" --settings --tpl 1 >/dev/null 2>&1
$UI --png "$E/ui-p139-pair.png" --settings --pair >/dev/null 2>&1
$UI --png "$E/ui-p139-keys.png" --settings --keypick 0 >/dev/null 2>&1
# 4. clicks and typing through the window's own paths (--click = hit_at + do_act, --set-type = settings_char)
hc(){ echo "$1" | grep -a " $2\$" | head -1 | awk '{printf "%d,%d", ($2+$4)/2, ($3+$5)/2}'; }
$C req '{"cmd":"config_set","default_template":""}' >/dev/null
HS=$($UI --png data-test-set139/h2.png --settings --h 1500 --dump-hits 2>&1)
O=$($UI --png data-test-set139/c1.png --settings --h 1500 --click "$(hc "$HS" 'set_row 25')" --set-type "claude9" 2>&1); chk click-type-claude-cmd "$(cfg)" '"summary_claude_cmd": *"claude9"'
O=$($UI --png data-test-set139/c1b.png --settings --h 1500 --click "$(hc "$HS" 'set_row 26')" --set-type "garbage" 2>&1); chk bad-anchor-typed-is-refused "$(cfg | grep -ac 'usage_anchor_5h')" '^0$' 
TH=$($UI --png data-test-set139/h3.png --settings --tpl 1 --h 1500 --dump-hits 2>&1)
chk editor-hits "$TH" 'ed 102$'
O=$($UI --png data-test-set139/c2.png --settings --tpl 1 --h 1500 --click "$(hc "$TH" 'ed 124')" 2>&1); chk click-perm-plan "$(cfg)" '"permission_mode": *"plan"'
O=$($UI --png data-test-set139/c3.png --settings --tpl 1 --h 1500 --click "$(hc "$TH" 'ed 102')" --set-type '--model opus --x "a b"' 2>&1); J=$(cfg)
chk click-type-args "$(echo "$J" | tr -d ' 
')" '"--model","opus","--x","ab"\|"--model","opus","--x","a b"'
O=$($UI --png data-test-set139/c4.png --settings --tpl 1 --h 1500 --click "$(hc "$TH" 'ed 201')" 2>&1); chk click-star-default "$(cfg)" '"default_template": *"編集は自動"'
O=$($UI --png data-test-set139/c5.png --settings --tpl 1 --h 1500 --click "$(hc "$TH" 'ed 140')" 2>&1); chk click-add "$(cfg)" '新しいテンプレート'
O=$($UI --png data-test-set139/c6.png --settings --tpl 1 --h 1500 --click "$(hc "$TH" 'ed 100')" --set-type '名前を変えた' 2>&1); chk click-type-rename "$(cfg)" '名前を変えた'
chk rename-keeps-default "$(cfg)" '"default_template": *"名前を変えた"'
# 5. phone link: switching it from the settings, pairing, revoking
chk remote-off "$($C req '{"cmd":"remote_set","enabled":false}')" '"running": *false'
chk pair-needs-running "$($C req '{"cmd":"remote_pair"}')" '"ok": *false'
chk remote-on "$($C req '{"cmd":"remote_set","enabled":true}')" '"running": *true'
chk pair-url "$($C req '{"cmd":"remote_pair"}')" '"url"'
kill $HP 2>/dev/null
exit $fail
