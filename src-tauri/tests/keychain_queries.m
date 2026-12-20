// Compile the production query path with every Keychain call and prompt replaced.
#import <AppKit/AppKit.h>
#import <Security/Security.h>
#import <assert.h>

static NSDictionary *saved;
static NSString *expected;
static BOOL duplicate, cancel;
static int writes;
static NSData *testValue;

static void checkIdentity(NSDictionary *query) {
    assert([query[(__bridge id)kSecClass] isEqual:(__bridge id)kSecClassGenericPassword]);
    assert([query[(__bridge id)kSecAttrService] isEqual:@"app.devswitch.demo.secret.v1"]);
    assert([query[(__bridge id)kSecAttrAccount] isEqual:expected]);
}
static OSStatus lookup(CFDictionaryRef raw, CFTypeRef *out) {
    NSDictionary *query = (__bridge NSDictionary *)raw;
    checkIdentity(query);
    assert(!query[(__bridge id)kSecValueData]);
    assert(!query[(__bridge id)kSecReturnData]);
    if (!saved) return errSecItemNotFound;
    *out = CFBridgingRetain(duplicate ? @[saved,saved] : @[saved]);
    return errSecSuccess;
}
static OSStatus add(CFDictionaryRef raw, CFTypeRef *out) {
    NSMutableDictionary *query = [(__bridge NSDictionary *)raw mutableCopy];
    checkIdentity(query);
    assert(!saved && !out && query[(__bridge id)kSecValueData] == testValue);
    [query removeObjectForKey:(__bridge id)kSecValueData];
    query[(__bridge id)kSecValueRef] = [NSObject new];
    saved = query;
    writes++;
    return errSecSuccess;
}
static OSStatus mutate(CFDictionaryRef raw, CFDictionaryRef changes) {
    NSDictionary *query = (__bridge NSDictionary *)raw;
    checkIdentity(query);
    NSArray *items = query[(__bridge id)kSecMatchItemList];
    assert(items.count == 1 && items.firstObject == saved[(__bridge id)kSecValueRef]);
    assert([query[(__bridge id)kSecAttrGeneric] isEqual:saved[(__bridge id)kSecAttrGeneric]]);
    if (!changes) saved = nil;
    else assert([(__bridge NSDictionary *)changes objectForKey:(__bridge id)kSecValueData] == testValue);
    writes++;
    return errSecSuccess;
}
static int prompt(int op, NSString *key, NSString *account, NSString *name, NSData **value) {
    assert([account isEqual:expected] && [key isEqual:@"API_TOKEN"]);
    if (cancel) return -2;
    if (op != 3) *value = testValue;
    return 0;
}
#define DEVSWITCH_QUERY_TEST
#define SecItemCopyMatching lookup
#define SecItemAdd add
#define SecItemUpdate mutate
#define SecItemDelete(q) mutate(q, NULL)
#import "../src/keychain.m"

int main(void) {
    @autoreleasepool {
        expected = [@"a" stringByPaddingToLength:64 withString:@"a" startingAtIndex:0];
        testValue = [@"disposable" dataUsingEncoding:NSUTF8StringEncoding];
        const char *account = expected.UTF8String;
        assert(ds_keychain(1,account,"API_TOKEN","Set A") == 1);
        assert(ds_keychain(0,account,"API_TOKEN","Set A") == 1);
        assert(ds_keychain(3,account,"OTHER","Set A") == -1);
        duplicate = YES;
        assert(ds_keychain(3,account,"API_TOKEN","Set A") == -1);
        duplicate = NO;
        cancel = YES;
        assert(ds_keychain(3,account,"API_TOKEN","Set A") == -2);
        cancel = NO;
        assert(writes == 1);
        assert(ds_keychain(2,account,"API_TOKEN","Set A") == 1);
        assert(ds_keychain(3,account,"API_TOKEN","Set A") == 0);
        assert(writes == 3 && !saved);
    }
}
