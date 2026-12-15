#include <stdio.h>
#include <stdlib.h>

int main(void) {
    printf("[user_c.elf] Ola do C real (glibc + printf) rodando no TaoOS em Ring 3!\n");

    // Testa alocacao dinamica via malloc/free da libc (usa sys_brk / sys_mmap)
    int *dados = (int *)malloc(4 * sizeof(int));
    if (!dados) {
        printf("[user_c.elf] Falha no malloc!\n");
        return 1;
    }

    dados[0] = 10;
    dados[1] = 20;
    dados[2] = 30;
    dados[3] = dados[0] + dados[1] + dados[2];

    printf("[user_c.elf] malloc() OK! Soma = %d\n", dados[3]);
    free(dados);

    return 0;
}
