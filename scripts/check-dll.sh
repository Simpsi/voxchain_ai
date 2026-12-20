#!/usr/bin/env bash
# Checks the Windows plugin DLL:
#  - it imports only Windows system DLLs, no MinGW runtime (libgcc_s, libwinpthread, libstdc++),
#    which would have to sit next to the plugin and is not there on the user's PC
#  - it exports the three VST3 entry points GetPluginFactory, InitDll and ExitDll
#
#   scripts/check-dll.sh "dist/pkg/VoxChain AI 1.3/VoxChain AI.vst3/Contents/x86_64-win/VoxChain AI.vst3"
set -euo pipefail

DLL=${1:?usage: check-dll.sh <dll>}
OBJDUMP=${OBJDUMP:-x86_64-w64-mingw32-objdump}

DUMP=$("$OBJDUMP" -p "$DLL")
IMPORTS=$(sed -n 's/^[[:space:]]*DLL Name: //p' <<<"$DUMP" | sort -fu)
EXPORTS=$(sed -n '/^\[Ordinal\/Name Pointer\] Table/,/^$/p' <<<"$DUMP")

echo "Importierte DLLs:" $IMPORTS
if grep -Eiq '^(libgcc|libwinpthread|libstdc\+\+)' <<<"$IMPORTS"; then
    echo "FEHLER: Die DLL braucht MinGW-Laufzeit-DLLs:" >&2
    grep -Ei '^(libgcc|libwinpthread|libstdc\+\+)' <<<"$IMPORTS" >&2
    exit 1
fi
for SYMBOL in GetPluginFactory InitDll ExitDll; do
    if ! grep -Eq "\][[:space:]]+${SYMBOL}\$" <<<"$EXPORTS"; then
        echo "FEHLER: Export $SYMBOL fehlt" >&2
        exit 1
    fi
done
echo "DLL ok: nur System-DLLs, Exporte GetPluginFactory, InitDll, ExitDll"
