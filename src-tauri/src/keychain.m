#import <AppKit/AppKit.h>
#import <LocalAuthentication/LocalAuthentication.h>
#import <Security/Security.h>
#include <stdbool.h>

// Registration and metadata entry point. No password, arbitrary query or service crosses FFI.
// 0 metadata, 1 add, 2 replace, 3 remove, 4 migrate, 5 remove previous.
static NSString *const service = @"app.devswitch.demo.secret.v1";
#define K(name) ((__bridge NSString *)name)

static int inspect(NSDictionary *identity, NSData *marker, NSDictionary **item) {
    NSMutableDictionary *query = identity.mutableCopy;
    [query removeObjectForKey:K(kSecAttrLabel)]; // Search the entire address, including foreign labels.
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
        ![attrs[K(kSecAttrService)] isEqual:identity[K(kSecAttrService)]] ||
        ![attrs[K(kSecAttrAccount)] isEqual:identity[K(kSecAttrAccount)]] ||
        ![attrs[K(kSecAttrGeneric)] isEqual:marker]) return -7;
    if (![attrs[K(kSecAttrLabel)] isEqual:identity[K(kSecAttrLabel)]]) return -1;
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
    NSString *reason = op == 4 ? @"기존 항목을 유지하고 새 형식으로 등록합니다." : op == 2 ? @"Keychain에 저장된 비밀값을 교체합니다."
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


static BOOL validField(NSString *value) {
    if (![value stringByTrimmingCharactersInSet:NSCharacterSet.whitespaceAndNewlineCharacterSet].length) return NO;
    for (NSUInteger i = 0; i < value.length; i++) {
        unichar c = [value characterAtIndex:i];
        if (c < 32 || (c >= 127 && c <= 159) || (c >= 0x2028 && c <= 0x202e) ||
            (c >= 0x2066 && c <= 0x2069)) return NO;
    }
    return YES;
}

static NSDictionary *address(NSString *key, NSString *account, BOOL legacy) {
    return @{K(kSecClass):K(kSecClassGenericPassword), K(kSecAttrService):legacy ? service : key,
        K(kSecAttrAccount):account, K(kSecAttrLabel):legacy ? [@"DevSwitch · " stringByAppendingString:key] : key};
}
static NSString *descriptionFor(NSDictionary *item) {
    return [NSString stringWithFormat:@"이름  %@\nService  %@\nAccount  %@",
        item[K(kSecAttrLabel)], item[K(kSecAttrService)], item[K(kSecAttrAccount)]];
}
static NSString *confirmation(int op, NSString *name, NSDictionary *item, NSDictionary *other) {
    NSString *action = op == 5 ? @"기존 형식의 등록을 해제합니다. 이전 주소를 쓰는 앱은 더 이상 읽을 수 없습니다."
        : op == 4 ? @"새 주소에 비밀값을 다시 입력하세요. 본인 인증 후 등록하며 기존 연동은 유지됩니다."
        : op == 3 ? @"본인 인증 후 등록을 해제합니다. 삭제한 값은 복구할 수 없습니다."
        : op == 2 ? @"본인 인증 후 교체할 새 비밀값을 입력하세요." : @"Keychain에 저장할 비밀값을 입력하세요.";
    return [NSString stringWithFormat:@"세트  %@\n%@\n%@%@",name,descriptionFor(item),action,
        other ? [@"\n\n유지할 항목\n" stringByAppendingString:descriptionFor(other)] : @""];
}

#ifndef DEVSWITCH_QUERY_TEST
static int prompt(int op, NSString *text, NSData **value) {
    NSAlert *alert = [NSAlert new];
    BOOL removing = op == 3 || op == 5;
    alert.messageText = op == 4 ? @"새 형식으로 등록" : removing ? @"Keychain 등록 해제" :
        op == 2 ? @"Keychain 교체" : @"Keychain 등록";
    alert.informativeText = text;
    [alert addButtonWithTitle:removing ? @"등록 해제" : op == 2 ? @"교체" : @"등록"];
    [alert addButtonWithTitle:@"취소"].keyEquivalent = @"\033";
    NSSecureTextField *field = nil;
    if (!removing) {
        field = [[NSSecureTextField alloc] initWithFrame:NSMakeRect(0, 0, 320, 26)];
        alert.accessoryView = field;
        alert.window.initialFirstResponder = field;
    }
    BOOL accepted = [alert runModal] == NSAlertFirstButtonReturn;
    *value = accepted ? [field.stringValue dataUsingEncoding:NSUTF8StringEncoding] : nil;
    field.stringValue = @"";
    if (!accepted) return -2;
    if (!removing && (!(*value).length || (*value).length > 4096)) return -3;
    return 0;
}
#endif

