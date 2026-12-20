#!/usr/bin/env bash
# Cross-build từ Linux (cần: rustup target add x86_64-pc-windows-gnu i686-pc-windows-gnu
# và gói gcc-mingw-w64-x86-64, gcc-mingw-w64-i686). Kết quả nằm trong dist/.
set -euo pipefail
cd "$(dirname "$0")"
cargo build --release --target x86_64-pc-windows-gnu
cargo build --release --target i686-pc-windows-gnu
rm -rf dist && mkdir -p dist
cp target/x86_64-pc-windows-gnu/release/powermenu.exe      dist/powermenu.exe
cp target/x86_64-pc-windows-gnu/release/powermenu_hook.dll dist/powermenu_hook.dll
cp target/i686-pc-windows-gnu/release/powermenu.exe        dist/powermenu32.exe
cp target/i686-pc-windows-gnu/release/powermenu_hook.dll   dist/powermenu_hook32.dll
cp README.md dist/
ls -l dist
