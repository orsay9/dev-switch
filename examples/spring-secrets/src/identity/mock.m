#import <Foundation/Foundation.h>
#import <Security/Security.h>
#include <assert.h>

// Replace every Security query at compile time; never linked into the real reader.
static OSStatus lookup(CFDictionaryRef raw, CFTypeRef *result) {
    NSDictionary *query = (__bridge NSDictionary *)raw;
    assert([query[(__bridge id)kSecClass] isEqual:(__bridge id)kSecClassGenericPassword]);
    assert([query[(__bridge id)kSecAttrService] isEqual:@"fixture"]);
    NSString *account = query[(__bridge id)kSecAttrAccount];
    if ([account isEqual:@"missing"]) return errSecItemNotFound;
    if (query[(__bridge id)kSecReturnData]) {
        NSArray *items = query[(__bridge id)kSecMatchItemList];
        assert(items.count == 1 && [items.firstObject isEqual:@"ref"]);
        assert([query[(__bridge id)kSecMatchLimit] isEqual:(__bridge id)kSecMatchLimitOne]);
        if ([account isEqual:@"deny"]) return errSecAuthFailed;
        assert([account isEqual:@"ok"]);
        *result = CFBridgingRetain([@"가상 값" dataUsingEncoding:NSUTF8StringEncoding]);
    } else {
        assert([query[(__bridge id)kSecMatchLimit] isEqual:(__bridge id)kSecMatchLimitAll]);
        NSMutableDictionary *attrs = query.mutableCopy;
        attrs[(__bridge id)kSecValueRef] = @"ref";
        if ([account isEqual:@"wrong"]) attrs[(__bridge id)kSecAttrAccount] = @"other";
        *result = CFBridgingRetain([account isEqual:@"duplicate"] ? @[attrs, attrs] : @[attrs]);
    }
    return errSecSuccess;
}
#define SecItemCopyMatching lookup
#import "../mac/keychain.m"
