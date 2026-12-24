#define _GNU_SOURCE
#include <fcntl.h>
#include <hurd.h>
#include <mach.h>
#include <pthread.h>
#include <stdio.h>
#include <sys/stat.h>

#if !defined(__gnu_hurd__) || !defined(__MACH__) || defined(__linux__)
#error Expected a GNU/Hurd compiler
#endif

// Exercise a call from each RPC library without explicitly linking either.
long long probe(const char *path) {
    if (pthread_atfork(NULL, NULL, NULL))
        return -4;
    file_t file = file_name_lookup(path, O_READ, 0);
    if (!MACH_PORT_VALID(file))
        return -1;
    mach_port_type_t type;
    io_statbuf_t rpc;
    struct stat st;
    int failed = mach_port_type(mach_task_self(), file, &type) ||
                 !(type & MACH_PORT_TYPE_SEND) || io_stat(file, &rpc) ||
                 stat(path, &st) || !S_ISREG(st.st_mode) || st.st_size != rpc.st_size;
    if (mach_port_deallocate(mach_task_self(), file) || failed)
        return -2;
    if (puts("from C: mach_port_type, io_stat and stat OK") < 0)
        return -3;
    return st.st_size;
}
