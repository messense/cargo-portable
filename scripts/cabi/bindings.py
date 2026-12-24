"""Linux glibc weak definitions omitted by scripts/abilist.awk.

Use the public definition, not just a weak_alias anywhere in the source:
libc_hidden_def can give the public name strong binding, and architecture
overrides and versioned_symbol can replace the generic alias.
"""

from functools import cache


# posix/environ.c, misc/init-misc.c, time/tzset.c, Linux brk.c, and
# weak_variable in malloc/malloc.c (malloc/hooks.c after the 2.34 move).
DATA = frozenset('''environ _environ program_invocation_name program_invocation_short_name
                    daylight timezone tzname ___brk_addr __malloc_hook __realloc_hook
                    __free_hook __memalign_hook __after_morecore_hook'''.split())

# Public weak_alias / libc_hidden_weak definitions. Restrict these to the
# default in libc: e.g. open64 also has a strong libpthread compat version.
LIBC = frozenset('''
    aligned_alloc calloc mallinfo mallinfo2 malloc_stats malloc_trim
    malloc_usable_size mallopt memalign posix_memalign pvalloc reallocarray valloc
    free_sized free_aligned_sized
    clearenv setenv unsetenv secure_getenv initstate initstate_r setstate setstate_r
    random random_r srandom srandom_r srand erand48_r jrand48_r lcong48_r
    nrand48_r seed48_r srand48_r arc4random arc4random_buf arc4random_uniform
    asctime_r gmtime_r localtime_r timelocal tzset strftime_l strptime_l getdate_r
    argz_add argz_add_sep argz_append argz_count argz_create argz_create_sep
    argz_extract argz_insert argz_next argz_replace argz_stringify
    argp_error argp_failure argp_help argp_parse argp_state_help argp_usage
    backtrace backtrace_symbols backtrace_symbols_fd error error_at_line
    bind_textdomain_codeset bindtextdomain dcgettext dcngettext dgettext dngettext
    gettext ngettext textdomain duplocale freelocale newlocale nl_langinfo_l uselocale
    re_comp re_compile_fastmap re_compile_pattern re_exec re_match re_match_2 re_search
    re_search_2 re_set_registers re_set_syntax regcomp regerror regfree
    tdelete tdestroy tfind tsearch twalk twalk_r
    bcmp bzero index rindex memccpy stpncpy strcasecmp strcasecmp_l strcasestr
    strchrnul strcoll_l strdup strerror_r strlcat strlcpy strncasecmp strncasecmp_l
    strndup strsep strtok_r strverscmp strxfrm_l wcpcpy wcpncpy wcscasecmp wcscasecmp_l
    wcschrnul wcscoll wcscoll_l wcsftime_l wcslcat wcslcpy wcslen wcsncasecmp
    wcsncasecmp_l wcsnlen wcswcs wcsxfrm_l wmemcpy wmemmove wmempcpy
    btowc mbrlen mbrtowc mbsinit mbsnrtowcs mbsrtowcs wcrtomb wcsnrtombs wcsrtombs
    strtol_l strtoll_l strtoq strtoul_l strtoull_l strtouq wcstol_l wcstoll_l
    wcstoq wcstoul_l wcstoull_l wcstouq
    tolower_l toupper_l towctrans towctrans_l towlower_l towupper_l wctrans wctrans_l
    wctype wctype_l isctype iswctype iswctype_l
    _flushlbf fcloseall feof ferror fflush fgetc fgetc_unlocked fgets fgetwc
    fgetwc_unlocked fileno_unlocked flockfile fopen64 fputs fread ftell ftrylockfile
    funlockfile fwrite getc getc_unlocked getdelim getline gets getwc getwc_unlocked
    putc setbuffer setvbuf register_printf_function register_printf_modifier
    register_printf_specifier register_printf_type
    copysign copysignf finite finitef finitel frexp frexpf isinf isinff isnan isnanf
    ldexp ldexpf modf modff scalbn scalbnf
    get_avphys_pages get_nprocs get_nprocs_conf get_phys_pages getauxval getcwd
    getdtablesize gethostname getpagesize isatty pathconf fpathconf sysconf ttyname_r
    closedir fdopendir opendir readdir readdir_r canonicalize_file_name mktemp
    addmntent endmntent getmntent_r hasmntopt setmntent endutent getutent getutent_r
    getutid getutid_r getutline getutline_r pututline setutent updwtmp utmpname
    fgetgrent_r fgetpwent_r fgetsgent_r fgetspent_r sgetsgent_r sgetspent_r
    lckpwdf ulckpwdf getnetgrent_r inet_aton ntohl ntohs
    _Exit bsd_signal gsignal sigaction sigaltstack sigblock signal
    sigpause sigprocmask sigqueue sigreturn sigsetmask sigsuspend sigtimedwait
    sigwait sigwaitinfo ssignal sysv_signal sigdescr_np strerrordesc_np
    execvpe fork group_member on_exit system vfork wait wait3 wait4 waitid waitpid
    dl_iterate_phdr gnu_get_libc_release gnu_get_libc_version
    __ctype_get_mb_cur_max __isascii_l __toascii_l __xpg_sigpause getpt getpw
    glob_pattern_p hdestroy imaxabs imaxdiv moncontrol monstartup
    ntp_adjtime posix_openpt profil ptsname_r sprofil tcdrain tcgetattr ulimit
    wcscat wcsncpy statvfs64 fstatvfs64
    __isoc23_strtoimax __isoc23_strtoumax __isoc23_wcstoimax __isoc23_wcstoumax
    __fcntl_time64 __getsockopt64 __prctl_time64 __recvmsg64 __sendmmsg64
    __sendmsg64 __setsockopt64 __ppc_get_timebase_freq
    cfgetibaud cfgetobaud cfsetbaud cfsetibaud cfsetobaud pthread_attr_getsigmask_np
    posix_spawn_file_actions_addclosefrom_np posix_spawn_file_actions_addtcsetpgrp_np
    strfromf32 strfromf32x strfromf64 strfromf64x strtof32 strtof32_l strtof32x
    strtof32x_l strtof64 strtof64_l strtof64x wcstof32 wcstof32_l wcstof32x
    wcstof32x_l wcstof64 wcstof64_l wcstof64x
'''.split())

