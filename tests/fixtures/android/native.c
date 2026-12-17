#include <android/log.h>
#include <jni.h>

#if defined(EXPECTED_API) && __ANDROID_API__ != EXPECTED_API
#error "C compiler did not receive the requested minSdk"
#endif

jint native_length(JNIEnv *env, jstring text) {
    __android_log_write(ANDROID_LOG_INFO, "Probe", "length");
    return (*env)->GetStringLength(env, text);
}
