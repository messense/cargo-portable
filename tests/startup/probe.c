// No headers: compile the same object for both links without a target SDK.
extern long write(int, const void *, unsigned long);
static void mark(char c) { write(1, &c, 1); }

#ifdef DEPENDENCY
__attribute__((constructor)) static void loaded(void) { mark('D'); }
__attribute__((destructor)) static void unloaded(void) { mark('d'); }
void dependency(void) { mark('L'); }
#else
extern void dependency(void);
extern int atexit(void (*)(void));
extern void exit(int) __attribute__((noreturn));
extern char **environ;
extern char *getenv(const char *);
extern int strcmp(const char *, const char *);

static void first(void) { mark('P'); }
static void second(void) { mark('Q'); }
__attribute__((used, section(".preinit_array")))
static void (*const before[])(void) = {first, second};

static int valid(int n, char **v, char **env) {
    return n == 4 && v && v[0] && !strcmp(v[0], "./probe") &&
           !strcmp(v[1], "two words") && !strcmp(v[2], "") &&
           (!strcmp(v[3], "return") || !strcmp(v[3], "exit")) && !v[4] &&
           env && env == environ && env[0] && !strcmp(env[0], "CHECK=a b=c") &&
           !env[1] && getenv("CHECK") && !strcmp(getenv("CHECK"), "a b=c");
}

static void init(int n, char **v, char **env) { mark(valid(n, v, env) ? 'A' : '!'); }
static void next(void) { mark('B'); }
static void fini(void) { mark('a'); }
static void last(void) { mark('b'); }
// Individual pointer-aligned entries avoid padding after other contributors.
__attribute__((used, section(".init_array.101")))
static void (*const a)(int, char **, char **) = init;
__attribute__((used, section(".init_array.102")))
static void (*const b)(void) = next;
__attribute__((used, section(".fini_array.101")))
static void (*const x)(void) = fini;
__attribute__((used, section(".fini_array.102")))
static void (*const y)(void) = last;

static void early(void) { mark('1'); }
static void late(void) { mark('2'); }
int main(int n, char **v, char **env) {
    if (!valid(n, v, env) || atexit(early) || atexit(late))
        return 90;
    mark('M');
    dependency();
    if (!strcmp(v[3], "exit"))
        exit(73);
    return 37;
}
#endif