# Weak-name columns in sysdeps/unix/{,sysv/linux/}syscalls.list and the
# Linux C wrappers which replace generated syscalls on newer releases.
SYSCALLS = frozenset('''
    __connect __fcntl __open __open64 __write access adjtime adjtimex arch_prctl brk
    chdir chmod clone close close_range closefrom dup dup2 dup3 eaccess euidaccess
    execve fchdir fchmod fchown fcntl64 flock fstat fstat64 fstatat fstatat64 fstatfs
    fstatfs64 ftruncate ftruncate64 futimes getcpu getdents64 getegid geteuid getgid
    getgroups getitimer getpeername getpgid getppid getrusage getsockopt gettid
    gettimeofday getuid ioctl kill link lseek lseek64 lstat lstat64 madvise mkdir
    mknod mknodat mmap64 modify_ldt mount mprotect mremap msgrcv msgsnd munmap
    nanosleep open open64 openat openat64 pause personality pipe pipe2 poll prctl
    pselect readahead readlink readv recvfrom recvmsg remap_file_pages renameat2
    rmdir sbrk sched_get_priority_max sched_get_priority_min sched_getparam
    sched_getscheduler sched_setparam sched_setscheduler sched_yield select sendmmsg
    sendmsg sendto setgid setitimer setpgid setregid setresgid setresuid setreuid
    setsid settimeofday setuid shutdown sleep socket socketpair stat stat64 statfs
    statfs64 swapoff swapon symlink tgkill times umask umount umount2 uname unlink
    utimes write writev pread pread64 __pread64 pwrite pwrite64 __pwrite64 mseal openat2
'''.split())

# The libc namespace cleanup in 2.21 added weak aliases in stdlib, libio,
# inet and the Linux wrappers. Do not project distro backports onto 2.17.
LIBC_21 = frozenset('''
    malloc_info getpriority setpriority sysinfo strtol strtoul wcstol wcstoul
    towlower towupper wcschr wcscmp wmemchr wmemset memmem addseverity basename
    ecvt_r fcvt_r fflush_unlocked fileno fputs_unlocked fread_unlocked ftello
    open_memstream statvfs fstatvfs freeifaddrs getifaddrs getlogin_r getttyent
    getttynam setttyent endttyent hcreate_r hdestroy_r hsearch_r rewinddir scandirat
    if_freenameindex if_indextoname if_nameindex if_nametoindex inet_addr inet_makeaddr
    inet_pton qsort_r fgets_unlocked
'''.split())

# sysdeps/wordsize-64 and __OFF_T_MATCHES_OFF64_T aliases.
LP64 = frozenset('''
    __strtoll_l __strtoull_l __wcstoll_l __wcstoull_l __isoc23_strtoll __isoc23_strtoull
    __isoc23_wcstoll __isoc23_wcstoull __isoc23_strtoll_l __isoc23_strtoull_l
    __isoc23_wcstoll_l __isoc23_wcstoull_l strtoll strtoull wcstoll wcstoull
    alphasort64 mkostemp64 mkostemps64 mkstemp64 mkstemps64
    readdir64 readdir64_r scandir64 tmpfile64 versionsort64 fseeko64 ftello64
    lockf64 truncate64 creat64 getrlimit64 setrlimit64 fcntl setrlimit
'''.split())

# stdio-common and libio ldbl_weak_alias, stdlib/strtod_l.c, and Linux
# wrappers converted to static_weak_alias (strong in shared builds) in 2.43.
BEFORE_43 = frozenset('''
    _IO_fprintf __vsnprintf __vsscanf asprintf connect ffsl fwprintf mmap
    obstack_printf obstack_vprintf puts recv send snprintf strfmon_l strtod_l
    strtof_l strtold_l vasprintf vdprintf vfscanf vfwprintf vfwscanf vscanf
    vsnprintf vsprintf vsscanf vswprintf wcstod_l wcstof_l wcstold_l
    strtof128_l strtof64x_l wcstof128_l wcstof64x_l
'''.split())

