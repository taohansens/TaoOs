#!/bin/bash
set -e

echo "Compilando programa C estatico (glibc) em 0x2400000..."
gcc -O2 -static -no-pie -Wl,-Ttext-segment=0x2400000 main.c -o user_c.elf

echo "ELF64 C gerado:"
ls -lh user_c.elf
