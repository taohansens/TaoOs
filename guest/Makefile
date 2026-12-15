all: boot.bin

boot.bin: boot.S
	# Usamos o gcc para compilar e fazer o link num formato flat binário puro
	gcc -c -m32 boot.S -o boot.o
	ld -m elf_i386 -Ttext 0x1000 --oformat binary boot.o -o boot.bin

clean:
	rm -f boot.o boot.bin
