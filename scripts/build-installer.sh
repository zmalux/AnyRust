#!/usr/bin/env bash
# Gera dist/AnyRust-Instalador.exe com o AnyRust.exe que estiver em dist/, ou
# com o que for passado. Precisa do NSIS (`apt install nsis`, `choco install nsis`).
set -euo pipefail
cd "$(dirname "$0")/.."
EXE="$(realpath "${1:-dist/AnyRust.exe}")"
OUT="$PWD/dist/AnyRust-Instalador.exe"
mkdir -p dist
command -v cygpath >/dev/null && { EXE="$(cygpath -w "$EXE")"; OUT="$(cygpath -w "$OUT")"; }
VERSION="$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)"
MAKENSIS="$(command -v makensis || echo '/c/Program Files (x86)/NSIS/makensis.exe')"
cd installer
"$MAKENSIS" -V2 -WX "-DVERSION=$VERSION" "-DEXE=$EXE" "-DOUT=$OUT" anyrust.nsi
ls -lh ../dist/AnyRust-Instalador.exe
