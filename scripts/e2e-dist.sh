#!/bin/bash
# Distribution E2E (spec 3.24): package into a scratch folder, then prove the folder is self-contained by running the host + ctl + ui FROM it,
# and that the task script parses, dry-runs (changes nothing) and refuses a folder without the host. Never registers a real task.
#   env: TARGET=<cargo target dir> (default target), SKIP_BUILD=1
cd "$(dirname "$0")/.." || exit 1
R=$(pwd -W); D=$R/data-test-dist; fail=0
chk(){ if echo "$2" | grep -q -- "$3"; then echo "PASS $1"; else echo "FAIL $1 :: $(echo "$2" | head -c 220)"; fail=1; fi; }
wp(){ echo "$1" | sed 's#/#\\#g'; }
rm -rf "$D"; mkdir -p "$D"
export TARGET=${TARGET:-target}
bash scripts/package.sh "$D/pkg" > "$D/package.log" 2>&1 || { echo "FAIL package :: $(tail -3 "$D/package.log")"; exit 1; }
for f in hachiware.exe hachiware-host.exe hachiware-ctl.exe hachiware-agent.exe ghostty-vt.dll install-task.ps1 INSTALL.md VERSION.txt LICENSE-ghostty-vt.txt; do chk "dist-has-$f" "$(ls "$D/pkg")" "^$f\$"; done
chk dist-has-nothing-else "$(ls "$D/pkg" | wc -l)" '^9$'
chk dist-version-lists-hashes "$(cat "$D/pkg/VERSION.txt")" 'hachiware-host.exe'
chk dist-no-test-stubs "$(ls "$D/pkg" | grep -ac fake)" '^0$'
export HACHIWARE_HOME="$D/home" HACHIWARE_PIPE=hachiware-test-dist; mkdir -p "$D/home"
echo "{\"default_cwd\":\"$R\",\"summary_source\":\"local\"}" > "$D/home/config.json"
C="$D/pkg/hachiware-ctl.exe"
if "$C" status >/dev/null 2>&1; then "$C" req '{"cmd":"shutdown"}' >/dev/null 2>&1; sleep 1; fi
"$D/pkg/hachiware-host.exe" 2> "$D/host.log" & HP=$!; sleep 1.5
chk dist-host-answers-ctl "$("$C" status 2>&1)" 'ok\|true\|sessions'
OUT=$("$D/pkg/hachiware.exe" --png "$D/ui.png" --archive "" --dump-arch 2>&1)
chk dist-ui-renders-from-dist "$OUT" '^arch q="" count=0 sel=None top=0'
# prod60: no voice model in this fresh home -> the app is up (above) and it fetched nothing on its own (the model is only fetched after the user agrees; the mic click itself is covered in e2e-ui, which has a session)
if [ ! -e "$D/home/voice" ]; then echo "PASS dist-voice-nothing-fetched-on-startup"; else echo "FAIL dist-voice-nothing-fetched-on-startup :: $(ls "$D/home/voice")"; fail=1; fi
chk dist-empty-archive-not-an-error "$(echo "$OUT" | grep -ac '^arch-err')" '^0$' # an empty archive is not the same as "the host is away"
if [ -s "$D/ui.png" ]; then echo "PASS dist-ui-wrote-png"; else echo "FAIL dist-ui-wrote-png"; fail=1; fi
# --- prod16b: the whole archive flow (一覧 → 検索 → 開く) using ONLY the files in the distribution folder. Records are appended AFTER the host
# started, so its start-up masking pass has not touched them: what the UI shows must still be masked (3.16). The report link is a real file here.
echo "# サンプル報告書" > "$D/home/report-sample.md"
AD=$(echo "$D/home" | sed 's#\\#/#g')
printf '%s\n' "{\"title\":\"配布テスト README\",\"cwd\":\"$AD\",\"branch\":\"main\",\"first_prompt\":\"READMEに使い方を書いて。key sk-ant-api03-ZzzZzzZzzZzzZzzZzzZzzZzzZzz を使う\",\"started\":\"2026-11-25 10:00:00\",\"ended\":\"2026-11-25 10:30:00\",\"summary\":\"配布の確認\",\"links\":[\"$AD/report-sample.md\"]}" >> "$D/home/archive.jsonl"
printf '%s\n' "{\"title\":\"別プロジェクト\",\"cwd\":\"C:/other/proj\",\"branch\":\"dev\",\"first_prompt\":\"設計を見て\",\"started\":\"2026-11-26 09:00:00\",\"ended\":\"2026-11-26 09:20:00\",\"links\":[]}" >> "$D/home/archive.jsonl"
OUT=$("$C" archive 2>&1)
chk ctl-archive-lists-both "$(echo "$OUT" | grep -ac '配布テスト README\|別プロジェクト')" '^2$'
chk ctl-archive-newest-first "$(echo "$OUT" | head -1)" '別プロジェクト'
chk ctl-archive-search-narrows "$("$C" archive readme main 2>&1)" '配布テスト README'
if "$C" archive zzz-nomatch > "$D/ctl-none.txt" 2>&1 && [ ! -s "$D/ctl-none.txt" ]; then echo "PASS ctl-archive-no-match-exits-cleanly"; else echo "FAIL ctl-archive-no-match-exits-cleanly :: $(head -c 200 "$D/ctl-none.txt")"; fail=1; fi
OUT=$("$D/pkg/hachiware.exe" --png "$D/ui-arch.png" --archive "readme" --arch-pick 1 --dump-arch 2>&1)
chk dist-archive-open-shows-the-record "$OUT" '^arch-detail title=配布テスト README | cwd=.* | prompt=READMEに使い方を書いて。.* | links=1'
chk dist-archive-secret-masked-in-view "$OUT" '\[MASKED\]'
if echo "$OUT" | grep -aq 'ZzzZzz'; then echo "FAIL dist-archive-secret-not-shown :: key leaked"; fail=1; else echo "PASS dist-archive-secret-not-shown"; fi
# the report link opens through the same hit + do_act path the window uses (HACHIWARE_NO_OPEN reports it instead of launching an editor)
HITS=$("$D/pkg/hachiware.exe" --png "$D/ui-arch-hits.png" --archive "readme" --arch-pick 1 --dump-hits 2>&1)
XY=$(echo "$HITS" | grep -a "open .*report-sample.md\$" | head -1 | awk '{printf "%d,%d", int(($2+$4)/2), int(($3+$5)/2)}')
OUT=$(HACHIWARE_NO_OPEN=1 "$D/pkg/hachiware.exe" --png "$D/ui-arch-click.png" --archive "readme" --arch-pick 1 --click "$XY" 2>&1)
chk dist-archive-link-opens "$OUT" 'opened .*report-sample.md'
# 3.16 on the LIST view too: a record whose TITLE holds a key (appended after the host started, so nothing pre-masked it) must arrive masked.
printf '%s\n' "{\"title\":\"秘密の混ざった記録 key sk-ant-api03-YyyYyyYyyYyyYyyYyyYyyYyy\",\"cwd\":\"$AD\",\"branch\":\"main\",\"first_prompt\":\"x\",\"started\":\"2026-11-26 11:00:00\",\"ended\":\"2026-11-26 11:10:00\",\"links\":[]}" >> "$D/home/archive.jsonl"
OUT=$("$D/pkg/hachiware.exe" --png "$D/ui-arch-masked-list.png" --archive "" --dump-arch 2>&1)
chk archive-list-view-masks-secrets "$(echo "$OUT" | grep -a '^arch-row')" '\[MASKED\]'
if echo "$OUT" | grep -aq 'YyyYyy'; then echo "FAIL archive-list-secret-not-shown :: key leaked in the list"; fail=1; else echo "PASS archive-list-secret-not-shown"; fi
"$C" req '{"cmd":"shutdown"}' >/dev/null 2>&1; sleep 0.5; kill $HP 2>/dev/null
# 3.13: with no host answering, the archive screen must say THAT (not pretend there are no records) and still write its picture.
OUT=$("$D/pkg/hachiware.exe" --png "$D/ui-arch-nohost.png" --archive "" --dump-arch 2>&1)
chk archive-says-the-host-is-away "$OUT" '^arch-err'
if [ -s "$D/ui-arch-nohost.png" ]; then echo "PASS archive-renders-without-a-host"; else echo "FAIL archive-renders-without-a-host :: no png"; fail=1; fi
# prod16fix2: start ONLY the UI (a real window, no host started by hand) on its own pipe/home: it must bring the host up from the same folder.
( export HACHIWARE_HOME="$D/home-auto" HACHIWARE_PIPE=hachiware-test-dist-auto; mkdir -p "$HACHIWARE_HOME"
  if "$C" status >/dev/null 2>&1; then echo "FAIL ui-autostart-precondition :: a host already answers on the auto pipe"; exit 1; fi
  "$D/pkg/hachiware.exe" & UP=$!; ok=0
  for i in 1 2 3 4 5 6 7 8; do sleep 1; if "$C" status 2>/dev/null | grep -q '"ok":true'; then ok=1; break; fi; done
  kill $UP 2>/dev/null; "$C" req '{"cmd":"shutdown"}' >/dev/null 2>&1; sleep 1
  if [ $ok = 1 ] && ! "$C" status >/dev/null 2>&1; then echo "PASS dist-ui-alone-starts-the-host"; else echo "FAIL dist-ui-alone-starts-the-host :: ok=$ok"; exit 1; fi ) || fail=1
