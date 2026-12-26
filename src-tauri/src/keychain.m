#import <AppKit/AppKit.h>
#import <LocalAuthentication/LocalAuthentication.h>
#import <Security/Security.h>
#include <stdbool.h>

// Registration and metadata entry point. No password, arbitrary query or service crosses FFI.
// 0 = metadata only, 1 = add, 2 = replace, 3 = unregister.
static NSString *const service = @"app.devswitch.demo.secret.v1";
#define K(name) ((__bridge NSString *)name)

static int inspect(NSDictionary *identity, NSData *marker, NSDictionary **item) {
    NSMutableDictionary *query = identity.mutableCopy;
    query[K(kSecReturnAttributes)] = @YES;
    query[K(kSecReturnRef)] = @YES;
    if (item) query[K(kSecReturnPersistentRef)] = @YES;
    query[K(kSecMatchLimit)] = K(kSecMatchLimitAll);
    CFTypeRef result = NULL;
    OSStatus status = SecItemCopyMatching((__bridge CFDictionaryRef)query, &result);
    if (status == errSecItemNotFound) return 0;
    if (status != errSecSuccess) return -1;
    NSArray *matches = CFBridgingRelease(result);
    if (![matches isKindOfClass:NSArray.class] || matches.count != 1) return -1;
    NSDictionary *attrs = matches.firstObject;
    if (![attrs isKindOfClass:NSDictionary.class] ||
        ![attrs[K(kSecAttrService)] isEqual:service] ||
        ![attrs[K(kSecAttrAccount)] isEqual:identity[K(kSecAttrAccount)]] ||
        ![attrs[K(kSecAttrGeneric)] isEqual:marker]) return -1;
    if (!attrs[K(kSecValueRef)]) return -1;
    if (item) {
        if (![attrs[K(kSecValuePersistentRef)] isKindOfClass:NSData.class] ||
            ![attrs[K(kSecAttrModificationDate)] isKindOfClass:NSDate.class]) return -1;
        *item = attrs;
    }
    return 1;
}

// Only the blocking worker waits. Each change has its own context and one decision.
static int authenticate(int op, BOOL found) {
    LAContext *context = [LAContext new];
    LAPolicy policy = LAPolicyDeviceOwnerAuthentication;
    if (![context canEvaluatePolicy:policy error:nil]) return -4;
    NSString *reason = op == 2 ? @"Keychain에 저장된 비밀값을 교체합니다."
        : found ? @"Keychain에서 비밀값을 삭제합니다." : @"누락된 Keychain 항목의 등록을 해제합니다.";
    dispatch_semaphore_t done = dispatch_semaphore_create(0);
    __block int result = -5;
    [context evaluatePolicy:policy localizedReason:reason reply:^(BOOL success, NSError *error) {
        if (success && !error) result = 0;
        else if ([error.domain isEqualToString:LAErrorDomain] &&
                 (error.code == LAErrorUserCancel || error.code == LAErrorSystemCancel ||
                  error.code == LAErrorAppCancel)) result = -2;
        dispatch_semaphore_signal(done);
    }];
    dispatch_semaphore_wait(done, DISPATCH_TIME_FOREVER);
    [context invalidate];
    return result;
}

#ifndef DEVSWITCH_QUERY_TEST
static int prompt(int op, NSString *key, NSString *account, NSString *name, NSData **value) {
    NSAlert *alert = [NSAlert new];
    alert.messageText = [@"DevSwitch · " stringByAppendingString:key];
    alert.informativeText = [NSString stringWithFormat:@"세트: %@\n%@ · %@…\n%@", name,
        service, [account substringToIndex:12],
        op == 3 ? @"본인 인증 후 Keychain 등록을 해제합니다. 삭제한 값은 되돌릴 수 없습니다."
        : op == 2 ? @"새 비밀값을 입력하세요. 본인 인증 후 기존 값을 교체합니다."
            : @"새 비밀값을 입력하세요. Keychain에만 저장하고 환경변수로 내보내지 않습니다."];
    [alert addButtonWithTitle:op == 3 ? @"등록 해제" : op == 2 ? @"교체" : @"등록"];
    [alert addButtonWithTitle:@"취소"].keyEquivalent = @"\033";
    NSSecureTextField *field = nil;
    if (op != 3) {
        field = [[NSSecureTextField alloc] initWithFrame:NSMakeRect(0, 0, 320, 26)];
        alert.accessoryView = field;
        alert.window.initialFirstResponder = field;
    }
    BOOL accepted = [alert runModal] == NSAlertFirstButtonReturn;
    *value = accepted ? [field.stringValue dataUsingEncoding:NSUTF8StringEncoding] : nil;
    field.stringValue = @"";
    if (!accepted) return -2;
    if (op != 3 && (!(*value).length || (*value).length > 4096)) return -3;
    return 0;
}
#endif

int ds_keychain(int op, const char *accountBytes, const char *keyBytes, const char *nameBytes,
                bool (*unchanged)(const void *), const void *config) {
    @autoreleasepool {
        if (op < 0 || op > 3 || (op && (NSThread.isMainThread || !unchanged || !config))) return -1;
        NSString *account = [NSString stringWithUTF8String:accountBytes];
        NSString *key = [NSString stringWithUTF8String:keyBytes];
        if (account.length != 64 || !key.length) return -1;
        NSDictionary *identity = @{ K(kSecClass): K(kSecClassGenericPassword),
            K(kSecAttrService): service, K(kSecAttrAccount): account };
        NSData *marker = [[@"DevSwitch:v1:" stringByAppendingString:key] dataUsingEncoding:NSUTF8StringEncoding];
        NSDictionary *item = nil;
        int found = inspect(identity, marker, op >= 2 ? &item : NULL);
        if (!op) return found;
        if (found < 0 || (op == 1 && found) || (op == 2 && !found)) return -1;

        __block NSData *value = nil;
        __block int approval = -1;
        dispatch_sync(dispatch_get_main_queue(), ^{
            @autoreleasepool {
                NSData *input = nil;
                approval = prompt(op, key, account, [NSString stringWithUTF8String:nameBytes], &input);
                if (!approval) value = input;
            }
        });
        if (approval) return approval;
        if (op == 2 || op == 3) {
            int auth = authenticate(op, found);
            if (auth) return auth;
        }
        // The application lock cannot prevent edits by another process while the user decides.
        if (!unchanged(config)) return -6;
        NSMutableDictionary *query = identity.mutableCopy;
        OSStatus status;
        if (op == 1) {
            query[K(kSecAttrGeneric)] = marker;
            query[K(kSecAttrLabel)] = [@"DevSwitch · " stringByAppendingString:key];
            query[K(kSecValueData)] = value;
            status = SecItemAdd((__bridge CFDictionaryRef)query, NULL);
        } else {
            NSDictionary *current = nil;
            if (inspect(identity, marker, &current) != found) return -6;
            if (!found) return 0;
            if (![item[K(kSecValuePersistentRef)] isEqual:current[K(kSecValuePersistentRef)]] ||
                ![item[K(kSecAttrModificationDate)] isEqual:current[K(kSecAttrModificationDate)]]) return -6;
            query[K(kSecMatchItemList)] = @[item[K(kSecValueRef)]];
            query[K(kSecAttrGeneric)] = marker;
            status = op == 3 ? SecItemDelete((__bridge CFDictionaryRef)query)
                : SecItemUpdate((__bridge CFDictionaryRef)query,
                    (__bridge CFDictionaryRef)@{K(kSecValueData): value});
        }
        if (status != errSecSuccess) return -1;
        return inspect(identity, marker, NULL);
    }
}
