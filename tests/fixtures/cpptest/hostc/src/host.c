#include <stdio.h>

int host_add(int a, int b) {
    char buf[32];
    return snprintf(buf, sizeof(buf), "%d", a + b) > 0 ? a + b : -1;
}
