#import <Security/Security.h>
#import <Foundation/Foundation.h>
#include <jni.h>

#define K(name) ((__bridge id)name)

static NSString *string(JNIEnv *env, jstring value) {
    jsize size = (*env)->GetStringLength(env, value);
    const jchar *chars = (*env)->GetStringChars(env, value, NULL);
    if (!chars) return nil;
    NSString *result = [NSString stringWithCharacters:chars length:size];
    (*env)->ReleaseStringChars(env, value, chars);
    return result;
}

JNIEXPORT jbyteArray JNICALL Java_local_secrets_MacKeychainSupplier_read(
    JNIEnv *env, jclass cls, jstring serviceName, jstring accountName) {
    @autoreleasepool {
        if (!serviceName || !accountName) return NULL;
        NSString *service = string(env, serviceName);
        if (!service.length) return NULL;
        NSString *account = string(env, accountName);
        if (!account.length) return NULL;
        NSDictionary *identity = @{K(kSecClass): K(kSecClassGenericPassword),
            K(kSecAttrService): service, K(kSecAttrAccount): account};
        NSMutableDictionary *query = identity.mutableCopy;
        query[K(kSecMatchLimit)] = K(kSecMatchLimitAll);
        query[K(kSecReturnAttributes)] = @YES;
        query[K(kSecReturnRef)] = @YES;
        CFTypeRef result = NULL;
        if (SecItemCopyMatching((__bridge CFDictionaryRef)query, &result)) return NULL;
        NSArray *matches = CFBridgingRelease(result);
        if (![matches isKindOfClass:NSArray.class] || matches.count != 1) return NULL;
        NSDictionary *attrs = matches.firstObject;
        if (![attrs isKindOfClass:NSDictionary.class] ||
            ![attrs[K(kSecAttrService)] isEqual:service] ||
            ![attrs[K(kSecAttrAccount)] isEqual:account] || !attrs[K(kSecValueRef)]) return NULL;

        query = identity.mutableCopy;
        query[K(kSecMatchItemList)] = @[attrs[K(kSecValueRef)]];
        query[K(kSecMatchLimit)] = K(kSecMatchLimitOne);
        query[K(kSecReturnData)] = @YES;
        result = NULL;
        if (SecItemCopyMatching((__bridge CFDictionaryRef)query, &result)) return NULL;
        NSData *data = CFBridgingRelease(result);
        if (![data isKindOfClass:NSData.class] || !data.length || data.length > 4096) return NULL;
        jbyteArray bytes = (*env)->NewByteArray(env, (jsize)data.length);
        if (bytes) (*env)->SetByteArrayRegion(env, bytes, 0, (jsize)data.length, data.bytes);
        return bytes;
    }
}
