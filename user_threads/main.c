#include <stdio.h>
#include <stdlib.h>
#include <pthread.h>
#include <sched.h>

static pthread_mutex_t lock = PTHREAD_MUTEX_INITIALIZER;
static int contador_compartilhado = 0;

static void *worker_fn(void *arg) {
    int id = *(int *)arg;
    for (int i = 0; i < 3; i++) {
        pthread_mutex_lock(&lock);
        contador_compartilhado += 1;
        printf("[Thread %d] iteracao %d -> contador = %d\n", id, i, contador_compartilhado);
        pthread_mutex_unlock(&lock);

        // Trabalho de CPU leve para testar preempcao pelo Timer PIT + yield
        for (volatile int k = 0; k < 50000; k++) {}
        sched_yield();
    }
    return NULL;
}

int main(void) {
    printf("[user_threads.elf] Iniciando teste real de pthreads no TaoOS!\n");

    pthread_t t1, t2;
    int id1 = 1, id2 = 2;

    if (pthread_create(&t1, NULL, worker_fn, &id1) != 0) {
        printf("[user_threads.elf] Erro ao criar Thread 1!\n");
        return 1;
    }
    if (pthread_create(&t2, NULL, worker_fn, &id2) != 0) {
        printf("[user_threads.elf] Erro ao criar Thread 2!\n");
        return 1;
    }

    pthread_join(t1, NULL);
    pthread_join(t2, NULL);

    printf("[user_threads.elf] Todas as threads finalizadas! Contador final = %d (esperado = 6)\n",
           contador_compartilhado);
    return (contador_compartilhado == 6) ? 0 : 1;
}
