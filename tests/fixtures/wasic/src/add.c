#include <stdint.h>
#include <stdio.h>

int32_t wasi_fmt(char *buf, int32_t n, int32_t a, int32_t b) {
    return snprintf(buf, (size_t)n, "wasic add=%d", (int)(a + b));
}
