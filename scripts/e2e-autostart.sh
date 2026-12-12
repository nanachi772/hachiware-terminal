#!/bin/bash
# prod115: remote-server autostart. Off (default) = port closed after a host start; on = port opens by itself after a restart and a
# logon Run entry exists; off again = entry gone. Uses a throwaway Run key (HACHIWARE_RUN_KEY) so the real Windows list is untouched.
cd "$(dirname "$0")/.." || exit 1
R=$(pwd -W); . "$R/scripts/e2e-bin.sh"; use_bins
D=data-test-autostart; KEY='HKCU\Software\HachiwareE2E115'
export HACHIWARE_CTL_FULL=1 HACHIWARE_HOME="$R/$D" HACHIWARE_PIPE=hachiware-test-autostart HACHIWARE_REMOTE_BIND=127.0.0.1 HACHIWARE_RUN_KEY="$KEY"
rm -rf $D; mkdir -p $D; PORT=47631
C="$T/hachiware-ctl.exe"; fail=0
chk(){ if echo "$2" | grep -q -- "$3"; then echo "PASS $1"; else echo "FAIL $1 :: $2"; fail=1; fi; }
code(){ curl -s -o /dev/null -w '%{http_code}' --max-time 3 "$@"; }
runval(){ reg query "$KEY" //v HACHIWARE 2>&1; }
stop_stale "$C"
start(){ "$T/hachiware-host.exe" 2>> $D/host.log & HP=$!; sleep 1.8; }
stop(){ $C req '{"cmd":"shutdown"}' >/dev/null 2>&1; sleep 0.8; kill $HP 2>/dev/null; }
start
chk off-default-port-closed "$(code http://127.0.0.1:$PORT/)" '^000$'
chk off-default-no-run-entry "$(runval >/dev/null 2>&1 && echo present || echo absent)" absent
chk on-api "$($C req '{"cmd":"remote_autostart","enabled":true}')" '"autostart":true'
chk on-port-open "$(code http://127.0.0.1:$PORT/)" '^200$'
chk on-run-entry "$(runval)" 'hachiware.exe'
stop
start   # restart with NO manual remote on
chk restart-port-opens-by-itself "$(code http://127.0.0.1:$PORT/)" '^200$'
chk manual-off-still-works "$($C remote off)" '"running":false'
chk manual-off-port-closed "$(code http://127.0.0.1:$PORT/)" '^000$'
chk manual-on-still-works "$($C remote on)" '"running":true'
chk off-api "$($C req '{"cmd":"remote_autostart","enabled":false}')" '"autostart":false'
chk off-port-closed "$(code http://127.0.0.1:$PORT/)" '^000$'
chk off-run-entry-gone "$(runval >/dev/null 2>&1 && echo present || echo absent)" absent
stop
start
chk off-restart-port-closed "$(code http://127.0.0.1:$PORT/)" '^000$'
stop; reg delete "$KEY" //f >/dev/null 2>&1
[ $fail = 0 ] && echo "ALL PASS (autostart e2e)" || echo "SOME FAILED"; exit $fail
