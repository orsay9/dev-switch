#import <Foundation/Foundation.h>
#import <Security/Security.h>
#include <jni.h>

JNIEXPORT jbyteArray JNICALL Java_example_Identity_requirement(JNIEnv *env, jclass cls) {
    @autoreleasepool {
        SecCodeRef code = NULL;
        SecStaticCodeRef executable = NULL;
        SecRequirementRef requirement = NULL;
        CFDataRef data = NULL;
        if (!SecCodeCopySelf(0, &code) &&
            !SecCodeCopyStaticCode(code, 0, &executable) &&
            !SecCodeCopyDesignatedRequirement(executable, 0, &requirement))
            SecRequirementCopyData(requirement, 0, &data);
        if (requirement) CFRelease(requirement);
        if (executable) CFRelease(executable);
        if (code) CFRelease(code);
        if (!data) return NULL;
        NSData *bytes = CFBridgingRelease(data);
        jbyteArray result = (*env)->NewByteArray(env, (jsize)bytes.length);
        if (result) (*env)->SetByteArrayRegion(env, result, 0, (jsize)bytes.length, bytes.bytes);
        return result;
    }
}

JNIEXPORT jboolean JNICALL Java_example_Identity_matches(JNIEnv *env, jclass cls, jbyteArray bytes) {
    @autoreleasepool {
        jsize length = (*env)->GetArrayLength(env, bytes);
        NSMutableData *data = [NSMutableData dataWithLength:length];
        (*env)->GetByteArrayRegion(env, bytes, 0, length, data.mutableBytes);
        SecCodeRef code = NULL;
        SecRequirementRef requirement = NULL;
        BOOL matches = !SecRequirementCreateWithData((__bridge CFDataRef)data, 0, &requirement)
            && !SecCodeCopySelf(0, &code) && !SecCodeCheckValidity(code, 0, requirement);
        if (code) CFRelease(code);
        if (requirement) CFRelease(requirement);
        return matches;
    }
}
