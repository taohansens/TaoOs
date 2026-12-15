#!/bin/bash
set -e

echo "Compilando user_threads.elf (C + pthreads estático em 0x2400000)..."
gcc -O2 -s -static -no-pie -Wl,-Ttext-segment=0x2400000 \
    main.c -lpthread -o user_threads.elf

echo "ELF64 gerado:"
ls -lh user_threads.elf