static BOOL unchangedItem(NSDictionary *identity, NSData *marker, NSDictionary *item) {
    NSDictionary *current = nil;
    if (inspect(identity, marker, &current) != (item ? 1 : 0)) return NO;
    return !item || ([item[K(kSecValuePersistentRef)] isEqual:current[K(kSecValuePersistentRef)]] &&
        [item[K(kSecAttrModificationDate)] isEqual:current[K(kSecAttrModificationDate)]]);
}

int ds_keychain(int op, const char *accountBytes, const char *keyBytes, const char *nameBytes,
                const char *markerBytes, bool legacy, const char *otherAccount, const char *otherMarker,
                bool (*unchanged)(const void *), const void *config) {
    @autoreleasepool {
        if (op < 0 || op > 5 || (op && (NSThread.isMainThread || !unchanged || !config))) return -1;
        NSString *account = [NSString stringWithUTF8String:accountBytes];
        NSString *key = [NSString stringWithUTF8String:keyBytes];
        BOOL adding = op == 1 || op == 4;
        if (!validField(key) || !validField(account) || (adding && legacy) || (op == 5 && !legacy)) return -1;
        NSDictionary *identity = address(key, account, legacy);
        NSData *marker = [[NSString stringWithUTF8String:markerBytes] dataUsingEncoding:NSUTF8StringEncoding];
        if (!marker.length) return -1;
        NSDictionary *item = nil;
        int found = inspect(identity, marker, op ? &item : NULL);
        if (!op || found < 0) return found;
        if (adding && found) return -7;
        if (op == 2 && !found) return -1;
        NSDictionary *other = nil, *companion = nil;
        NSData *secondMarker = nil;
        if (op == 4 || op == 5) {
            NSString *second = [NSString stringWithUTF8String:otherAccount];
            if (!validField(second)) return -1;
            other = address(key, second, !legacy);
            secondMarker = [[NSString stringWithUTF8String:otherMarker] dataUsingEncoding:NSUTF8StringEncoding];
            if (!secondMarker.length || inspect(other, secondMarker, &companion) != 1) return -6;
        }
        NSString *text = confirmation(op, [NSString stringWithUTF8String:nameBytes], identity, other);
        __block NSData *value = nil;
        __block int approval = -1;
        dispatch_sync(dispatch_get_main_queue(), ^{
            @autoreleasepool {
                NSData *input = nil;
                approval = prompt(op, text, &input);
                if (!approval) value = input;
            }
        });
        if (approval) return approval;
        if (op != 1) {
            int auth = authenticate(op, found);
            if (auth) return auth;
        }
        if (!unchanged(config) || (other && !unchangedItem(other, secondMarker, companion))) return -6;
        NSMutableDictionary *query = identity.mutableCopy;
        query[K(kSecAttrGeneric)] = marker;
        OSStatus status;
        if (adding) {
            int now = inspect(identity, marker, NULL);
            if (now) return now == -1 ? -1 : -7;
            query[K(kSecValueData)] = value;
            status = SecItemAdd((__bridge CFDictionaryRef)query, NULL);
            if (status == errSecDuplicateItem) return -7;
        } else {
            if (!unchangedItem(identity, marker, item)) return -6;
            if (!found) return 0;
            query[K(kSecMatchItemList)] = @[item[K(kSecValueRef)]];
            status = op != 2 ? SecItemDelete((__bridge CFDictionaryRef)query)
                : SecItemUpdate((__bridge CFDictionaryRef)query,
                    (__bridge CFDictionaryRef)@{K(kSecValueData): value});
        }
        if (status != errSecSuccess) return -1;
        int verified = inspect(identity, marker, NULL);
        // The new item may already exist even if the follow-up query cannot see it.
        if (adding && verified != 1) return -8;
        return verified < 0 ? -1 : verified;
    }
}
