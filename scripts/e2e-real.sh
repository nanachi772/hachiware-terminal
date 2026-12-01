#!/bin/bash
# Real Claude Code through the host (uses a little quota: haiku, several short turns). Not part of the fake-claude E2E.
#  1) round trip           2) can_use_tool arrives and "allow" runs the tool
#  3) acceptEdits: a file edit runs with NO prompt       4) "always": updatedPermissions saved by Claude Code (project settings.local.json),
#  5) the same operation afterwards needs NO prompt      6) bypassPermissions: no prompt
cd "$(dirname "$0")/.." || exit 1
R=$(pwd -W); . "$R/scripts/e2e-bin.sh"; use_bins
export HACHIWARE_HOME="$R/data-test-real" HACHIWARE_PIPE=hachiware-test-real HACHIWARE_CTL_FULL=1
rm -rf data-test-real; mkdir -p data-test-real data-test-real/work
echo "{\"default_cwd\":\"$R/data-test-real/work\",\"templates\":[{\"name\":\"real\",\"command\":\"claude\",\"args\":[\"--model\",\"haiku\"]},{\"name\":\"real-edit\",\"command\":\"claude\",\"args\":[\"--model\",\"haiku\"],\"permission_mode\":\"acceptEdits\"},{\"name\":\"real-bypass\",\"command\":\"claude\",\"args\":[\"--model\",\"haiku\"],\"permission_mode\":\"bypassPermissions\"}]}" > data-test-real/config.json
C="$T/hachiware-ctl.exe"; fail=0; W=data-test-real/work
chk(){ if echo "$2" | grep -q -- "$3"; then echo "PASS $1"; else echo "FAIL $1 :: $(echo "$2" | head -c 300)"; fail=1; fi; }
field(){ $C req '{"cmd":"list"}' | grep -ao "\"id\":$1,[^}]*"; }
wait_idle(){ for i in $(seq 1 100); do f=$(field $1); echo "$f" | grep -q '"pending":0' && echo "$f" | grep -q '"state":"waiting"' && return 0; sleep 1; done; return 1; }
wait_pending(){ for i in $(seq 1 100); do field $1 | grep -q '"pending":1' && return 0; sleep 1; done; return 1; }
prompts(){ $C watch 1 | grep -a "\"sid\":$1" | grep -ac '"subtype":"can_use_tool"'; }
send(){ $C req "{\"cmd\":\"send\",\"sid\":$1,\"text\":\"Automated test, no knowledge log needed. $2\"}" >/dev/null; }
stop_stale "$C"
"$T/hachiware-host.exe" 2> data-test-real/host.log & HP=$!
sleep 1
# 1) round trip (session 1, default mode)
$C req '{"cmd":"new","template":"real"}' >/dev/null
send 1 "Reply with exactly: OK"; sleep 1; wait_idle 1
chk real-roundtrip-not-auth-error "$($C watch 1 | grep -a '"sid":1' | grep -ac '"is_error":false')" '^[1-9]'
chk real-roundtrip-no-authfail "$($C watch 1 | grep -ac authentication_failed)" '^0$'
# 2) can_use_tool arrives (default mode) and allow runs the tool
send 1 "Use the Bash tool to run exactly: touch hachiware-real-perm.txt  then reply DONE."; wait_pending 1
chk real-can-use-tool "$(prompts 1)" '^1$'
RID=$($C watch 1 | grep -a '"sid":1' | grep -a '"type":"control_request"' | head -1 | grep -o '"request_id":"[0-9a-f-]\{36\}"' | head -1 | cut -d'"' -f4)
$C req "{\"cmd\":\"answer\",\"sid\":1,\"request_id\":\"$RID\",\"allow\":true,\"input\":{}}" >/dev/null; sleep 1; wait_idle 1
[ -f $W/hachiware-real-perm.txt ] && echo "PASS real-allowed-tool-ran" || { echo "FAIL real-allowed-tool-ran"; fail=1; }
# 3) acceptEdits: Write runs without a prompt
S2=$($C req '{"cmd":"new","template":"real-edit"}' | sed 's/.*"sid":\([0-9]*\).*/\1/')
chk real-mode-reported "$(field $S2)" '"perm_mode":"acceptEdits"'
send $S2 "Use the Write tool to create the file hachiware-edit-test.txt containing the single word hi, then reply DONE."; sleep 1; wait_idle $S2
[ -f $W/hachiware-edit-test.txt ] && echo "PASS real-accept-edits-file-written" || { echo "FAIL real-accept-edits-file-written"; fail=1; }
chk real-accept-edits-no-prompt "$(prompts $S2)" '^0$'
# 4/5) "always": allow + always, then the same operation needs no prompt
S3=$($C req '{"cmd":"new","template":"real"}' | sed 's/.*"sid":\([0-9]*\).*/\1/')
send $S3 "Use the Bash tool to run exactly: touch hachiware-always.txt  then reply DONE."; wait_pending $S3
RID=$($C watch 1 | grep -a "\"sid\":$S3" | grep -a '"type":"control_request"' | head -1 | grep -o '"request_id":"[0-9a-f-]\{36\}"' | head -1 | cut -d'"' -f4)
chk real-suggestion-offered "$($C watch 1 | grep -a "\"sid\":$S3" | grep -ac '"type":"addRules"')" '^[1-9]'
$C req "{\"cmd\":\"answer\",\"sid\":$S3,\"request_id\":\"$RID\",\"allow\":true,\"always\":true,\"input\":{}}" >/dev/null; sleep 1; wait_idle $S3
[ -f $W/hachiware-always.txt ] && echo "PASS real-always-first-run" || { echo "FAIL real-always-first-run"; fail=1; }
chk real-always-rule-saved-by-claude "$(cat $W/.claude/settings.local.json 2>&1)" 'touch hachiware-always.txt'
rm -f $W/hachiware-always.txt; N1=$(prompts $S3)
send $S3 "Use the Bash tool to run exactly: touch hachiware-always.txt  then reply DONE."; sleep 1; wait_idle $S3
[ -f $W/hachiware-always.txt ] && echo "PASS real-always-second-run-ran" || { echo "FAIL real-always-second-run-ran"; fail=1; }
chk real-always-no-second-prompt "$(prompts $S3)" "^$N1\$"
# 6) bypassPermissions
S4=$($C req '{"cmd":"new","template":"real-bypass"}' | sed 's/.*"sid":\([0-9]*\).*/\1/')
send $S4 "Use the Bash tool to run exactly: touch hachiware-bypass.txt  then reply DONE."; sleep 1; wait_idle $S4
[ -f $W/hachiware-bypass.txt ] && echo "PASS real-bypass-ran" || { echo "FAIL real-bypass-ran"; fail=1; }
chk real-bypass-no-prompt "$(prompts $S4)" '^0$'
# 7) a terminal pane on a REAL session closes just as cleanly (no extra Claude quota is used for this)
RT=$($C req "{\"cmd\":\"term_open\",\"sid\":$S4,\"cols\":60,\"rows\":20}" | sed 's/.*"tid":\([0-9]*\).*/\1/')
sleep 1.5
R9=$(timeout 5 $C req "{\"cmd\":\"term_close\",\"tid\":$RT}"); rc=$?
if [ $rc -ne 0 ]; then echo "FAIL real-term-close-no-hang :: exit=$rc (no reply within 5 s)"; fail=1; else chk real-term-close-ok "$R9" '"ok":true'; fi
sleep 1
chk real-term-unlisted-after-close "$($C req '{"cmd":"list"}')" "\"id\":$S4,[^}]*\"terms\":\[\]"
$C req '{"cmd":"shutdown"}' >/dev/null; sleep 0.5; kill $HP 2>/dev/null
exit $fail
