/* cargo-portable passes -D__GLIBC_MINOR__=<target minor>. 32-bit targets
 * from glibc 2.34 build with 64-bit time_t, so stat, fcntl and clock_gettime
 * bind to the *_time64 entry points added in 2.34. */
#if defined(__GLIBC_MINOR__) && __GLIBC_MINOR__ >= 34 && (defined(__i386__) || defined(__arm__))
#define _FILE_OFFSET_BITS 64
#define _TIME_BITS 64
#endif
#define _GNU_SOURCE
#include <dlfcn.h>
#include <errno.h>
#include <fcntl.h>
#include <math.h>
#include <pthread.h>
#include <semaphore.h>
#include <signal.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/stat.h>
#include <sys/sysmacros.h>
#include <time.h>
#include <unistd.h>

static void *worker(void *arg) {
    int *v = (int *)arg;
    *v = (int)pow(2.0, 3.0);
    return NULL;
}

/* Before 2.33 the headers turn these into __xstat, __lxstat, __fxstat,
 * __fxstatat and __xmknod(at) calls (libc_nonshared.a's wrappers); from 2.33
 * they are libc symbols of their own. The *64 forms take the same path; they
 * are glibc-only, since musl 1.2.4 removed them. */
static int stat_probe(void) {
    struct stat st;
    if (stat("/", &st) != 0 || !S_ISDIR(st.st_mode) || lstat("/", &st) != 0) {
        return 0;
    }
#ifdef __GLIBC__
    struct stat64 st64;
    if (stat64("/", &st64) != 0 || lstat64("/", &st64) != 0 || st64.st_ino != st.st_ino) {
        return 0;
    }
#endif
    int fd = open("/dev/null", O_RDONLY);
    if (fd < 0) {
        return 0;
    }
    int ok = fstat(fd, &st) == 0 && S_ISCHR(st.st_mode) &&
             fstatat(AT_FDCWD, "/dev/null", &st, 0) == 0;
#ifdef __GLIBC__
    ok = ok && fstat64(fd, &st64) == 0 && fstatat64(AT_FDCWD, "/dev/null", &st64, 0) == 0 &&
         st64.st_rdev == st.st_rdev;
#endif
    /* fcntl is fcntl64 on 32-bit ARM, and __fcntl_time64 with 64-bit time. */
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
    /* A FIFO needs no privileges; mknod on an existing path fails with
     * EEXIST either way, which still resolves the symbol. */
    char dir[] = "/tmp/cpprobeXXXXXX";
    if (mkdtemp(dir) == NULL) {
        return 0;
    }
    int dfd = open(dir, O_RDONLY | O_DIRECTORY);
    ok = dfd >= 0 && mknodat(dfd, "fifo", S_IFIFO | 0600, 0) == 0 &&
         fstatat(dfd, "fifo", &st, AT_SYMLINK_NOFOLLOW) == 0 && S_ISFIFO(st.st_mode) &&
         mknod(dir, S_IFIFO | 0600, makedev(0, 0)) != 0;
    if (dfd >= 0) {
        unlinkat(dfd, "fifo", 0);
        close(dfd);
    }
    rmdir(dir);
    return ok;
}

static pthread_once_t once = PTHREAD_ONCE_INIT;
static pthread_key_t key;
static int once_runs;

static void init_once(void) {
    once_runs++;
}

/* Every libpthread function moved to libc in 2.34 under a new GLIBC_2.34
 * version; before that the link needs libpthread. dlsym (libdl) and
 * timer_create and shm_open (librt) moved the same way. */
static int thread_probe(void) {
    pthread_t th;
    int val = 0;
    if (pthread_create(&th, NULL, worker, &val) != 0 || pthread_join(th, NULL) != 0 || val != 8) {
        return 0;
    }
    if (pthread_once(&once, init_once) != 0 || pthread_once(&once, init_once) != 0 || once_runs != 1) {
        return 0;
    }
    if (pthread_key_create(&key, NULL) != 0 || pthread_setspecific(key, &val) != 0 ||
        pthread_getspecific(key) != &val || pthread_key_delete(key) != 0) {
        return 0;
    }
    pthread_mutexattr_t ma;
    pthread_mutex_t m;
    if (pthread_mutexattr_init(&ma) != 0 || pthread_mutexattr_settype(&ma, PTHREAD_MUTEX_RECURSIVE) != 0 ||
        pthread_mutex_init(&m, &ma) != 0 || pthread_mutex_lock(&m) != 0 || pthread_mutex_trylock(&m) != 0) {
        return 0;
    }
    pthread_mutex_unlock(&m);
    pthread_mutex_unlock(&m);
    pthread_mutex_destroy(&m);
    pthread_mutexattr_destroy(&ma);
    pthread_rwlock_t rw = PTHREAD_RWLOCK_INITIALIZER;
    if (pthread_rwlock_rdlock(&rw) != 0 || pthread_rwlock_unlock(&rw) != 0) {
        return 0;
    }
    pthread_mutex_t cm = PTHREAD_MUTEX_INITIALIZER;
    pthread_cond_t cv = PTHREAD_COND_INITIALIZER;
    struct timespec until;
    clock_gettime(CLOCK_REALTIME, &until);
    pthread_mutex_lock(&cm);
    int r = pthread_cond_timedwait(&cv, &cm, &until);
    pthread_mutex_unlock(&cm);
    if (r != ETIMEDOUT) {
        return 0;
    }
    sem_t sem;
    int sv = -1;
    if (sem_init(&sem, 0, 1) != 0 || sem_trywait(&sem) != 0 || sem_getvalue(&sem, &sv) != 0 || sv != 0) {
        return 0;
    }
    sem_destroy(&sem);
#ifdef __GLIBC__
    /* Static musl's dlsym always fails. */
    if (dlsym(RTLD_DEFAULT, "malloc") == NULL) {
        return 0;
    }
#endif
    timer_t timer;
    struct sigevent sev;
    memset(&sev, 0, sizeof sev);
    sev.sigev_notify = SIGEV_NONE;
    if (timer_create(CLOCK_MONOTONIC, &sev, &timer) != 0 || timer_delete(timer) != 0) {
        return 0;
    }
    /* Only resolving shm_open matters: /dev/shm may be missing in a chroot. */
    int shm = shm_open("/cargo-portable-probe", O_RDWR | O_CREAT | O_EXCL, 0600);
    if (shm >= 0) {
        close(shm);
        shm_unlink("/cargo-portable-probe");
    }
    return 1;
}

static int time_probe(void) {
#if defined(_TIME_BITS)
    if (sizeof(time_t) != 8) {
        return 0;
    }
#endif
    struct timespec ts;
    if (clock_gettime(CLOCK_MONOTONIC, &ts) != 0 || clock_gettime(CLOCK_REALTIME, &ts) != 0) {
        return 0;
    }
    /* After 2038-01-19 a 32-bit time_t has wrapped; any 2026+ clock is past 2020. */
    return ts.tv_sec > 1577836800 && time(NULL) > 1577836800;
}

/* Exercises the glibc symbols whose ABI changed between the versions
 * cargo-portable targets, so each binary proves its target's form links and
 * runs: stat (2.33), libpthread, libdl and librt merged into libc (2.34),
 * 64-bit time on 32-bit targets (2.34), fcntl64 on 32-bit ARM, and libm. */
int glibc_abi_probe(void) {
    return stat_probe() && thread_probe() && time_probe();
}
