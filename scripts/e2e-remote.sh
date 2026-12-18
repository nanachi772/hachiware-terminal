#!/bin/bash
# prod104: phone link end to end against a real host with the deterministic fake-claude. The server binds loopback here
# (HACHIWARE_REMOTE_BIND, tests only - real use binds a Tailscale address). Checks: off by default = nothing listens,
# unauthenticated refused, QR token pairs once, list / send / permission answer round trip, revoke cuts the device, off closes the port.
cd "$(dirname "$0")/.." || exit 1
R=$(pwd -W); . "$R/scripts/e2e-bin.sh"; use_bins
export HACHIWARE_TRIGGER_HOME="$R/data-test-remote/home" HACHIWARE_CLAUDE_DIR="$R/data-test-remote/claude" # prod109: never read the real ~/.claude
export HACHIWARE_CTL_FULL=1 HACHIWARE_HOME="$R/data-test-remote" HACHIWARE_PIPE=hachiware-test-remote HACHIWARE_REMOTE_BIND=127.0.0.1
PORT=47655
rm -rf data-test-remote; mkdir -p data-test-remote data-test-remote/home/.claude/skills/demo-skill data-test-remote/home/.claude/commands data-test-remote/claude/projects
printf -- "---
name: demo-skill
description: e2e skill
---
body
" > data-test-remote/home/.claude/skills/demo-skill/SKILL.md
printf -- "---
description: e2e command
---
body
" > data-test-remote/home/.claude/commands/hello.md
cat > data-test-remote/config.json <<JSON
{"workers":{"enabled":["claude","opencode","codex","antigravity"]},"default_cwd":"$R","summary_source":"local","title_llm":{"url":"http://127.0.0.1:18089","model":""},"templates":[{"name":"fake","command":"$T/fake-claude.exe","args":["--model","sonnet"]},{"name":"fake-bypass","command":"$T/fake-claude.exe","args":["--model","sonnet"],"permission_mode":"bypassPermissions"}]}
JSON
C="$T/hachiware-ctl.exe"; fail=0
chk(){ if echo "$2" | grep -q -- "$3"; then echo "PASS $1"; else echo "FAIL $1 :: $2"; fail=1; fi; }
code(){ curl -s -o /dev/null -w '%{http_code}' --max-time 5 "$@"; }
stop_stale "$C"
"$T/hachiware-host.exe" 2> data-test-remote/host.log & HP=$!
sleep 1.5
B=http://127.0.0.1:$PORT
# off by default: no listener at all, and the status says so
chk default-off-status "$($C remote status)" '"enabled":false'
chk default-off-not-running "$($C remote status)" '"running":false'
chk default-off-port-closed "$(code $B/)" '^000$'
# on: listens; the page is public, the API is not
chk on "$($C req "{\"cmd\":\"remote_set\",\"enabled\":true,\"port\":$PORT}")" '"running":true'
chk page-public "$(code $B/)" '^200$'
chk api-needs-key "$(code $B/api/sessions)" '^401$'
chk events-need-key "$(code $B/api/events)" '^401$'
chk send-needs-key "$(code -X POST -H 'X-HW: 1' -d '{"sid":1,"text":"x"}' $B/api/send)" '^401$'
chk bad-token "$(code -X POST -H 'X-HW: 1' -d '{"token":"00"}' $B/api/pair)" '^403$'
# pairing: QR url carries the token in the fragment; one use only
P=$($C pair); chk pair-prints-url "$P" "http://127.0.0.1:$PORT/#p="
TOK=$(echo "$P" | grep -o '#p=[0-9a-f]*' | head -1 | cut -c4-)
PR=$(curl -s --max-time 5 -X POST -H 'X-HW: 1' -d "{\"token\":\"$TOK\",\"name\":\"e2e phone\"}" $B/api/pair); chk pair-ok "$PR" '"ok":true'
KEY=$(echo "$PR" | sed 's/.*"key":"\([0-9a-f]*\)".*/\1/')
chk pair-token-single-use "$(code -X POST -H 'X-HW: 1' -d "{\"token\":\"$TOK\"}" $B/api/pair)" '^403$'
A="Authorization: Bearer $KEY"
chk devices-listed "$($C devices)" 'e2e phone'
# a real session: list shows it, a message goes in, the permission prompt comes out and is answered from the "phone"
$C req '{"cmd":"new","name":"phone-demo","template":"fake"}' >/dev/null; sleep 1
chk list "$(curl -s --max-time 5 -H "$A" $B/api/sessions)" 'phone-demo'
curl -s --max-time 8 -H "$A" $B/api/events > data-test-remote/sse.txt & SP=$!
sleep 0.8
chk send "$(curl -s --max-time 5 -X POST -H "$A" -H 'X-HW: 1' -d '{"sid":1,"text":"run a tool"}' $B/api/send)" '"ok":true'
sleep 2
chk perm-pending "$($C req '{"cmd":"list"}')" '"pending":1'
chk answer "$(curl -s --max-time 5 -X POST -H "$A" -H 'X-HW: 1' -d '{"sid":1,"request_id":"req_1","allow":true,"always":true}' $B/api/answer)" '"ok":true'
sleep 1.5; kill $SP 2>/dev/null; wait $SP 2>/dev/null
S=$(cat data-test-remote/sse.txt)
chk sse-has-session "$S" 'event: session'
chk sse-has-permission-request "$S" 'can_use_tool'
chk sse-has-tool-result "$S" 'ran: echo hi'
chk sse-no-terminal-events "$(echo "$S" | grep -c 'event: term')" '^0$'
chk answer-did-not-set-always "$($C req '{"cmd":"list"}')" '"pending":0'
# prod111: a live update must repaint only the messages; the composer (textarea), its draft and caret stay put.
# Real browser so the DOM identity is what is checked; skipped when node or Chrome is not installed.
if command -v node >/dev/null 2>&1 && [ -x "/c/Program Files/Google/Chrome/Application/chrome.exe" ]; then
  RB=$(node scripts/phone-check-111.js "$B" "$KEY" 1 2>&1)
  chk composer-survives-live-update "$RB" '"same":true'
  chk draft-survives-live-update "$RB" '"draft":"prod111 draft"'
  chk caret-survives-live-update "$RB" '"caret":3'
  chk focus-survives-live-update "$RB" '"focused":true'
  chk live-message-painted "$RB" '"painted":true'
