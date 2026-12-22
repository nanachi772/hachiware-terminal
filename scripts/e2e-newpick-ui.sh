#!/bin/bash
# prod127 / prod130: the PC's "＋ 選ぶ" popup: 司令塔 / permission / model / effort (low..max) are separate picks, 作成 sends them as one request, the host makes the session accordingly.
# The popup is rendered offscreen with --agent-menu --np <picks>; 作成 is clicked through --click (the same do_act the real mouse runs) against a real host + fake Claude.
# (A real-window click needs an interactive desktop - see e2e-window.sh; this machine's tool session is headless.)
cd "$(dirname "$0")/.." || exit 1
R=$(pwd -W); . "$R/scripts/e2e-bin.sh"; use_bins
export HACHIWARE_CTL_FULL=1 HACHIWARE_HOME="$R/data-test-np127" HACHIWARE_PIPE=hachiware-test-np127
export HACHIWARE_AGY="$T/fake-cli.exe"
W="$(cd "${TMPDIR:-/tmp}" && pwd -W)/hachiware-e2e-np127-work"; rm -rf data-test-np127 "$W"; mkdir -p data-test-np127 "$W" evidence
C="$T/hachiware-ctl.exe"; fail=0
chk(){ if echo "$2" | grep -aq -- "$3"; then echo "PASS $1"; else echo "FAIL $1 :: $(echo "$2" | head -c 500)"; fail=1; fi; }
cat > "$HACHIWARE_HOME/config.json" <<JSON
{"workers":{"enabled":["claude","opencode","codex","antigravity"]},"default_cwd":"$W","summary_source":"local","title_llm":{"url":"","model":""},"templates":[{"name":"標準","command":"$T/fake-claude.exe","args":["--model","sonnet"],"advisor":"opus"}]}
JSON
stop_stale "$C"
"$T/hachiware-host.exe" 2> data-test-np127/host.log & HP=$!; sleep 1.2
pj(){ node -e 'const l=JSON.parse(require("fs").readFileSync(0,"utf8"));const s=l.sessions.find(x=>x.id==process.argv[1]);console.log(s?JSON.stringify([s.agent,s.orch,s.perm_mode,s.model,s.effort]):"none")' "$1"; }
click_go(){ # click_go <np> -> prints the sid the host gave the new session (sessions are numbered in order)
  local H; H=$("$T/hachiware.exe" --png data-test-np127/m.png --agent-menu --np "$1" "${@:3}" --dump-hits 2>&1)
  echo "$H" | grep -a '^hit' > data-test-np127/hits-$2.txt
  local c; c=$(echo "$H" | grep -a '^hit .* new_go$' | head -1 | awk '{printf "%d,%d", int(($2+$4)/2), int(($3+$5)/2)}')
  [ -z "$c" ] && { echo "FAIL no-new_go-region"; fail=1; return; }
  "$T/hachiware.exe" --png data-test-np127/m2.png --agent-menu --np "$1" "${@:3}" --click "$c" 2>&1 | grep -a "click" ; sleep 1.5
}
# the switches exist for Claude and vanish for the other CLIs
H1=$("$T/hachiware.exe" --png data-test-np127/m.png --agent-menu --np 0,0,0,0 --dump-hits 2>&1); chk claude-has-orch-switch "$H1" 'new_orch_tog'; chk six-effort-rows-default-plus-five "$(echo "$H1" | grep -ac 'new_eff ')" '^6$'
chk popup-order-orch-perm-model-effort "$(echo "$H1" | grep -a '^hit' | grep -ao 'new_orch_tog\|new_perm 0\|new_mk 0\|new_eff 0' | tr '
' ' ')" 'new_orch_tog new_perm 0 new_mk 0 new_eff 0'
H2=$("$T/hachiware.exe" --png data-test-np127/m.png --agent-menu --np 2,0,0,0 --dump-hits 2>&1); chk opencode-has-no-orch-switch "$(echo "$H2" | grep -ac 'new_orch_tog')" '^0$'; chk opencode-has-no-effort-rows "$(echo "$H2" | grep -ac 'new_eff ')" '^0$'
chk five-model-rows "$(echo "$H1" | grep -ac 'new_mk ')" '^5$'; chk three-permission-rows "$(echo "$H1" | grep -ac 'new_perm ')" '^3$'
# combination 1: OpenCode + 全部自動;  2: Claude Opus + 司令塔 + 全部自動;  3: Claude Opus + 毎回確認 + 慎重
click_go 2,2,0,0 c1; L=$($C req '{"cmd":"list"}'); chk combo-opencode-bypass "$(echo "$L" | pj 1)" '\["opencode",false,"bypassPermissions","",""' # prod138: no forced model any more - the session's model stays empty (= the CLI's own setting)
click_go 1,2,1,0 c2; L=$($C req '{"cmd":"list"}'); chk combo-opus-orch-bypass "$(echo "$L" | pj 2)" '\["claude",true,"bypassPermissions","opus"'
click_go 1,0,0,2 c3; L=$($C req '{"cmd":"list"}'); chk combo-opus-careful-ask "$(echo "$L" | pj 3)" '\["claude",false,"default","opus","medium"\]'
click_go 0,1,0,0 c4; L=$($C req '{"cmd":"list"}'); chk combo-sonnet-accept-edits "$(echo "$L" | pj 4)" '\["claude",false,"acceptEdits","sonnet"'
# prod130: every effort level reaches the session (fake claude echoes --effort); "既定" sends none
click_go 0,0,0,4 c5; L=$($C req '{"cmd":"list"}'); chk effort-xhigh "$(echo "$L" | pj 5)" '\["claude",false,"default","sonnet","xhigh"\]'
click_go 0,0,0,5 c6; L=$($C req '{"cmd":"list"}'); chk effort-max "$(echo "$L" | pj 6)" '\["claude",false,"default","sonnet","max"\]'
click_go 0,0,0,1 c7; L=$($C req '{"cmd":"list"}'); chk effort-low "$(echo "$L" | pj 7)" '\["claude",false,"default","sonnet","low"\]'
click_go 0,0,0,0 c8; L=$($C req '{"cmd":"list"}'); chk effort-default-is-none "$(echo "$L" | pj 8)" '\["claude",false,"default","sonnet",""\]'
# prod141: Antigravity through the popup's own 作成: the chosen id is what the session runs with; nothing chosen = no model
$C req '{"cmd":"config_get"}' >/dev/null; for i in $(seq 1 60); do $C req '{"cmd":"config_get"}' | grep -aq gemini-4-neon-xhigh && break; sleep 1; done
click_go 4,0,0,0 a1 --np-agy gemini-4-neon-xhigh; L=$($C req '{"cmd":"list"}'); chk agy-picked-id "$(echo "$L" | pj 9)" '\["antigravity",false,"default","gemini-4-neon-xhigh",""\]'
click_go 4,0,0,0 a2; L=$($C req '{"cmd":"list"}'); chk agy-nothing-picked "$(echo "$L" | pj 10)" '\["antigravity",false,"default","",""\]'
# end it and resume: the same id again (fake agy echoes the --model it got)
turns(){ $C req '{"cmd":"list"}' | grep -ao "\"id\":$1,[^}]*\"turns\":[0-9]*" | grep -ao '"turns":[0-9]*' | cut -d: -f2; }
say(){ $C req "{\"cmd\":\"send\",\"sid\":9,\"text\":\"$1\"}" >/dev/null; for i in $(seq 1 20); do [ "$(turns 9)" -ge "$2" ] 2>/dev/null && break; sleep 1; done; $C watch 2 'NEVER-MATCHES' 2>/dev/null | grep -a "agy says: $1 "; }
chk agy-before-resume "$(say one 1)" 'model=gemini-4-neon-xhigh\]'
$C req '{"cmd":"kill","sid":9}' >/dev/null; sleep 1.5; chk agy-resume-accepted "$($C req '{"cmd":"resume","sid":9}')" '"ok":true'; sleep 1
chk agy-after-resume "$(say two 2)" 'model=gemini-4-neon-xhigh\]'
$C req '{"cmd":"shutdown"}' >/dev/null; sleep 1; kill $HP 2>/dev/null
echo "$([ $fail -eq 0 ] && echo ALL PASS || echo SOME FAILED) (new-session popup 127/130)"; exit $fail
