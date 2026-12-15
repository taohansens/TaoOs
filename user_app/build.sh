#!/bin/bash
set -e

echo "Compilando programa User-Space (ELF64 estático: x86_64-unknown-none)..."
cargo build --release

echo "ELF64 gerado em:"
ls -lh target/x86_64-unknown-none/release/user_app
