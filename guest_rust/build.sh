#!/bin/bash
set -e

echo "Compilando Guest Rust (target: x86_64-unknown-none)..."
cargo build --release

echo "Extraindo binário flat puro (.bin) do arquivo ELF..."
objcopy -O binary target/x86_64-unknown-none/release/guest_rust target/guest.bin

echo "Sucesso! Binário final tem o seguinte tamanho:"
ls -lh target/guest.bin
