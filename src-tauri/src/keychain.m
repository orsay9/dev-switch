#import <AppKit/AppKit.h>
#import <Security/Security.h>

// Registration and metadata entry point. No password, arbitrary query or service crosses FFI.
// 0 = metadata only, 1 = add, 2 = replace, 3 = unregister.
static NSString *const service = @"app.devswitch.demo.secret.v1";
#define K(name) ((__bridge NSString *)name)

static int inspect(NSDictionary *identity, NSData *marker, id *item) {
    NSMutableDictionary *query = identity.mutableCopy;
    query[K(kSecReturnAttributes)] = @YES;
    query[K(kSecReturnRef)] = @YES;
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
    *item = attrs[K(kSecValueRef)];
    return *item ? 1 : -1;
}

#ifndef DEVSWITCH_QUERY_TEST
static int prompt(int op, NSString *key, NSString *account, NSString *name, NSData **value) {
    NSAlert *alert = [NSAlert new];
    alert.messageText = [@"DevSwitch · " stringByAppendingString:key];
    alert.informativeText = [NSString stringWithFormat:@"세트: %@\n%@ · %@…\n%@", name,
        service, [account substringToIndex:12],
        op == 3 ? @"이 항목의 Keychain 등록을 해제합니다. 되돌릴 수 없습니다."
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

int ds_keychain(int op, const char *accountBytes, const char *keyBytes, const char *nameBytes) {
    @autoreleasepool {
        if (op < 0 || op > 3 || (op && !NSThread.isMainThread)) return -1;
        NSString *account = [NSString stringWithUTF8String:accountBytes];
        NSString *key = [NSString stringWithUTF8String:keyBytes];
        if (account.length != 64 || !key.length) return -1;
        NSDictionary *identity = @{ K(kSecClass): K(kSecClassGenericPassword),
            K(kSecAttrService): service, K(kSecAttrAccount): account };
        NSData *marker = [[@"DevSwitch:v1:" stringByAppendingString:key] dataUsingEncoding:NSUTF8StringEncoding];
        id item = nil;
        int found = inspect(identity, marker, &item);
        if (!op) return found;
        if (found < 0 || (op == 1 && found) || (op == 2 && !found)) return -1;

        NSData *value = nil;
        int approval = prompt(op, key, account, [NSString stringWithUTF8String:nameBytes], &value);
        if (approval) return approval;
        NSMutableDictionary *query = identity.mutableCopy;
        OSStatus status;
        if (op == 1) {
            query[K(kSecAttrGeneric)] = marker;
            query[K(kSecAttrLabel)] = [@"DevSwitch · " stringByAppendingString:key];
            query[K(kSecValueData)] = value;
            status = SecItemAdd((__bridge CFDictionaryRef)query, NULL);
        } else {
            if (!found) return inspect(identity, marker, &item) == 0 ? 0 : -1;
            query[K(kSecMatchItemList)] = @[item];
            query[K(kSecAttrGeneric)] = marker;
            status = op == 3 ? SecItemDelete((__bridge CFDictionaryRef)query)
                : SecItemUpdate((__bridge CFDictionaryRef)query,
                    (__bridge CFDictionaryRef)@{K(kSecValueData): value});
        }
        if (status != errSecSuccess) return -1;
        return inspect(identity, marker, &item);
    }
}
