#include <stdio.h>
#include <string.h>
#include <unistd.h>
#include <arpa/inet.h>
#include <sys/socket.h>

int main(void) {
    printf("[user_http.elf] Subindo Servidor HTTP TCP na porta 80 (Ring 3)...\n");

    int srv = socket(AF_INET, SOCK_STREAM, 0);
    if (srv < 0) {
        printf("[user_http.elf] Erro ao abrir socket!\n");
        return 1;
    }

    struct sockaddr_in addr;
    memset(&addr, 0, sizeof(addr));
    addr.sin_family = AF_INET;
    addr.sin_port = htons(80);
    addr.sin_addr.s_addr = INADDR_ANY;

    if (bind(srv, (struct sockaddr *)&addr, sizeof(addr)) < 0) {
        printf("[user_http.elf] Erro no bind!\n");
        return 1;
    }

    if (listen(srv, 4) < 0) {
        printf("[user_http.elf] Erro no listen!\n");
        return 1;
    }

    printf("[user_http.elf] Aguardando conexao TCP em 10.0.2.15:80...\n");
    int cli = accept(srv, NULL, NULL);
    if (cli < 0) {
        printf("[user_http.elf] Erro no accept!\n");
        return 1;
    }

    char req[512];
    ssize_t n = read(cli, req, sizeof(req) - 1);
    if (n > 0) {
        req[n] = '\0';
        printf("[user_http.elf] Request recebido (%zd bytes)!\n", n);
    }

    const char *resp =
        "HTTP/1.1 200 OK\r\n"
        "Content-Type: application/json\r\n"
        "Connection: close\r\n\r\n"
        "{\"os\":\"TaoOS\",\"ring\":3,\"transport\":\"VirtIO-Net-MMIO\",\"status\":\"online\"}\n";

    ssize_t sent = write(cli, resp, strlen(resp));
    (void)sent;
    close(cli);

    printf("[user_http.elf] Resposta HTTP 200 enviada e conexao encerrada!\n");
    return 0;
}