else
  echo "SKIP composer-survives-live-update (node or Chrome not found)"
fi
# prod114: Markdown (table / code fence / inline marks) on the phone page at 390 px, and streaming text that is not finished yet
if command -v node >/dev/null 2>&1 && [ -x "/c/Program Files/Google/Chrome/Application/chrome.exe" ]; then
  RM=$(node scripts/phone-check-114.js "$B" "$KEY" 1 "evidence/${PFX:-p114}-phone-390.png" 2>&1)
  chk md-table-has-3-columns "$RM" '"cols":3'; chk md-table-has-2-body-rows "$RM" '"rows":2'; chk md-table-header "$RM" '"th":"名前"'
  chk md-table-cell-inline-bold "$RM" '"cellBold":true'; chk md-code-block "$RM" 'println'; chk md-code-block-is-mono "$RM" '"mono":true'
  chk md-inline-code "$RM" '"code":"inline code"'; chk md-bold-italic "$RM" '"bold":true,"italic":true'; chk md-heading "$RM" '"head":"結果のまとめ"'
  chk md-no-marks-left "$RM" '"noMarks":true'; chk md-fits-390 "$RM" '"fits":true'
  chk md-half-table-stays-literal "$RM" '"half":"| a | b |'; chk md-open-fence-stays-literal "$RM" 'x = 1'
  chk md-composer-same-node "$RM" '"sameComposer":true'
else
  echo "SKIP md-phone (node or Chrome not found)"
