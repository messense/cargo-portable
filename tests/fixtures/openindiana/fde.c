#include <dlfcn.h>
#include <stdio.h>

int main(void) {
    void *lib = dlopen("libgcc_s.so.1", RTLD_NOW);
    if (!lib) {
        puts(dlerror());
        return 2;
    }
    void *(*find)(void *, void *) = dlsym(lib, "_Unwind_Find_FDE");
    void *raise_exception = dlsym(lib, "_Unwind_RaiseException");
    if (!find || !raise_exception)
        return 3;

    void *bases[3];
    void *self = find(main, bases);
    void *gcc = find(raise_exception, bases);
    printf("main frame=%p libgcc raise frame=%p\n", self, gcc);
    return !self || !gcc;
}