# ctype/ctype_l.c, wctype/wcfuncs{,_l}.c
CLASSES = 'alnum alpha blank cntrl digit graph lower print punct space upper xdigit'.split()
LOCALE_CLASSES = {prefix + cls + '_l' for cls in CLASSES for prefix in ('is', 'isw')}
WIDE_CLASSES = {'isw' + cls for cls in CLASSES}


def is_lp64(target):
    return target.startswith(('aarch64', 'mips64', 'powerpc64', 'riscv64', 'loongarch64',
                              'sparc64', 's390x')) or target == 'x86_64-linux-gnu'


def port_aliases(target, minor):
    names = set()
    n64 = target.startswith('mips64')
    if is_lp64(target):
        names.update(LP64)
        # MIPS n64 selects separate stat64 implementations until io/fts64.c
        # and ftw64.c switch to __OFF_T_MATCHES_OFF64_T in 2.44.
        if not n64 or minor >= 44:
            names.update('fts64_children fts64_close fts64_open fts64_read fts64_set ftw64'.split())
        # Linux globfree.c uses XSTAT_IS_XSTAT64 from 2.27.
        if not n64 or minor < 27:
            names.add('globfree64')
        # wordsize-64/glob.c and the old getdirentries and scandirat wrappers.
        if minor < 27:
            names.add('glob64')
        if minor < 28:
            names.update(('getdirentries64', 'scandirat64'))
        if minor >= 44:  # io/fts64.c and ftw64.c
            names.update('fts_open fts_close fts_children fts_read fts_set ftw'.split())
        # wordsize-64/syscalls.list, before the Linux C wrappers.
        if minor < 35:
            names.add('prlimit64')
        if minor < 37:
            names.add('sendfile64')
        if minor >= 34:
            names.update(('__statfs', 'lockf'))
        if minor < 43:
            names.add('getrlimit')
        if minor >= 28:
            names.update(('alphasort', 'scandir', 'versionsort', 'getdirentries', 'fallocate'))
    # PowerPC32 versions makecontext.S for the VMX ABI.
    if not target.startswith('powerpc-'):
        names.add('makecontext')
    # i386 and powerpc32 version chown and lchown together in syscalls.list
    # from 2.21. Earlier lchown.S uses a weak alias.
    if target == 'x86-linux-gnu' or target.startswith('powerpc-'):
        if minor < 21:
            names.add('lchown')
    else:
        names.add('lchown')
        if not target.startswith('powerpc') or minor >= 19:
            names.add('chown')
    # mips64/n64/posix_fadvise64.c versions the shared definition.
    if minor >= 25 and not n64 and (is_lp64(target) or target.startswith('arm')):
        names.add('posix_fadvise64')
    if target == 'x86_64-linux-gnu' and 21 <= minor < 25:
        # wordsize-64/posix_f*.c before the consolidated Linux wrappers.
        names.update(('posix_fadvise64', 'posix_fallocate64'))
    if target == 'x86_64-linux-gnu' and 24 <= minor < 27:
        names.update(('preadv', 'pwritev'))  # x86_64/syscalls.list: preadv64, pwritev64
    # sysdeps/unix/Makefile generates weak _no_syscall aliases for EXTRA
    # entries without a syscall number, until the versioned stubs in 2.23.
    if minor < 23:
        if target.startswith(('arm', 'aarch64')):
            names.update(('create_module', 'get_kernel_syms', 'query_module'))
        if target.startswith('aarch64'):
            names.update(('bdflush', 'uselib'))
        if target == 'x86_64-linux-gnu':
            names.add('bdflush')
    # Linux x86_64, arm and generic/syscalls.list. ARM supplies its own
    # control functions; i386 and PowerPC use multiplexed IPC instead.
    if target.startswith(('x86_64', 'arm', 'aarch64')):
        names.update(('bind', 'getsockname'))
        if minor < 21:
            names.add('__waitpid')
        if minor < 25:
            names.update(('msgget', 'semget', 'semop', 'shmat', 'shmdt', 'shmget'))
            if not target.startswith('arm'):
                names.update(('msgctl', 'semctl', 'shmctl'))
    if target.startswith('aarch64') and minor < 37:
        names.add('listen')
    if target.startswith(('x86_64', 'arm')):
        names.add('listen')
        if minor < 26:  # x86_64/send.c and arm/syscalls.list
            names.add('__send')
    if minor < 22 and target.startswith(('x86-', 'powerpc64le')):  # send.S
        names.add('__send')
    if n64:  # Linux mips/syscalls.list
        names.update(('cachectl', 'cacheflush', 'listen', 'sysmips'))
    if target.startswith(('arm', 'x86-')):
        names.update(('getresuid', 'getresgid'))
        if minor < 21:
            names.update(('fcntl', 'truncate'))
    if target.startswith(('arm', 'x86-', 'powerpc-', 'sparc-')):
        if minor >= 21:  # QUAD instantiations of stdlib/strtol.c
            names.update(('strtoll', 'strtoull', 'wcstoll', 'wcstoull'))
        if minor >= 25:
            names.add('setrlimit64')
    if target.startswith('sparc-'):
        # sparc32/setjmp.S, sparc-mcount.S and the sparcv9 string routines.
        names.update(('setjmp', '_setjmp', 'mcount', 'memchr', 'mempcpy', 'stpcpy'))
        names.update(('getrlimit', 'setrlimit'))
        if minor >= 22:  # Linux getrlimit64.c, then sparc/getrlimit64.c
            names.add('getrlimit64')
    if target.startswith('arm'):
        # arm-mcount.S and gcc-compat.h: hard float starts at GCC 4.5,
        # so its GCC 4.3 entry point became a strong compat symbol in 2.19.
        if minor < 19 or not target.endswith('hf'):
            names.add('mcount')
        if minor < 30:  # arm/ioperm.c
            names.update('inb inl inw ioperm iopl outb outl outw'.split())
        if 25 <= minor < 43:  # unlike i386, no GLIBC_2.2 rlimit transition
            names.update(('getrlimit', 'getrlimit64', 'setrlimit'))
    if target == 'x86-linux-gnu':
        if minor < 20:  # i386/fpu/s_scalbn*.S
            names.update(('scalbln', 'scalblnf', 'scalblnl'))
        if minor < 22:
            names.add('accept4')
    if minor >= 34 or target.startswith(('x86_64', 'arm', 'aarch64')):
        names.add('setsockopt')
    # Multiarch string implementations and the assembly profiling entry.
    if target == 'x86-linux-gnu' or (target.startswith('s390x') and minor >= 31):
        names.add('memchr')
    if target.startswith('powerpc-'):
        names.add('stpcpy')  # powerpc32/stpcpy.S
    if target.startswith(('powerpc-', 'powerpc64le')):
        # ldbl-128ibm/s_is{inf,nan}l.c versions the weak intermediate
        # under the internal name. ldbl-64-128 does the reverse on SPARC32.
        names.update(('__isinfl', '__isnanl'))
    if target.startswith('powerpc64le'):
        if minor < 38:
            names.add('memrchr')
        if minor >= 19:
            names.update(('mempcpy', 'strnlen'))
        if minor < 43:
            names.add('ffsll')
        if 32 <= minor < 43:  # ldbl-128ibm-compat/
            names.update('''__strfmon_lieee128 __strfmonieee128 __strfromieee128
                __strtoieee128 __strtoieee128_l __wcstoieee128 __wcstoieee128_l'''.split())
    if target.startswith(('powerpc64le', 's390x')) and 22 <= minor < 43:
        names.add('dprintf')  # ldbl_weak_alias via math_ldbl_opt.h
    if target.startswith(('powerpc-', 'sparc-')) and minor >= 22:
        names.add('dprintf')  # ldbl-opt still versions a weak alias in 2.43
    if target.startswith(('x86', 's390')):
        names.update(('mcount', 'mempcpy', 'stpcpy', 'strnlen'))
    if minor >= 31 and target.startswith(('aarch64', 'loongarch')):
        names.update(('stpcpy', 'strnlen'))
    # stdlib/strtold.c and strfroml.c: _Float128 is long double here.
    if target.startswith(('aarch64', 'riscv', 'loongarch', 's390', 'sparc-', 'mips64')):
        names.update(('strtof128', 'wcstof128', 'strfromf128'))
    if minor >= 43 and target.startswith(('aarch64', 'riscv', 'loongarch', 's390')):
        # ldbl-128/strtold_l.c retains explicit weak_alias
        names.update(('strtof128_l', 'wcstof128_l', 'strtof64x_l', 'wcstof64x_l'))
    return names