fi
# prod116: the code-block copy button on the phone page at 390 px. Pressing it puts the raw code alone on the clipboard;
# when navigator.clipboard refuses, the hidden-textarea fallback does the same. The composer node and its draft survive.
if command -v node >/dev/null 2>&1 && [ -x "/c/Program Files/Google/Chrome/Application/chrome.exe" ]; then
  RC=$(node scripts/phone-check-116.js "$B" "$KEY" 1 "evidence/${PFX:-p116}-phone-390-copy.png" 2>&1)
  chk code-copy-button-present "$RC" '"hasBtn":true'; chk code-copy-button-label "$RC" '"label":"コピー"'
  chk code-copy-button-outside-pre "$RC" '"btnOutsidePre":true'; chk code-copy-button-above-code "$RC" '"btnAboveCode":true'
  chk code-copy-button-right-aligned "$RC" '"btnRightAligned":true'; chk code-copy-button-tap-size "$RC" '"tap":true'
  chk code-copy-fits-390 "$RC" '"fits":true'
  chk code-copy-clipboard-is-code "$RC" '"clipOk":true' # exact: no ``` and no "rust" (CRLF normalised in the check)
  chk code-copy-label-after-tap "$RC" '"copiedLabel":"コピー済"'
  chk code-copy-fallback-is-code "$RC" '"fallbackOk":true'
  chk code-copy-composer-same-node "$RC" '"sameComposer":true'
  chk code-copy-draft-kept "$RC" '"draft":"draft 116"'
  chk code-copy-open-fence-no-button "$RC" '"openBtn":false'
else
  echo "SKIP code-copy-phone (node or Chrome not found)"
fi
# prod131: on the Web page at 1280 px, a real answer streaming over SSE and an SSE reconnect (full replay) must both
# leave the composer mounted with its draft, caret and focus. The reconnect must not flash "このセッションは見つかりません".
if command -v node >/dev/null 2>&1 && [ -x "/c/Program Files/Google/Chrome/Application/chrome.exe" ]; then
  RW=$(node scripts/web-check-131.js "$B" "$KEY" 1 2>&1)
  chk web-1280-send "$RW" '"sent":200'
  chk web-1280-composer-live-stream "$RW" '"sameStreaming":true'
  chk web-1280-message-painted "$RW" '"painted":true'
  chk web-1280-composer-survives-reconnect "$RW" '"sameReconnect":true'
  chk web-1280-draft-and-caret "$RW" '"draft":"prod131 draft","caret":4'
  chk web-1280-focus-kept "$RW" '"focused":true'
  chk web-1280-no-node-removed "$RW" '"removed":0,"formRemoved":0'
  chk web-1280-no-app-rebuild "$RW" '"appKids":0'
  chk web-1280-no-not-found-flash "$RW" '"gone":""'
else
  echo "SKIP web-1280 (node or Chrome not found)"
