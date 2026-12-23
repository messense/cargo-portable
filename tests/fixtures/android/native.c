#include <android/log.h>
#include <jni.h>

#if defined(EXPECTED_API) && __ANDROID_API__ != EXPECTED_API
#error "C compiler did not receive the requested minSdk"
#endif

#if defined(__riscv) && (!defined(__riscv_float_abi_double) || !defined(__riscv_vector) || \
    !defined(__riscv_zba) || !defined(__riscv_zbb) || !defined(__riscv_zbs))
#error "Expected Android RISC-V vector, bit manipulation and double-float ABI"
#endif

jint native_length(JNIEnv *env, jstring text) {
#if defined(__arm__)
    // Exercise compiler-rt's __clear_cache on every 32-bit ARM Rust triple.
    char code[64];
    __builtin___clear_cache(code, code + sizeof code);
#elif defined(__riscv)
    // Exercise the supplemental compiler-rt builtins for quad complex arithmetic.
    volatile long double _Complex value = 2.0L;
    value *= value;
    value /= value;
#endif
    __android_log_write(ANDROID_LOG_INFO, "Probe", "length");
    return (*env)->GetStringLength(env, text);
}
