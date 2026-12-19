#!/bin/bash
set -e

echo "Compilando user_http.elf (Servidor HTTP C em Ring 3, 0x2400000)..."
gcc -O2 -s -static -no-pie -Wl,-Ttext-segment=0x2400000 \
    main.c -o user_http.elf

echo "ELF64 gerado:"
ls -lh user_http.elf
