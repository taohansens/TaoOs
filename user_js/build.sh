#!/bin/bash
set -e

if [ ! -d "quickjs" ]; then
    echo "Baixando QuickJS (Bellard)..."
    git clone --depth 1 https://github.com/bellard/quickjs.git
fi

echo "Compilando libquickjs.a..."
make -C quickjs libquickjs.a -j$(nproc)

echo "Compilando user_js.elf (QuickJS + main.c estático em 0x2400000)..."
gcc -O2 -s -static -no-pie -Wl,-Ttext-segment=0x2400000 \
    main.c quickjs/libquickjs.a -lm -lpthread \
    -o user_js.elf

echo "ELF64 QuickJS gerado:"
ls -lh user_js.elf
