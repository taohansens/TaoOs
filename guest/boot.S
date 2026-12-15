.code16
.global _start

_start:
    /* Inicializar Registradores para Segurança */
    cli
    xor %ax, %ax
    mov %ax, %ds
    mov %ax, %es
    mov %ax, %ss

    /* Porta COM1 = 0x3f8 */
    mov $0x3f8, %dx

    /* Imprimir T */
    mov $'T', %al
    out %al, %dx

    /* Imprimir a */
    mov $'a', %al
    out %al, %dx

    /* Imprimir o */
    mov $'o', %al
    out %al, %dx

    /* Imprimir W */
    mov $'W', %al
    out %al, %dx

    /* Imprimir o */
    mov $'o', %al
    out %al, %dx

    /* Imprimir r */
    mov $'r', %al
    out %al, %dx

    /* Imprimir k */
    mov $'k', %al
    out %al, %dx

    /* Imprimir e */
    mov $'e', %al
    out %al, %dx

    /* Imprimir r */
    mov $'r', %al
    out %al, %dx

    /* Imprimir \n */
    mov $'\n', %al
    out %al, %dx

    /* Parar execução e sair para o Host (VM Exit) */
    hlt