@cache
def libc_aliases(target, minor):
    names = port_aliases(target, minor)
    names.update(LIBC, SYSCALLS, LOCALE_CLASSES)
    if minor < 43:
        names.update(BEFORE_43, WIDE_CLASSES)
        # ldbl_hidden_def was removed before ldbl_weak_alias became static.
        if minor >= 29:
            names.add('vsyslog')
        if minor >= 31:
            names.add('vswscanf')
    else:
        # Only the explicit libc_hidden_weak aliases survive.
        names.update('iswalnum iswalpha iswdigit iswlower iswspace iswxdigit'.split())
        names.update(('inet_ntop', 'tcsetattr', 'umaxabs'))
    if 40 <= minor < 43:  # string/ffsll.c
        names.add('ffsll')
    # rt/clock_*.c: 2.17 has strong_alias, 2.31 uses versioned_symbol.
    if 18 <= minor < 31:
        names.update(('clock_getcpuclockid', 'clock_getres', 'clock_gettime',
                      'clock_nanosleep', 'clock_settime'))
    if minor == 31:  # syscalls.list, before clock_adjtime.c
        names.add('clock_adjtime')
    if minor < 21:
        names.update(('__nanosleep', 'creat', 'sigvec'))
    # nptl/forward.c includes libc-lockP.h through link.h. In 2.23 the
    # weak pragma moved to the internal name and the public alias became strong.
    if minor < 23:
        names.add('pthread_setcancelstate')
    if minor < 25:
        names.add('__lseek')
    if minor < 28:
        names.add('llseek')
    if minor < 31:  # Linux wait.c and nptl/forward.c
        names.add('__wait')
    else:
        names.add('pthread_equal')
    if minor >= 20:
        names.add('getpid')
    if minor >= 21:
        names.update(LIBC_21)
        # misc/qefgcvt_r.c: LONG_DOUBLE_COMPAT selects a versioned symbol
        # on ports that supported the old double-width ABI before 2.4.
        if not target.startswith(('s390', 'powerpc-', 'powerpc64-', 'sparc-')):
            names.update(('qecvt_r', 'qfcvt_r'))
    if minor < 29:  # wcsmbs/{wcrtomb,mbrtowc}.c
        names.update(('c32rtomb', 'mbrtoc32'))
    if minor < 32:
        names.add('sched_rr_get_interval')
        if not target.startswith('aarch64'):
            names.add('sysctl')
    if minor < 34:
        names.update(('ungetc', '__sigaction'))
    # x86-64 gained the aliases in 2.21. PowerPC64 multiarch can
    # define memrchr directly as an IFUNC instead of aliasing __memrchr.
    if minor >= 21 or not target.startswith('x86_64'):
        names.add('rawmemchr')
        if not target.startswith('powerpc64'):
            names.add('memrchr')
    if minor < 26:
        # syscalls.list, before read.c used libc_hidden_def and close.c
        # made __close its implementation name.
        names.update('__read read __close accept fsync msync cfree malloc_get_state malloc_set_state'.split())
        if not target.startswith('aarch64'):  # generic/poll.c defines __poll directly
            names.add('__poll')
    else:
        names.update('creat creat64 bind getsockname truncate64'.split())
    if minor >= 27:
        names.add('revoke')
    if minor >= 28:
        names.update('''fseeko fseeko64 ftello64 truncate lockf64 ferror_unlocked feof_unlocked
            gnu_dev_major gnu_dev_minor gnu_dev_makedev putc_unlocked renameat'''.split())
    if minor >= 29:  # posix/spawn*.c
        names.update('''posix_spawn_file_actions_addclose posix_spawn_file_actions_adddup2
            posix_spawn_file_actions_addopen posix_spawn_file_actions_destroy
            posix_spawn_file_actions_init posix_spawnattr_destroy posix_spawnattr_init
            posix_spawnattr_setflags posix_spawnattr_setsigdefault posix_spawnattr_setsigmask'''.split())
    if minor >= 30:  # wcsmbs/ and the i686 multiarch override
        names.add('wmemcmp')
        if target != 'x86-linux-gnu':
            names.add('wcscpy')
    if minor >= 31:
        names.update(('getrandom', 'utimensat', 'futimens', 'semtimedop'))
    if minor >= 32:
        names.update(('strerror_l', 'futimesat', 'lutimes'))
    if minor >= 33:
        names.update(('strtoimax', 'strtoumax', 'wcstoimax', 'wcstoumax', 'faccessat',
                      'recvmmsg', 'thrd_sleep'))
        if not target.startswith(('x86_64', 'powerpc64')):  # Linux time.c: USE_IFUNC_TIME
            names.add('time')
    if minor >= 34:  # nptl/ and stdio-common/ after the libpthread merge
        names.update('''inet_network pthread_self pthread_exit pthread_attr_destroy pthread_setcanceltype
            pthread_setcancelstate _IO_flockfile _IO_ftrylockfile _IO_funlockfile'''.split())
    else:
        names.add('__getdelim')
    if minor >= 35:
        names.update(('fanotify_mark', 'tcsetpgrp'))
    if minor >= 41:  # Linux syscalls.list and pkey_*.c
        names.update(('pkey_alloc', 'pkey_free', 'pkey_mprotect'))
        if not target.startswith('aarch64'):
            names.update(('pkey_get', 'pkey_set'))
    if not target.startswith('powerpc') or minor < 34:  # sysdeps/powerpc/longjmp.c
        names.update(('longjmp', 'siglongjmp', '_longjmp'))
    if not target.startswith(('powerpc', 's390', 'sparc')):
        names.update(('copysignl', 'frexpl', 'ldexpl', 'modfl', 'scalbnl', 'isinfl', 'isnanl'))
    # sysdeps/unix/sysv/linux/<arch>/*context.S
    if target.startswith(('x86', 'aarch64', 'arm', 'mips', 'riscv', 'loongarch', 's390x', 'sparc-')):
        names.update(('getcontext', 'setcontext'))
        if not target.startswith('arm'):
            names.add('swapcontext')
    return names


