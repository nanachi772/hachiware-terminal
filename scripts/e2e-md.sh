#!/bin/bash
# prod114 E2E (offscreen): Markdown in the chat (table, code fence, inline marks). The reply comes from fake-claude ("mdtest").
# Checks the displayed text (markers gone), the selection + Ctrl+C on that block (plain text, no Markdown symbols) and takes the pictures.
cd "$(dirname "$0")/.." || exit 1
R=$(pwd -W); . "$R/scripts/e2e-bin.sh"; use_bins; E=$R/evidence; P=${PFX:-p114}
export HACHIWARE_HOME="$R/data-test-md" HACHIWARE_PIPE=hachiware-test-md
rm -rf data-test-md; mkdir -p data-test-md evidence
cat > data-test-md/config.json <<JSON
{"default_cwd":"$R","summary_source":"local","title_llm":{"url":"","model":""},"templates":[{"name":"fake","command":"$T/fake-claude.exe","args":["--model","sonnet"],"advisor":"opus"}]}
JSON
C="$T/hachiware-ctl.exe"; UI="$T/hachiware.exe"
stop_stale "$C"
"$T/hachiware-host.exe" 2> data-test-md/host.log & HP=$!
trap 'kill $HP 2>/dev/null' EXIT
sleep 1
$C req '{"cmd":"new","name":"md test","template":"fake"}' >/dev/null
$C req '{"cmd":"send","sid":1,"text":"mdtest please"}' >/dev/null; $C watch 8 '"type":"result"' >/dev/null; sleep 0.4
fail=0
chk(){ if echo "$2" | grep -q -- "$3"; then echo "PASS $1"; else echo "FAIL $1 :: $(echo "$2" | head -c 500)"; fail=1; fi; }
nochk(){ if echo "$2" | grep -q -- "$3"; then echo "FAIL $1 :: $(echo "$2" | head -c 500)"; fail=1; else echo "PASS $1"; fi; }
fld(){ echo "$1" | sed "s/.* $2=\([0-9]*\)[ ]*.*/\1/"; }
getv(){ echo "$1" | grep -a "^$2" | head -1 | sed "s/^$2//"; }
RUNS=$($UI --png "$E/$P-0-md.png" --sid 1 --dump-runs 2>&1 | grep -a '^run ')
echo "$RUNS"
RM=$(echo "$RUNS" | grep -a 'key=2 ' | head -1)
[ -n "$RM" ] || { echo "FAIL no-markdown-run"; exit 1; }
X=$(fld "$RM" x); Y=$(fld "$RM" y); H=$(fld "$RM" h)
O=$($UI --png "$E/$P-1-selected.png" --sid 1 --drag $X,$((Y+4)),2000,$((Y+H-4)) --keys-after-drag "Ctrl+C" 2>&1)
TT=$(getv "$O" 'drag-text='); CC=$(getv "$O" 'drag-clip=')
[ -n "$TT" ] && [ "$TT" = "$CC" ] && echo "PASS clipboard-equals-selection" || { echo "FAIL clipboard-equals-selection :: [$TT] [$CC]"; fail=1; }
chk table-header-is-copied "$TT" '名前'; TS=$(echo "$TT" | tr '	' '~'); chk table-cells-tab-separated "$TS" '名前~点数~メモ'; chk table-row-copied "$TS" 'りんご~10~赤い'; nochk no-bar-in-copy "$TT" '│'; nochk no-rule-in-copy "$TT" '─'
chk code-is-copied "$TT" 'println'; chk heading-text "$TT" '結果のまとめ'; chk bullet-mark "$TT" '• 箇条書き一'
nochk no-fence-marks "$TT" '```'; nochk no-bold-marks "$TT" '\*\*'; nochk no-table-pipes-rule "$TT" '|---'; nochk no-heading-hash "$TT" '## '; nochk no-backticks "$TT" '`'
# resize: the table is laid out for THIS frame's width (never the previous one). At a narrow width the cells are cut (shorter run), the copy still has no bars,
# and the same drag copies a table whose every line fits the column.
RN=$($UI --png "$E/$P-2-narrow.png" --sid 1 --w 560 --h 780 --dump-runs 2>&1 | grep -a '^run ' | grep -a 'key=2 ' | head -1)
[ -n "$RN" ] && [ "$(fld "$RN" len)" -lt "$(fld "$RM" len)" ] && echo "PASS narrow-table-is-cut-for-this-width ($(fld "$RN" len) < $(fld "$RM" len))" || { echo "FAIL narrow-table-is-cut-for-this-width :: [$RN] vs [$RM]"; fail=1; }
O=$($UI --png "$E/$P-3-narrow-selected.png" --sid 1 --w 560 --h 780 --drag $(fld "$RN" x),$(( $(fld "$RN" y)+4 )),2000,$(( $(fld "$RN" y)+$(fld "$RN" h)-4 )) --keys-after-drag "Ctrl+C" 2>&1)
TN=$(getv "$O" 'drag-clip='); chk narrow-copy-has-the-cells "$TN" 'りんご'; nochk narrow-copy-has-no-bars "$TN" '│'
# prod116: every closed fence gets a copy button (1280 wide, the real drawing path). Pressing it must put the raw code alone
# on the clipboard - no ``` lines, no language name - and must not disturb the selection copy checked above.
HITS=$($UI --png "$E/$P-4-copy.png" --sid 1 --w 1280 --h 900 --dump-hits 2>&1)
CP=$(echo "$HITS" | grep -a ' md_copy ' | head -1)
[ -n "$CP" ] && echo "PASS code-copy-button-present ($CP)" || { echo "FAIL code-copy-button-present"; fail=1; }
CX=$(echo "$CP" | awk '{print int(($2+$4)/2)}'); CY=$(echo "$CP" | awk '{print int(($3+$5)/2)}')
O=$($UI --png "$E/$P-5-copied.png" --sid 1 --w 1280 --h 900 --click $CX,$CY --dump-clip 2>&1)
chk code-copy-click-ran "$O" 'md_copy'
CCL=$(echo "$O" | grep -a '^after click: clip=' | head -1 | sed 's/^after click: clip=//')
[ "$CCL" = 'fn main() {\n    println!("hi");\n}' ] && echo "PASS code-copy-clipboard-is-the-code" || { echo "FAIL code-copy-clipboard-is-the-code :: [$CCL]"; fail=1; }
case "$CCL" in *'```'*|*rust*) echo "FAIL code-copy-clipboard-has-no-fence-or-language :: [$CCL]"; fail=1;; *) echo "PASS code-copy-clipboard-has-no-fence-or-language";; esac
# the same button does not exist while the fence is still streaming: the partial text is laid out alone (the unit test pins the range rule)
[ $fail = 0 ] && echo "ALL PASS" || echo "SOME FAIL"; exit $fail
