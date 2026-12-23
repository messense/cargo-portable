#include <linux/limits.h>
#include <pthread.h>
#include <stdio.h>
#include <time.h>

#ifndef __OHOS__
#error Expected OpenHarmony target
#endif
_Static_assert(sizeof(time_t) == 8, "OpenHarmony uses 64-bit time");

static _Thread_local volatile int slot = 17;
static int started;

__attribute__((constructor)) static void start(void) { started = slot == 17; }
__attribute__((destructor)) static void finish(void) { puts("fini"); }

int swap_slot(int n) {
    int old = slot;
    slot = n;
    return old;
}

int probe(void) {
    struct timespec now;
    return started && clock_gettime(CLOCK_MONOTONIC, &now) == 0;
}

#ifdef STANDALONE
static void *worker(void *p) {
    return swap_slot(73) == 17 && slot == 73 ? p : NULL;
}

int main(void) {
    pthread_t t;
    void *ret = NULL;
    if (!probe() || swap_slot(41) != 17) return 1;
    if (pthread_create(&t, NULL, worker, &t)) return 2;
    if (pthread_join(t, &ret) || ret != &t || slot != 41) return 3;
    puts("C startup time64 pthread TLS ok");
    return 0;
}
#endif
