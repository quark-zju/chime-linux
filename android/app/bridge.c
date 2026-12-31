#include <jni.h>
#include <stdint.h>
#include <stddef.h>

extern int32_t chime_android_event(int32_t code, uint8_t *data, size_t size);
extern void chime_android_settings(
    const uint8_t *root, size_t root_size, int32_t operation,
    const uint8_t *payload, size_t payload_size, void *context,
    void (*result)(void *, const uint8_t *, size_t));

JNIEXPORT jint JNICALL Java_io_github_quarkzju_chime_Keyboard_event(
    JNIEnv *env, jobject self, jint code, jobject buffer) {
    (void)self;
    jlong size = (*env)->GetDirectBufferCapacity(env, buffer);
    if (size <= 0) return -1;
    return chime_android_event(code, (*env)->GetDirectBufferAddress(env, buffer),
                               (size_t)size);
}

struct settings_result {
    JNIEnv *env;
    jbyteArray bytes;
};

static void copy_settings_result(void *opaque, const uint8_t *data, size_t size) {
    if (size > INT32_MAX) return;
    struct settings_result *result = opaque;
    JNIEnv *env = result->env;
    jbyteArray bytes = (*env)->NewByteArray(env, (jsize)size);
    if (bytes == NULL) return;
    (*env)->SetByteArrayRegion(env, bytes, 0, (jsize)size, (const jbyte *)data);
    result->bytes = bytes;
}

JNIEXPORT jbyteArray JNICALL Java_io_github_quarkzju_chime_NativeSettings_request(
    JNIEnv *env, jobject self, jbyteArray root, jint operation, jbyteArray payload) {
    (void)self;
    if (root == NULL || payload == NULL) return NULL;
    jsize root_size = (*env)->GetArrayLength(env, root);
    jsize payload_size = (*env)->GetArrayLength(env, payload);
    if (root_size <= 0) return NULL;
    jbyte *root_data = (*env)->GetByteArrayElements(env, root, NULL);
    if (root_data == NULL) return NULL;
    jbyte empty = 0;
    jbyte *payload_data = payload_size == 0
        ? &empty : (*env)->GetByteArrayElements(env, payload, NULL);
    struct settings_result result = { env, NULL };
    if (payload_data != NULL) {
        chime_android_settings(
            (const uint8_t *)root_data, (size_t)root_size, operation,
            (const uint8_t *)payload_data, (size_t)payload_size, &result, copy_settings_result);
        if (payload_size != 0) {
            (*env)->ReleaseByteArrayElements(env, payload, payload_data, JNI_ABORT);
        }
    }
    (*env)->ReleaseByteArrayElements(env, root, root_data, JNI_ABORT);
    return result.bytes;
}
