#define _GNU_SOURCE
#include <fcntl.h>
#include <math.h>
#include <pthread.h>
#include <sys/stat.h>
#include <time.h>
#include <unistd.h>

static void *worker(void *arg) {
    int *v = (int *)arg;
    *v = (int)pow(2.0, 3.0);
    return NULL;
}

/* Exercises symbols that frequently regress under glibc 2.17 pinning:
 * stat/lstat/fstat/fstatat (__xstat redirection pre-2.33), fcntl on 32-bit
 * ARM (fcntl64), pthread_create (moved to libc in 2.34), clock_gettime, pow. */
int glibc_abi_probe(void) {
    struct stat st;
    if (stat("/", &st) != 0 || lstat("/", &st) != 0) {
        return 0;
    }
    int fd = open("/dev/null", O_RDONLY);
    if (fd < 0) {
        return 0;
    }
    int ok = (fstat(fd, &st) == 0) && (fstatat(AT_FDCWD, "/dev/null", &st, 0) == 0);
    int flags = fcntl(fd, F_GETFL);
    int dupfd = fcntl(fd, F_DUPFD_CLOEXEC, 0);
    if (dupfd >= 0) {
        close(dupfd);
    } else {
        ok = 0;
    }
    close(fd);
    if (!ok || flags < 0) {
        return 0;
    }
    struct timespec ts;
    if (clock_gettime(CLOCK_MONOTONIC, &ts) != 0) {
        return 0;
    }
    pthread_t th;
    int val = 0;
    if (pthread_create(&th, NULL, worker, &val) != 0) {
        return 0;
    }
    if (pthread_join(th, NULL) != 0 || val != 8) {
        return 0;
    }
    return 1;
}
