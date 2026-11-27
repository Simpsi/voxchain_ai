#!/usr/bin/env bash
# Cross-compiles the Windows VST3 on Linux and packs the release ZIP.
#
# Needs: rustup target add x86_64-pc-windows-gnu, rustup component add rust-src,
#        mingw-w64 (x86_64-w64-mingw32-gcc), zip.
# std is rebuilt (-Zbuild-std) so the DLL only imports Windows system libraries
# (no libgcc/libwinpthread next to the plugin).
set -euo pipefail
cd "$(dirname "$0")/.."

VERSION=$(grep -m1 '^version' Cargo.toml | cut -d'"' -f2 | sed 's/\.0$//')
NAME="VoxChain AI ${VERSION}"
OUT=dist

export CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER=x86_64-w64-mingw32-gcc
export CC_x86_64_pc_windows_gnu=x86_64-w64-mingw32-gcc
export CXX_x86_64_pc_windows_gnu=x86_64-w64-mingw32-g++
export AR_x86_64_pc_windows_gnu=x86_64-w64-mingw32-ar
export RUSTC_BOOTSTRAP=1

cargo build --release --lib --target x86_64-pc-windows-gnu -Zbuild-std=std,panic_unwind

DLL=target/x86_64-pc-windows-gnu/release/voxchain.dll
PKG="$OUT/pkg/$NAME"
rm -rf "$PKG"
mkdir -p "$PKG/VoxChain AI.vst3/Contents/x86_64-win" "$PKG/Lizenzen"
cp "$DLL" "$PKG/VoxChain AI.vst3/Contents/x86_64-win/VoxChain AI.vst3"
cp assets/OFL-ChakraPetch.txt assets/OFL-VT323.txt "$PKG/Lizenzen/"
# Windows line endings for Notepad
sed 's/$/\r/' packaging/LIESMICH.txt > "$PKG/LIESMICH.txt"

ZIP="$OUT/VoxChain-AI-${VERSION}-Windows.zip"
rm -f "$ZIP"
(cd "$OUT/pkg" && zip -r -X "../$(basename "$ZIP")" "$NAME" > /dev/null)
echo "fertig: $ZIP"