# nptl/ and sysdeps/unix/pt-*.c before libpthread was folded into libc.
PTHREAD = frozenset('''
    __connect __pread64 __pwrite64 __read __write accept close connect
    flockfile ftrylockfile funlockfile lseek lseek64 open open64 pause pread pread64
    pthread_mutex_consistent_np pthread_mutexattr_getkind_np pthread_mutexattr_getrobust_np
    pthread_mutexattr_setkind_np pthread_mutexattr_setrobust_np pwrite pwrite64 read recv
    recvfrom recvmsg send sendmsg sendto sigaction sigwait tcdrain write
'''.split())
PTHREAD_26 = frozenset('''
    pthread_cancel pthread_detach pthread_exit pthread_getspecific pthread_join
    pthread_key_create pthread_key_delete pthread_mutex_destroy pthread_mutex_init
    pthread_mutex_lock pthread_mutex_timedlock pthread_mutex_trylock pthread_mutex_unlock
    pthread_mutexattr_init pthread_mutexattr_settype pthread_setspecific pthread_timedjoin_np
    pthread_clockjoin_np pthread_cond_clockwait pthread_mutex_clocklock
'''.split())

# rt/aio_*.c and sysdeps/unix/sysv/linux/mq_timed*.c
RT = frozenset('''
    aio_cancel64 aio_error64 aio_fsync64 aio_init aio_return64 aio_suspend64
    mq_timedreceive mq_timedsend
'''.split())

