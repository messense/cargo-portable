/* Test-only adapters for Solaris 11.4 symbols absent from OpenIndiana.
 * These exercise the fixtures, not full XPG7 semantics. */
#include <signal.h>
#include <time.h>
#include <unistd.h>

extern int __xnet_socket(int, int, int);

long __sysconf_xpg7(int n) { return sysconf(n); }
size_t __confstr_xpg7(int n, char *s, size_t z) { return confstr(n, s, z); }
size_t __strftime_xpg7(char *buf, size_t z, const char *fmt, const struct tm *tm) {
    return strftime(buf, z, fmt, tm);
}
int __pthread_kill_xpg7(pthread_t th, int sig) { return pthread_kill(th, sig); }
int __xnet7_socket(int d, int t, int p) { return __xnet_socket(d, t, p); }
