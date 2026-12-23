#include <pthread.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/regset.h>
#include <sys/stack.h>
#include <ucontext.h>

_Static_assert(REG_PC == 1 && REG_nPC == 2 && REG_SP == 17, "V9 registers");
_Static_assert(sizeof(gregset_t) == 21 * 8, "V9 register set");
_Static_assert(STACK_BIAS == 2047 && MINFRAME == 176, "V9 stack");

static void *worker(void *p) { return p; }
static void goodbye(void) { puts("atexit ok"); }

int main(int argc, char **argv, char **envp) {
    if (argc != 3 || strcmp(argv[1], "one") || strcmp(argv[2], "two words"))
        return 11;
    if (envp != argv + argc + 1 || !getenv("CHECK") || strcmp(getenv("CHECK"), "V9"))
        return 12;
    if (atexit(goodbye))
        return 13;

    ucontext_t c;
    if (getcontext(&c))
        return 14;
    if (!c.uc_mcontext.gregs[REG_PC] || !c.uc_mcontext.gregs[REG_SP])
        return 15;
    if ((c.uc_mcontext.gregs[REG_SP] + STACK_BIAS) % 16)
        return 16;

    pthread_t thread;
    void *result;
    if (pthread_create(&thread, NULL, worker, &c) ||
        pthread_join(thread, &result) || result != &c)
        return 17;
    volatile long double x = 3.0L, y = 7.0L;
    if (x * y != 21.0L)
        return 18;
    puts("V9 ABI ok");
    return 0;
}
