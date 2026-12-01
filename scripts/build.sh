#!/bin/bash
# Release build + put ghostty-vt.dll next to the exes (the exes load it dynamically; static linking is untested).
cd "$(dirname "$0")/.." && cargo build --release && cp vendor/ghostty-vt/bin/ghostty-vt.dll target/release/ && ls -l target/release/*.exe target/release/*.dll
