#!/bin/bash
# Build the distribution folder (spec 3.24): the 4 exes + ghostty-vt.dll + install-task.ps1 + INSTALL.md + VERSION.txt, nothing else. No installer.
#   scripts/package.sh [out-dir]      env: TARGET=<cargo target dir> (default target), SKIP_BUILD=1 to package what is already built
cd "$(dirname "$0")/.." || exit 1
T=${TARGET:-target}; OUT=${1:-dist/hachiware}
# keep the builder's user folder out of the shipped exes (panic messages and the PDB path carry it)
export CARGO_ENCODED_RUSTFLAGS="--remap-path-prefix=$(cygpath -w "$USERPROFILE")=~"$'\x1f'"-Clink-arg=/PDBALTPATH:%_PDB%"
if [ -z "${SKIP_BUILD:-}" ]; then cargo build --release --target-dir "$T" || { echo "FAIL build"; exit 1; }; fi
B=$T/release
[ -f "$B/ghostty-vt.dll" ] || cp vendor/ghostty-vt/bin/ghostty-vt.dll "$B/" || { echo "FAIL no ghostty-vt.dll"; exit 1; }
rm -rf "$OUT"; mkdir -p "$OUT" || exit 1
for f in hachiware.exe hachiware-host.exe hachiware-ctl.exe hachiware-agent.exe ghostty-vt.dll; do cp "$B/$f" "$OUT/" || { echo "FAIL missing $B/$f"; exit 1; }; done
cp dist-src/install-task.ps1 dist-src/INSTALL.md "$OUT/"
cp vendor/ghostty-vt/LICENSE "$OUT/LICENSE-ghostty-vt.txt" || { echo "FAIL no ghostty license"; exit 1; }
{ echo "hachiware $(grep -m1 '^version' Cargo.toml | cut -d'"' -f2)  built $(date +%Y-%m-%d)  commit $(git rev-parse --short HEAD 2>/dev/null)"; (cd "$OUT" && sha256sum *.exe *.dll *.ps1 | sed 's/ \*/  /'); } > "$OUT/VERSION.txt"
echo "packaged: $OUT"; ls -l "$OUT"