fi
chk no-create-route "$(code -X POST -H "$A" -H 'X-HW: 1' -d '{"name":"x"}' $B/api/new)" '^404$'
chk cross-site-post-refused "$(code -X POST -H "$A" -d '{"sid":1,"text":"x"}' $B/api/send)" '^403$'
# prod106/prod108: create a session from the phone. Only offered templates/folders; the permission mode may be one of four known names.
H=(-H "$A" -H 'X-HW: 1')
CH=$(curl -s --max-time 5 "${H[@]}" $B/api/choices)
chk choices-template "$CH" '"name":"fake"'
chk choices-folder "$CH" 'hachiware-terminal'
chk choices-offer-bypass-template "$CH" '"name":"fake-bypass"'
chk create-outside-folder-refused "$(code -X POST "${H[@]}" -d '{"template":"fake","cwd":"C:/Windows"}' $B/api/create)" '^400$'
chk create-bad-key-refused "$(code -X POST -H 'Authorization: Bearer 00' -H 'X-HW: 1' -d '{"template":"fake"}' $B/api/create)" '^401$'
chk create-unknown-permission-mode-refused "$(code -X POST "${H[@]}" -d '{"template":"fake","permission_mode":"nope"}' $B/api/create)" '^400$'
CA=$(curl -s --max-time 8 -X POST "${H[@]}" -d "{\"template\":\"fake-bypass\",\"cwd\":\"$R\",\"name\":\"phone-auto\"}" $B/api/create)
chk create-bypass-template-ok "$CA" '"ok":true'
SA=$(echo "$CA" | sed 's/.*"sid":\([0-9]*\).*/\1/')
sleep 1.5
chk create-bypass-template-listed "$(curl -s --max-time 5 "${H[@]}" $B/api/sessions)" 'phone-auto'
CR=$(curl -s --max-time 8 -X POST "${H[@]}" -d "{\"template\":\"fake\",\"cwd\":\"$R\",\"name\":\"phone-new\",\"text\":\"hello from phone\",\"permission_mode\":\"bypassPermissions\"}" $B/api/create)
chk create-ok "$CR" '"sent":true'
sleep 1.5
LS=$(curl -s --max-time 5 "${H[@]}" $B/api/sessions)
chk create-listed "$LS" 'phone-new'
chk create-permission-mode-applied "$(echo "$LS" | grep -o '"name":"phone-new"[^}]*"perm_mode":"[^"]*"')" '"perm_mode":"bypassPermissions"'
chk create-message-reached-session "$(echo "$LS" | grep -o '"name":"phone-new"[^}]*"turns":[0-9]*')" '"turns":[1-9]'
# prod109: session operations, usage, input candidates, launch-template management (all from the phone)
SN=$(echo "$CR" | sed 's/.*"sid":\([0-9]*\).*/\1/')
for p in end fork archive rename suggest template template_delete; do chk "$p-needs-key" "$(code -X POST -H 'X-HW: 1' -d '{"sid":1}' $B/api/$p)" '^401$'; done
chk usage-needs-key "$(code $B/api/usage)" '^401$'
U=$(curl -s --max-time 20 "${H[@]}" $B/api/usage)
chk usage-gauges "$U" '"w5":{.*"w7":{'
chk usage-no-session-list "$(echo "$U" | grep -c '"sessions"')" '^0$'
chk suggest-file "$(curl -s --max-time 8 -X POST "${H[@]}" -d "{\"sid\":$SN,\"kind\":\"file\",\"q\":\"cargo.t\"}" $B/api/suggest)" 'Cargo.toml'
chk suggest-skill "$(curl -s --max-time 8 -X POST "${H[@]}" -d "{\"sid\":$SN,\"kind\":\"skill\",\"q\":\"demo\"}" $B/api/suggest)" 'demo-skill'
chk suggest-command "$(curl -s --max-time 8 -X POST "${H[@]}" -d "{\"sid\":$SN,\"kind\":\"command\",\"q\":\"hel\"}" $B/api/suggest)" '"name":"hello"'
chk suggest-builtin-command "$(curl -s --max-time 8 -X POST "${H[@]}" -d "{\"sid\":$SN,\"kind\":\"command\",\"q\":\"comp\"}" $B/api/suggest)" '"name":"compact"'
chk suggest-bad-kind "$(code -X POST "${H[@]}" -d "{\"sid\":$SN,\"kind\":\"dir\",\"q\":\"\"}" $B/api/suggest)" '^400$'
chk rename "$(curl -s --max-time 5 -X POST "${H[@]}" -d "{\"sid\":$SN,\"name\":\"phone-renamed\"}" $B/api/rename)" '"ok":true'
chk rename-empty-refused "$(code -X POST "${H[@]}" -d "{\"sid\":$SN,\"name\":\"  \"}" $B/api/rename)" '^400$'
chk rename-listed "$(curl -s --max-time 5 "${H[@]}" $B/api/sessions)" 'phone-renamed'
FK=$(curl -s --max-time 8 -X POST "${H[@]}" -d "{\"sid\":$SN}" $B/api/fork); chk fork "$FK" '"ok":true'
SF=$(echo "$FK" | sed 's/.*"sid":\([0-9]*\).*/\1/'); sleep 1
chk fork-listed "$(curl -s --max-time 5 "${H[@]}" $B/api/sessions)" 'phone-renamed 分岐'
chk end "$(curl -s --max-time 5 -X POST "${H[@]}" -d "{\"sid\":$SA}" $B/api/end)" '"ok":true'
sleep 1.5
chk end-state-done "$(curl -s --max-time 5 "${H[@]}" $B/api/sessions | grep -o "\"id\":$SA,[^}]*\"state\":\"[a-z]*\"")" '"state":"done"'
chk archive-live "$(curl -s --max-time 5 -X POST "${H[@]}" -d "{\"sid\":$SF}" $B/api/archive)" '"ok":true'
sleep 2
chk archive-gone "$(curl -s --max-time 5 "${H[@]}" $B/api/sessions | grep -c "phone-renamed 分岐")" '^0$'
chk archive-done "$(curl -s --max-time 5 -X POST "${H[@]}" -d "{\"sid\":$SA}" $B/api/archive)" '"ok":true'
# prod127: the independent picks through the phone API (no template needed) - agent + model, permission, 司令塔, 慎重
chk choices-offer-agents-and-perms "$CH" '"agents":\[{"id":"claude".*"perms":\[{"id":"default"'
chk create-picks-bad-model-refused "$(code -X POST "${H[@]}" -d "{\"agent\":\"claude\",\"model\":\"gpt\",\"cwd\":\"$R\"}" $B/api/create)" '^400$'
chk create-picks-orch-outside-claude-refused "$(code -X POST "${H[@]}" -d "{\"agent\":\"codex\",\"orch\":true,\"cwd\":\"$R\"}" $B/api/create)" '^400$'
CP=$(curl -s --max-time 8 -X POST "${H[@]}" -d "{\"agent\":\"claude\",\"model\":\"opus\",\"permission_mode\":\"bypassPermissions\",\"orch\":true,\"careful\":true,\"cwd\":\"$R\",\"name\":\"phone-picks\"}" $B/api/create)
chk create-picks-ok "$CP" '"ok":true'
sleep 1.5
PL=$(curl -s --max-time 5 "${H[@]}" $B/api/sessions)
chk create-picks-all-applied "$(echo "$PL" | node -e 'const l=JSON.parse(require("fs").readFileSync(0,"utf8"));const s=(l.sessions||l).find(x=>x.name==="phone-picks");console.log(s?JSON.stringify([s.agent,s.orch,s.perm_mode,s.model,s.effort]):"none")')" '\["claude",true,"bypassPermissions","opus","medium"\]'
PT=$(curl -s --max-time 8 -X POST "${H[@]}" -d '{"name":"picks-tpl","agent":"claude","model":"opus","orch":true,"careful":true,"permission_mode":"acceptEdits"}' $B/api/template)
chk template-picks-save "$PT" '"ok":true'
chk template-picks-listed-as-preset "$(curl -s --max-time 5 "${H[@]}" $B/api/choices | node -e 'const c=JSON.parse(require("fs").readFileSync(0,"utf8"));const t=c.templates.find(x=>x.name==="picks-tpl");console.log(t?JSON.stringify([t.pick.agent,t.pick.model,t.pick.permission_mode,t.pick.orch,t.pick.careful]):"none")')" '\["claude","opus","acceptEdits",true,true\]'
PC=$(curl -s --max-time 8 -X POST "${H[@]}" -d '{"orig":"picks-tpl","name":"picks-tpl","agent":"claude","model":"sonnet","orch":false,"careful":false,"permission_mode":"acceptEdits"}' $B/api/template)
chk template-picks-edit-clears "$(curl -s --max-time 5 "${H[@]}" $B/api/choices | node -e 'const c=JSON.parse(require("fs").readFileSync(0,"utf8"));const t=c.templates.find(x=>x.name==="picks-tpl");console.log(JSON.stringify([t.pick.model,t.pick.orch,t.pick.careful,t.pick.permission_mode]))')" '\["sonnet",false,false,"acceptEdits"\]'
# an edit that says "not 司令塔 / not 慎重" must not rewrite a template's own model / effort (here haiku + high, neither offered by the form)
node -e 'const f="data-test-remote/config.json",c=JSON.parse(require("fs").readFileSync(f,"utf8"));c.templates.push({name:"own-effort",command:c.templates[0].command,args:["--model","haiku","--effort","high"]});require("fs").writeFileSync(f,JSON.stringify(c,null,2))'
chk template-own-effort-rename "$(curl -s --max-time 5 -X POST "${H[@]}" -d '{"orig":"own-effort","name":"own-effort2","agent":"claude","orch":false,"careful":false,"permission_mode":""}' $B/api/template)" '"ok":true'
chk template-own-effort-kept "$(tr -d ' 
' < data-test-remote/config.json | grep -o '"args":\["--model","haiku","--effort","high"\][^}]*"name":"own-effort2"')" 'haiku'
chk template-picks-delete "$(curl -s --max-time 5 -X POST "${H[@]}" -d '{"name":"picks-tpl"}' $B/api/template_delete)" '"ok":true'
chk archive-unknown-refused "$(code -X POST "${H[@]}" -d '{"sid":999}' $B/api/archive)" '^409$'
# launch templates: name / mode / folder only; command + args are copied by the host
TS=$(curl -s --max-time 8 -X POST "${H[@]}" -d "{\"name\":\"phone-tpl\",\"permission_mode\":\"acceptEdits\",\"cwd\":\"$R\",\"command\":\"calc.exe\",\"args\":[\"--x\"]}" $B/api/template)
chk template-create "$TS" '"ok":true'
CFG=$(cat data-test-remote/config.json)
chk template-saved "$CFG" '"name": "phone-tpl"'
chk template-command-not-from-phone "$(echo "$CFG" | grep -c 'calc.exe')" '^0$'
chk template-command-copied-from-default "$(echo "$CFG" | tr -d ' \n' | grep -o '"command":"[^"]*fake-claude.exe"[^}]*"name":"phone-tpl"')" 'fake-claude'
chk template-listed "$(curl -s --max-time 5 "${H[@]}" $B/api/choices)" '"name":"phone-tpl"'
chk template-outside-folder-refused "$(code -X POST "${H[@]}" -d '{"name":"bad","cwd":"C:/Windows"}' $B/api/template)" '^409$'
chk template-bad-mode-refused "$(code -X POST "${H[@]}" -d '{"name":"bad","permission_mode":"yolo"}' $B/api/template)" '^400$'
chk template-duplicate-refused "$(code -X POST "${H[@]}" -d '{"name":"phone-tpl"}' $B/api/template)" '^409$'
chk template-edit-rename "$(curl -s --max-time 5 -X POST "${H[@]}" -d '{"orig":"phone-tpl","name":"phone-tpl2","permission_mode":"bypassPermissions"}' $B/api/template)" '"ok":true'
CH2=$(curl -s --max-time 5 "${H[@]}" $B/api/choices)
chk template-renamed "$CH2" '"name":"phone-tpl2"'
chk template-old-name-gone "$(echo "$CH2" | grep -c '"name":"phone-tpl"')" '^0$'
chk template-bypass-set "$(echo "$CH2" | grep -o '"name":"phone-tpl2"[^}]*')" '"perm_mode":"bypassPermissions"'
chk template-resave-unchanged "$(curl -s --max-time 5 -X POST "${H[@]}" -d '{"orig":"fake","name":"fake"}' $B/api/template)" '"ok":true'
chk template-order-kept-first "$(tr -d ' 
' < data-test-remote/config.json | grep -o '"name":"[^"]*"' | head -1)" '"name":"fake"'
chk template-in-use-not-deleted "$(code -X POST "${H[@]}" -d '{"name":"fake"}' $B/api/template_delete)" '^409$'
chk template-delete "$(curl -s --max-time 5 -X POST "${H[@]}" -d '{"name":"phone-tpl2"}' $B/api/template_delete)" '"ok":true'
chk template-deleted "$(curl -s --max-time 5 "${H[@]}" $B/api/choices | grep -c 'phone-tpl2')" '^0$'
chk template-unknown-delete-refused "$(code -X POST "${H[@]}" -d '{"name":"nope"}' $B/api/template_delete)" '^409$'
# revoke: that device's key stops working at once
chk revoke "$($C revoke 1)" 'revoked 1'
chk revoked-key-refused "$(code -H "$A" $B/api/sessions)" '^401$'
# off: the port closes
$C remote off >/dev/null; sleep 0.6
chk off-port-closed "$(code $B/)" '^000$'
$C req '{"cmd":"shutdown"}' >/dev/null 2>&1; sleep 0.5; kill $HP 2>/dev/null
[ $fail = 0 ] && echo "ALL PASS (remote e2e)" || echo "SOME FAILED"; exit $fail
