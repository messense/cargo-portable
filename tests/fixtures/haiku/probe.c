#include <image.h>
#include <stdio.h>
#include <string.h>
#include <sys/stat.h>

static int constructed;
static _Thread_local int value = 5;

__attribute__((constructor)) static void init(void) { constructed++; }

int replace_tls(int next) {
    int old = value;
    value = next;
    return old;
}

int check_startup(void) {
    image_info info;
    int32 cookie = 0;
    int root = 0, unwind = 0;
    struct stat st;
    const char *dir = sizeof(void *) == 8 ? "/boot/system/lib/" : "/boot/system/lib/x86/";
    while (get_next_image_info(0, &cookie, &info) == 0) {
        if (strncmp(info.name, dir, strlen(dir)) != 0) continue;
        const char *file = info.name + strlen(dir);
        if (strcmp(file, "libroot.so") == 0) root++;
        else if (strcmp(file, "libgcc_s.so.1") == 0) unwind++;
        else continue;
        puts(info.name);
    }
    fflush(stdout);
    return constructed == 1 && root == 1 && unwind == 1 && stat(dir, &st) == 0 && S_ISDIR(st.st_mode);
}
