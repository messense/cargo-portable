"""Linux glibc exports retained for old binaries, not for new links."""

import re


# First 2.x release with only compatibility definitions (17 is our floor).
# Use the release that changed the definition, not the GLIBC_* label on it.
LIBC = {
    # resolv/res_libc.c, stdlib, ctype/ctype-info.c and wordsize-32/divdi3.c
    17: '''_res res_init __secure_getenv atexit __strtoq_internal __strtouq_internal
           __ctype_b __ctype_tolower __ctype_toupper __ctype32_b __ctype32_tolower
           __ctype32_toupper _obstack __divdi3 __moddi3 __udivdi3 __umoddi3''',
    21: 'sigvec',
    # misc/regexp.c and sysdeps/unix/sysv/linux/syscalls.list
    23: 'loc1 loc2 locs advance step bdflush create_module get_kernel_syms query_module uselib',
    24: '__malloc_initialize_hook',
    25: 'malloc_get_state malloc_set_state',
    26: 'cfree __sigaddset __sigdelset __sigismember',
    # nss/compat-lookup.c
    27: '__nss_group_lookup __nss_hosts_lookup __nss_passwd_lookup',
    # sunrpc/{des_crypt,des_soft,svcauth_des}.c stopped honoring --enable-obsolete-rpc.
    28: 'llseek ustat nfsservctl cbc_crypt ecb_crypt des_setparity svcauthdes_stats',
    29: '_IO_vfscanf',
    30: 'fattach fdetach getmsg getpmsg putmsg putpmsg isastream __nss_next __nss_database_lookup',
    31: 'stime',
    # Linux sysctl, errlist-compat.h and siglist-compat.h
    32: '''sstk sysctl __sysctl sys_errlist _sys_errlist sys_nerr _sys_nerr
           sys_sigabbrev sys_siglist _sys_siglist''',
    33: 'vtimes',
    # malloc/{hooks,morecore,mtrace}.c and the nptl/ and resolv/ moves to
    # libc. Only the old spellings lost their defaults during the moves.
    34: '''__after_morecore_hook __default_morecore __free_hook __malloc_hook
           __memalign_hook __morecore __realloc_hook mallwatch tr_break
           pthread_kill_other_threads_np pthread_yield pthread_mutex_consistent_np
           pthread_mutexattr_getkind_np pthread_mutexattr_setkind_np
           pthread_mutexattr_getrobust_np pthread_mutexattr_setrobust_np
           _pthread_cleanup_pop_restore _pthread_cleanup_push_defer
           __pthread_getspecific __pthread_setspecific __pthread_once
           __pthread_mutex_destroy __pthread_mutex_init __pthread_mutex_lock
           __pthread_mutex_trylock __pthread_mutex_unlock __pthread_mutexattr_destroy
           __pthread_mutexattr_init __pthread_mutexattr_settype __pthread_rwlock_destroy
           __pthread_rwlock_init __pthread_rwlock_rdlock __pthread_rwlock_tryrdlock
           __pthread_rwlock_trywrlock __pthread_rwlock_wrlock
           __dn_comp __dn_expand __dn_skipname __res_dnok __res_hnok __res_mailok
           __res_mkquery __res_nmkquery __res_nquery __res_nquerydomain __res_nsearch
           __res_nsend __res_ownok __res_query __res_querydomain __res_search __res_send''',
    37: '__ivaliduser',
    40: '_dl_mcount_wrapper _IO_stdin_ _IO_stdout_ _IO_stderr_',
    43: 'uimaxabs',
}

RESOLV = {
    # resolv/compat-*.c and resolv/res_debug.c
    25: '''_gethtbyaddr _gethtbyname _gethtbyname2 _gethtent _sethtent
           res_gethostbyaddr res_gethostbyname res_gethostbyname2
           res_send_setqhook res_send_setrhook''',
    27: '__p_secstodate',
    # The 2.26 guard alone kept a strong alias. 2.40 added compat_symbol.
    40: '_res_opcodes',
}

INLINES = ('string/string-inlines.c', 'sysdeps/i386/string-inlines.c')
SOURCES = ('sunrpc/Versions', *INLINES)