# prod28: the UI and the host are GUI-subsystem exes (PE Subsystem=2): started from a shortcut / the logon task they never open a console window
for X in hachiware hachiware-host; do chk "pe-gui-subsystem-$X" "$(powershell -NoProfile -Command "\$b=[IO.File]::ReadAllBytes('$(wp "$D/pkg/$X.exe")'); \$o=[BitConverter]::ToInt32(\$b,0x3c)+24+68; [BitConverter]::ToUInt16(\$b,\$o)")" '^2$'; done
P=$D/pkg/install-task.ps1
chk task-script-parses "$(powershell -NoProfile -Command "\$e=\$null; [void][Management.Automation.Language.Parser]::ParseFile('$(wp "$P")',[ref]\$null,[ref]\$e); if(\$e.Count){\$e|Out-String}else{'PARSE-OK'}")" 'PARSE-OK'
chk task-script-ascii-only "$(LC_ALL=C grep -c -P '[^\x00-\x7F]' "$P")" '^0$'
OUT=$(powershell -NoProfile -ExecutionPolicy Bypass -File "$(wp "$P")" -DryRun 2>&1)
chk task-dryrun-lists-trigger "$OUT" 'DRYRUN trigger  at logon'; chk task-dryrun-points-at-the-host "$OUT" 'hachiware-host.exe'
OUT=$(powershell -NoProfile -ExecutionPolicy Bypass -File "$(wp "$P")" -DryRun -Remove 2>&1); chk task-remove-dryrun "$OUT" 'DRYRUN remove task HachiwareHost'
mkdir -p "$D/empty"; cp "$P" "$D/empty/"
OUT=$(powershell -NoProfile -ExecutionPolicy Bypass -File "$(wp "$D/empty/install-task.ps1")" -DryRun 2>&1); chk task-script-refuses-folder-without-host "$OUT" 'hachiware-host.exe not found'
mkdir -p "$D/it's"; cp "$P" "$D/it's/"; : > "$D/it's/hachiware-host.exe"
OUT=$(powershell -NoProfile -ExecutionPolicy Bypass -File "$(wp "$D/it's/install-task.ps1")" -DryRun 2>&1); chk task-dryrun-doubles-a-quote-in-the-path "$OUT" "it''s.hachiware-host.exe'"
chk no-real-task-was-registered "$(powershell -NoProfile -Command "(Get-ScheduledTask -TaskName HachiwareHost -ErrorAction SilentlyContinue | Measure-Object).Count")" '^0$'
echo "dist: $([ $fail -eq 0 ] && echo ALL-PASS || echo HAS-FAIL)"; exit $fail
