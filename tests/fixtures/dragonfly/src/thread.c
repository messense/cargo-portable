#include <errno.h>
#include <pthread.h>
#include <stdlib.h>
#include <string.h>

static __thread int slot = 9;
static int started;

__attribute__((constructor)) static void init(void) {
    started = slot;
}

static void *worker(void *parent_errno) {
    if (slot != 9 || &errno == parent_errno)
        return NULL;
    slot = 83;
    errno = 42;
    return parent_errno;
}

int thread_probe(void) {
    pthread_t thread;
    void *result;
    const char *value = getenv("DFPROBE");
    if (started != 9 || !value || strcmp(value, "guest"))
        return 1;
    slot = 17;
    errno = 33;
    if (pthread_create(&thread, NULL, worker, &errno))
        return 2;
    if (pthread_join(thread, &result))
        return 3;
    if (result != &errno || slot != 17 || errno != 33)
        return 4;
    return 0;
}