# math/Makefile call families implemented with libm_alias_* in
# sysdeps/generic/libm-alias-*.h and the earlier per-precision weak_alias.
MATH = '''acos acosh acospi asin asinh asinpi atan atan2 atan2pi atanh atanpi
    cabs cacos cacosh canonicalize carg casin casinh catan catanh cbrt ccos ccosh
    ceil cexp cimag clog clog10 conj copysign cos cosh cospi cpow cproj creal csin
    csinh csqrt ctan ctanh drem erf erfc exp exp10 exp10m1 exp2 exp2m1 expm1 fabs
    fdim finite floor fma fmax fmaximum fmaximum_mag fmaximum_mag_num fmaximum_num
    fmaxmag fmin fminimum fminimum_mag fminimum_mag_num fminimum_num fminmag fmod
    frexp fromfp fromfpx gamma getpayload hypot ilogb j0 j1 jn ldexp lgamma llogb
    llrint llround log log10 log10p1 log1p log2 log2p1 logb logp1 lrint lround modf
    nan nearbyint nextafter nextdown nexttoward nextup pow pow10 remainder remquo
    rint round roundeven scalb scalbln scalbn setpayload setpayloadsig significand
    sin sincos sinh sinpi sqrt tan tanh tanpi tgamma totalorder totalordermag trunc
    ufromfp ufromfpx y0 y1 yn compoundn pown powr rootn rsqrt'''.split()


# nldbl-compat.c exports both the __nldbl_ entry points and, on older ABIs,
# the old public versions. Only some wrappers use weak_function/weak_alias.
NLDBL = frozenset('''_IO_fprintf __vsnprintf asprintf fwprintf snprintf strfmon_l
                     vscanf vwscanf'''.split())
NLDBL_29 = frozenset(('vasprintf', 'vfwprintf', 'vsprintf', 'vswprintf'))


# On powerpc64le the first version is 2.17, after the 2.4 transition.
# Only include implementations using libm_alias_ldouble or declare_mgen_alias:
# e.g. ldbl-128ibm/s_asinhl.c uses long_double_symbol directly instead.
IBM_LIBM = frozenset('''
    acoshl acosl asinl atan2l atanhl cabsl cacoshl cacosl cargl casinhl casinl
    catanhl catanl ccoshl ccosl cexpl cimagl clogl conjl coshl cpowl cprojl
    creall csinhl csinl csqrtl ctanhl ctanl exp10l expl fdiml fmaxl fminl
    fmodl hypotl ilogbl j0l j1l jnl ldexpl lgammal_r log10l log1pl log2l
    logl nanl powl remainderl scalblnl scalbnl significandl sinhl sqrtl tgammal
    y0l y1l ynl
'''.split())


