ENTRY(_start)

SECTIONS {
    /* Nosso Host injeta o código no endereço 0x10000 */
    . = 0x10000;
    
    .text : {
        /* Força a função _start a ser o exato primeiro byte do arquivo! */
        *(.text.boot)
        *(.text .text.*)
    }

    .rodata : {
        *(.rodata .rodata.*)
    }

    .data : {
        *(.data .data.*)
    }

    .bss : {
        *(.bss .bss.*)
    }

    /DISCARD/ : {
        *(.eh_frame)
        *(.comment)
    }
}
