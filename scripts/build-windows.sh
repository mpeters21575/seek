#!/usr/bin/env bash
# Build Seek for Windows from macOS: installer (NSIS) + portable zip, into dist/.
# Needs: brew install rustup mingw-w64 nsis; rustup target add x86_64-pc-windows-gnu;
#        cargo install tauri-cli --version "^2"
set -euo pipefail
cd "$(dirname "$0")/.."
export PATH="/opt/homebrew/opt/rustup/bin:$HOME/.cargo/bin:$PATH"
# makensis from Homebrew crashes (std::bad_alloc) when no locale is set.
export LANG="${LANG:-en_US.UTF-8}" LC_ALL="${LC_ALL:-en_US.UTF-8}"

(cd crates/seek-app && cargo tauri build --target x86_64-pc-windows-gnu --bundles nsis)

out=target/x86_64-pc-windows-gnu/release
version=$(python3 -c "import json;print(json.load(open('crates/seek-app/tauri.conf.json'))['version'])")
# Clear old outputs first (macOS is case-insensitive: seek.exe == Seek.exe).
mkdir -p dist/windows
rm -f dist/windows/*.exe dist/windows/*.dll dist/Seek-windows-x64.zip
cp "$out/bundle/nsis/Seek_${version}_x64-setup.exe" dist/
cp "$out/Seek.exe" "$out/WebView2Loader.dll" dist/windows/
(cd dist/windows && zip -q ../Seek-windows-x64.zip Seek.exe WebView2Loader.dll)
ls -la dist
