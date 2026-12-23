#include <assert.h>
#include <limits.h>
#include <math.h>
#include <pthread.h>
#include <stdio.h>
#include <sys/regset.h>
#include <ucontext.h>

#if !defined(__illumos__) || !defined(__sun) || !defined(__aarch64__)
#error expected ARM64 illumos
#endif
_Static_assert(CHAR_MIN == 0, "unsigned char");
_Static_assert(REG_SP == 31 && REG_PC == 32, "ARM64 registers");
_Static_assert(sizeof(ucontext_t) == 880, "Braich context");

static __thread int counter = 10;

int add(int value) {
    assert(value > 0);
    printf("C: %d context=%zu\n", value, sizeof(ucontext_t));
    return counter += (int)lround(value);
}
