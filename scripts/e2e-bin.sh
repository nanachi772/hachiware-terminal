#!/bin/bash
# Shared binary selection for the E2E scripts. Source it, then call use_bins.
#   HACHIWARE_BIN wins when set; otherwise the newest build is used, so a scratch build under target-dev
#   (made while the user's own hosts keep running from target\release) is tested instead of an old image.
# Staleness is checked per executable: host only cares about the host/protocol sources, ui about its own plus them.
pick_bin() {
  local d newest=""
  for d in "$R/target-dev/release" "$R/target/release"; do
    [ -x "$d/hachiware-host.exe" ] || continue
    if [ -z "$newest" ] || [ "$d/hachiware-host.exe" -nt "$newest/hachiware-host.exe" ]; then newest="$d"; fi
  done
  echo "${newest:-$R/target/release}"
}
stale_of() { # stale_of <exe> <sources...> -> prints the newest source newer than that exe, else nothing
  local exe="$1"; shift
  local s out=""
  for s in "$@"; do [ -f "$s" ] && [ "$s" -nt "$exe" ] && out="$s"; done
  echo "$out"
}
use_bins() {
  T=${HACHIWARE_BIN:-$(pick_bin)}
  if [ ! -x "$T/hachiware-host.exe" ]; then echo "FAIL no-built-binaries :: $T (cargo build --release first, or set HACHIWARE_BIN)"; exit 1; fi
  echo "binaries: $T"
  local hs us bad=""
  hs=$(stale_of "$T/hachiware-host.exe" src/bin/host.rs src/usage_api.rs Cargo.toml src/proto.rs src/pty.rs src/vt.rs src/archive.rs src/lib.rs src/mask.rs src/blocks.rs src/links.rs src/tpl.rs)
  [ -x "$T/hachiware.exe" ] && us=$(stale_of "$T/hachiware.exe" src/bin/ui.rs src/usage_api.rs Cargo.toml src/proto.rs src/pty.rs src/vt.rs src/lib.rs src/links.rs src/mask.rs src/img.rs src/tpl.rs)
  if [ -n "$hs" ]; then bad="host ($hs) "; fi
  if [ -n "$us" ]; then bad="${bad}ui ($us)"; fi
  [ -n "$bad" ] && echo "WARN: stale binaries $bad - rebuild before trusting results. Run: cargo build --release"
  return 0
}
# Named pipes allow several instances of the same name: a host left over from an aborted run would answer our
# requests instead of the new one. Stop it first (only a host that answers on THIS test pipe is touched).
stop_stale() {
  local c="$1"
  if "$c" status >/dev/null 2>&1; then
    echo "stopping a leftover host on $HACHIWARE_PIPE"
    "$c" req "{\"cmd\":\"shutdown\"}" >/dev/null 2>&1; sleep 1
  fi
}