@cache
def math_aliases(minor, ldbl_opt, svid):
    # ldbl-opt uses long_double_symbol for the historical long double ABI.
    suffixes = ['f', '', 'f32', 'f64', 'f32x', 'f64x', 'f128']
    if not ldbl_opt:
        suffixes.append('l')
    names = {base + suffix for base in MATH for suffix in suffixes}
    names.update('lgamma' + suffix + '_r' for suffix in suffixes)
    if ldbl_opt:
        names.difference_update(('nexttoward', 'nexttowardf'))
        # libm-alias-ldouble.h: these families postdate the GLIBC_2.4
        # long-double transition, so LONG_DOUBLE_COMPAT_CHOOSE uses weak_alias.
        names.update('''acospil asinpil atan2pil atanpil canonicalizel cospil exp10m1l exp2m1l
            fmaximum_mag_numl fmaximum_magl fmaximum_numl fmaximuml fmaxmagl
            fminimum_mag_numl fminimum_magl fminimum_numl fminimuml fminmagl
            fromfpl fromfpxl getpayloadl llogbl log10p1l log2p1l logp1l roundevenl
            setpayloadl setpayloadsigl sinpil tanpil ufromfpl ufromfpxl'''.split())
        names.update('__nldbl_d' + op + 'l' for op in ('add', 'div', 'mul', 'sub'))
    # sysdeps/generic/math-narrow-alias*.h
    for op in ('add', 'sub', 'mul', 'div', 'sqrt', 'fma'):
        for src in ('f', 'd', 'f32', 'f32x', 'f64', 'f64x'):
            for dst in ('', 'l', 'f32x', 'f64', 'f64x', 'f128'):
                names.add(src + op + dst)
    if minor < 27:
        names.difference_update('atan tan j0 j0f j0l j1 j1f j1l jn jnf jnl y0 y0f y0l y1 y1f y1l yn ynf ynl'.split())
    # w_*_compat.c and e_*.c use versioned_symbol instead of a weak alias
    # for the new default on ports with the original SVID error handling.
    if svid and minor >= 23:
        names.difference_update(('lgamma', 'lgammaf', 'lgammal'))
    if minor >= 27:
        names.difference_update('expf exp2f logf log2f powf'.split())
    if svid and minor >= 29:
        names.difference_update('exp exp2 log log2 pow'.split())
    if minor >= 31:
        names = {n for n in names if not n.startswith('totalorder')}
    if minor >= 32:
        names.discard('exp10f')
    if svid and minor >= 35:
        names.difference_update(('hypot', 'hypotf'))
    if svid and minor >= 38:
        names.difference_update(('fmod', 'fmodf'))
    if svid and minor >= 39:
        names.discard('exp10')
    if minor >= 43:
        names = {n for n in names if not n.startswith(('fromfp', 'ufromfp'))}
        if svid:
            names.difference_update('''acosf acoshf asinf atan2f atanhf coshf j0f j1f jnf
                lgammaf_r log10f remainder remainderf sinhf sqrtf tgammaf y0f y1f ynf'''.split())
    if svid and minor >= 44:
        names.difference_update(('cosh', 'sinh'))
    return names


