#!/usr/bin/env bash
# Gera dist/AnyRust.exe e dist/anyrust-server.exe a partir do Linux.
#
# Precisa do alvo x86_64-pc-windows-gnu e do mingw-w64. No Windows, use
# `cargo build --release`: o .cargo/config.toml liga proteções que só o compilador
# da Microsoft tem, como o Control Flow Guard.
set -euo pipefail
cd "$(dirname "$0")/.."

T=x86_64-pc-windows-gnu
# Tira do binário os caminhos desta máquina.
export RUSTFLAGS="${RUSTFLAGS:-} --remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=/cargo --remap-path-prefix=$PWD=/anyrust"
cargo build --release --target "$T" -p anyrust-app -p anyrust-server
mkdir -p dist
cp "target/$T/release/anyrust.exe" dist/AnyRust.exe
cp "target/$T/release/anyrust-server.exe" dist/
if grep -qaF "$HOME/" dist/AnyRust.exe dist/anyrust-server.exe; then
    echo "aviso: ainda há caminhos desta máquina no executável" >&2
fi
ls -lh dist/*.exe