def libc_aliases(files, minor, target):
    if minor >= 32:
        # glibc removed --enable-obsolete-rpc. The RPC database API and
        # bindresvport remain public (sunrpc/Makefile, shared-only-routines).
        versions = files['sunrpc/Versions'].split('GLIBC_PRIVATE')[0]
        yield from set(re.findall(r'(\w+);', versions)) - {
            'bindresvport', 'setrpcent', 'endrpcent', 'getrpcbyname', 'getrpcbyname_r',
            'getrpcbynumber', 'getrpcbynumber_r', 'getrpcent', 'getrpcent_r',
        }
    # The generic and i386 inlines were retired in stages. Read the public
    # (third) argument, never the implementation name.
    for path in INLINES:
        if path.startswith('sysdeps/') and target != 'x86-linux-gnu':
            continue
        yield from re.findall(r'compat_symbol\s*\(libc,\s*\w+,\s*(\w+),', files[path])


def compatibility_only(minor, target, lib, names):
    arch = target.split('-')[0]
    for since, aliases in {'c': LIBC, 'resolv': RESOLV}.get(lib, {}).items():
        if minor >= since:
            yield from aliases.split()

    # sysdeps/arm and mips/mips32 long-double classification aliases.
    if arch in ('arm', 'armeb', 'mips', 'mipsel') and minor >= 23:
        if lib in ('c', 'm'):
            yield '__finitel'
        if lib == 'c':
            yield from ('__isinfl', '__isnanl')
    if lib == 'c':
        if arch == 'powerpc':
            # powerpc32/libgcc-compat.S and compat-ppc-mcount.S predate 2.17.
            yield from ('__ashldi3', '__ashrdi3', '__lshrdi3', '__cmpdi2', '__ucmpdi2',
                        '__fixdfdi', '__fixsfdi', '__fixunsdfdi', '__fixunssfdi',
                        '__floatdidf', '__floatdisf', '_mcount')
        if arch == 'x86' and minor >= 20:
            yield from ('scalbln', 'scalblnf', 'scalblnl')
        # sysdeps/arm/gcc-compat.h: only hard float switched to __gnu_mcount_nc.
        if target == 'arm-linux-gnueabihf' and minor >= 19:
            yield from ('mcount', '_mcount')
        if arch in ('arm', 'armeb') and minor >= 30:
            yield from ('inb', 'inw', 'inl', 'outb', 'outw', 'outl', 'ioperm', 'iopl')
        if arch in ('arm', 'armeb', 'sparc', 'sparc64') and minor >= 31:
            yield 'profil_counter'
        if arch in ('aarch64', 'aarch64_be') and minor >= 34:
            yield '__send'
        # nptl/pthread_rwlock_unlock.c: ports introduced after 2.34 leaked
        # the strong alias until 2.43. LoongArch is the only such port here.
        if minor >= (43 if arch == 'loongarch64' else 34):
            yield '__pthread_rwlock_unlock'
    elif lib == 'pthread':
        # nptl/pt-*.c and sysdeps/unix/pt-fcntl.c forward to libc. PowerPC's
        # pt-longjmp.c still provides default VMX-aware definitions.
        yield from ('pthread_kill_other_threads_np', '__libpthread_version_placeholder')
        if minor >= 20:
            yield from ('vfork', '__vfork')
        if minor >= 22:
            yield from ('fork', '__fork', 'system')
            if not arch.startswith('powerpc'):
                yield from ('longjmp', 'siglongjmp')
        if minor >= 27:  # nptl/compat-pthread_self.c
            yield 'pthread_self'
        if minor >= 28:
            yield from ('fcntl', '__fcntl')
    elif lib == 'ld' and minor >= 35:
        yield '__rtld_version_placeholder'
    elif lib == 'm':
        if arch.startswith('powerpc') and minor >= 19:
            yield '__fe_nomask_env'
        if minor >= 27:
            yield from ('_LIB_VERSION', 'matherr', 'pow10', 'pow10f', 'pow10l')
        if minor >= 31:  # sysdeps/ieee754/libm-alias-finite.h
            for name in names:
                # sparc32/fpu/e_sqrtl.c still uses versioned_symbol directly.
                if arch == 'sparc' and name == '__sqrtl_finite':
                    continue
                if re.fullmatch(r'__\w+_finite', name):
                    yield name