def weak(target, minor, lib, name, kind, default):
    if kind == 'D':
        if lib == 'c':
            return (name in DATA or (name == '__malloc_initialize_hook' and minor < 34)
                    or (name in ('in6addr_any', 'in6addr_loopback') and minor >= 22))
        if lib == 'm':  # sysdeps/ieee754/s_{signgam,lib_version}.c
            return ((name == 'signgam' and minor >= 23)
                    or (name == '_LIB_VERSION' and 18 <= minor < 27))
        return False
    if lib == 'ld':  # elf/dl-minimal.c, before rtld switched to function pointers
        return ((minor < 32 and name in ('calloc', 'free', 'malloc', 'realloc'))
                or (minor < 25 and name == '__libc_memalign'))
    if lib == 'm' and name == 'matherr':  # sysdeps/ieee754/s_matherr.c
        return True
    if lib == 'c' and name in ('step', 'advance'):  # misc/regexp.c
        return True
    if lib == 'c' and name == '__secure_getenv':  # stdlib/secure-getenv.c
        return minor < 43
    if lib == 'c' and name == 'pthread_atfork' and not default:
        # In pthread_atfork_compat.c, stackinfo.h now includes link.h while
        # __pthread_atfork is mapped to __dyn_pthread_atfork (libc-lockP.h).
        return target == 'x86_64-linux-gnu' and 43 <= minor <= 44
    if lib == 'c' and not default:
        if name == 'res_init':  # resolv/res_libc.c: weak_extern (__res_init_weak)
            return target.startswith(('x86-', 'powerpc-', 'sparc-', 'mips64'))
        if target.startswith('powerpc-') and name in ('longjmp', '_longjmp', 'siglongjmp'):
            return True  # powerpc/novmx-longjmp.c, independent of the VMX defaults
    old_ldbl = target.startswith(('s390x', 'powerpc-', 'sparc-'))
    if old_ldbl:
        # ldbl-opt versions the old double-width ABI via weak intermediates.
        # Unlike ldbl-64-128, the IBM defaults for isinfl/isnanl are strong.
        if lib == 'c' and name in ('finitel', 'isinfl', 'isnanl'):
            return not default or name == 'finitel' or not target.startswith('powerpc-')
        if lib == 'c' and not default and name in ('strtold_l', 'wcstold_l'):
            return minor < 43  # stdlib/strtod_l.c versions the public alias
        if lib == 'm':
            if name == 'finitel':
                return True
            if not default and name in ('expl', 'logl', 'log2l', 'powl'):
                return minor >= 29  # math/w_*_compat.c: __*_compat_alias
    if lib == 'c' and target.startswith(('powerpc', 's390', 'sparc-')):
        if name.startswith('__nldbl_') or (not default and old_ldbl):
            wrapper = name.removeprefix('__nldbl_')
            if wrapper in NLDBL or (minor >= 29 and wrapper in NLDBL_29):
                return True
    # sysdeps/s390/longjmp.c and s390-64/getcontext.S give both versions
    # weak aliases after reverting the 2.19 jump buffer change.
    if lib == 'c' and target == 's390x-linux-gnu' and minor >= 20 and name in (
            'getcontext', 'longjmp', '_longjmp', 'siglongjmp'):
        return True
    if lib == 'pthread' and name in ('__fcntl', 'fcntl'):  # pt-fcntl.c uses weak aliases even for compat.
        return True
    if not default:
        return False
    if lib == 'dl':  # dlfcn/dlvsym.c; libc uses versioned_symbol after the merge
        return name == 'dlvsym'
    if lib == 'resolv':  # res_comp.c, res_data.c and later res_{query,mkquery}.c
        return name in ('dn_expand', 'res_mkquery', 'res_query', 'res_querydomain', 'res_search')
    if lib == 'm':
        if target.startswith(('x86', 'aarch64')) and minor < 27:
            # math/w_{j0,j1,jn}l.c, unlike the double and float wrappers.
            if name in ('j0l', 'j1l', 'jnl', 'y0l', 'y1l', 'ynl'):
                return True
        if target == 'x86-linux-gnu':
            if name == 'atan' and minor < 27:  # i386/fpu/s_atan.S
                return True
            if name == 'exp10' and minor >= 39:  # w_exp10_compat.c: NO_COMPAT_NEEDED
                return True
        if old_ldbl or target.startswith('powerpc64le'):
            if name in ('exp2l', 'nextupl', 'nextdownl'):
                return True
        if target.startswith('powerpc-') and name == 'fegetexcept':  # powerpc/fpu
            return True
        if target.startswith('powerpc64le'):
            if name in ('fegetexcept', 'finitel'):  # powerpc/fpu and ldbl-128ibm
                return True
            if minor >= 28 and name in IBM_LIBM:
                return True
        if target == 'x86-linux-gnu' and name in ('fmod', 'fmodf'):
            return True  # sysdeps/i386/fpu/w_fmod{,f}_compat.c
        if target.startswith('powerpc64le') and name.startswith(('__f32', '__f64')):
            # ldbl-128ibm-compat/math-narrow-alias-float128.h
            if name[5:] in ('addieee128', 'divieee128', 'fmaieee128', 'mulieee128',
                            'sqrtieee128', 'subieee128'):
                return True
        # sysdeps/<arch>/fpu: some ports use versioned symbols for the
        # historical floating-point environment ABI instead of weak_alias.
        if minor >= 21:
            if name in ('fegetround', 'fesetround', 'feholdexcept'):
                return True
            if target.startswith(('arm', 'aarch64', 's390', 'riscv', 'loongarch', 'x86_64', 'mips64')):
                if name in ('fegetenv', 'fesetenv', 'feraiseexcept'):
                    return True
                if name == 'feupdateenv':
                    return not target.startswith('x86_64')
        ldbl_opt = target.startswith(('powerpc', 's390', 'sparc'))
        svid = not target.startswith(('riscv', 'loongarch'))
        return name in math_aliases(minor, ldbl_opt, svid)
    if lib == 'pthread':
        # pt-*.c builds the Linux wrappers outside libc, so libc_hidden_def
        # does not make __send strong. The old generic/send.c did so directly.
        if name == '__send':
            return minor >= 26 or target.startswith(('x86', 'arm', 'powerpc64le'))
        if name == '__open' and target.startswith(('arm', 'x86-')):
            return True  # open.c, not the LP64 open64.c implementation
        if minor < 31 and name in ('__wait', 'wait', 'waitpid', 'nanosleep'):
            return True
        if minor < 21 and name == '__nanosleep':
            return True
        if minor < 20 and name == 'vfork':
            return target.startswith(('x86', 'arm', 'aarch64', 'powerpc64le'))  # pt-vfork.S
        if minor < 22 and name == 'siglongjmp' and target.startswith(('x86', 'arm', 'aarch64')):
            return True  # pt-longjmp.c, before the compatibility wrapper
        if minor >= 26 and name == 'pthread_equal':
            return True
        if minor < 26 and name in ('__close', '__open', '__open64', 'fsync', 'msync'):
            return True
        if name == '__lseek':
            return minor < 25 or is_lp64(target)
        if name in ('pthread_barrier_init', 'pthread_barrier_wait'):
            return minor >= 22
        # The old x86 assembly overrides did not use NPTL's weak aliases.
        if name in ('pthread_rwlock_rdlock', 'pthread_rwlock_unlock', 'pthread_rwlock_wrlock'):
            return minor >= 20 or not target.startswith('x86')
        if name == 'pthread_once':
            return (minor >= 21 or (minor == 20 and not target.startswith('x86'))
                    or target.startswith(('aarch64', 'arm', 'powerpc64le')))
        return name in PTHREAD or (minor >= 26 and name in PTHREAD_26)
    if lib == 'rt':
        # Linux timer_*.c, excluding ports with timer_t version overrides.
        if name in ('timer_gettime', 'timer_settime') and 31 <= minor < 34:
            return target.startswith(('arm', 'x86-', 'aarch64'))
        if name in ('aio_read64', 'aio_write64'):
            return is_lp64(target)
        if name == 'mq_setattr':
            return minor < 22
        return name in RT
    if lib == 'c':
        return name in libc_aliases(target, minor)
    return False
