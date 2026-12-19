#include <android/log.h>
#include <jni.h>

#if defined(EXPECTED_API) && __ANDROID_API__ != EXPECTED_API
#error "C compiler did not receive the requested minSdk"
#endif

jint native_length(JNIEnv *env, jstring text) {
#if defined(__arm__)
    // Exercise compiler-rt's __clear_cache on every 32-bit ARM Rust triple.
    char code[64];
    __builtin___clear_cache(code, code + sizeof code);
#endif
    __android_log_write(ANDROID_LOG_INFO, "Probe", "length");
    return (*env)->GetStringLength(env, text);
}
