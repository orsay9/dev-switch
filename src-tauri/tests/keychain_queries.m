// Exercise the production worker, main-queue prompt and auth callback with no real user data.
#import <AppKit/AppKit.h>
#import <LocalAuthentication/LocalAuthentication.h>
#import <Security/Security.h>
#import <assert.h>

static NSDictionary *saved;
static NSString *expected;
static NSData *testValue;
static BOOL duplicate, unavailable, configChanged;
static int promptResult, lastPrompt, writes, contexts, evaluations, invalidations;
static NSInteger authError;
static void (^externalEdit)(void);

@interface MockContext : NSObject
@end
@implementation MockContext
- (BOOL)canEvaluatePolicy:(LAPolicy)policy error:(NSError **)error {
    assert(!NSThread.isMainThread && policy == LAPolicyDeviceOwnerAuthentication);
    assert(lastPrompt == 2 || lastPrompt == 3);
    contexts++;
    return !unavailable;
}
- (void)evaluatePolicy:(LAPolicy)policy localizedReason:(NSString *)reason
                 reply:(void (^)(BOOL, NSError *))reply {
    assert(policy == LAPolicyDeviceOwnerAuthentication && !unavailable);
    assert([reason containsString:lastPrompt == 2 ? @"교체" : saved ? @"삭제" : @"등록"]);
    evaluations++;
    // If the worker holds up the main queue this reply can never arrive.
    dispatch_async(dispatch_get_main_queue(), ^{
        if (externalEdit) externalEdit();
        reply(!authError, authError ? [NSError errorWithDomain:LAErrorDomain code:authError userInfo:nil] : nil);
    });
}
- (void)invalidate { invalidations++; }
@end

static void checkIdentity(NSDictionary *query) {
    assert(!NSThread.isMainThread);
    assert([query[(__bridge id)kSecClass] isEqual:(__bridge id)kSecClassGenericPassword]);
    assert([query[(__bridge id)kSecAttrService] isEqual:@"app.devswitch.demo.secret.v1"]);
    assert([query[(__bridge id)kSecAttrAccount] isEqual:expected]);
}
static OSStatus lookup(CFDictionaryRef raw, CFTypeRef *out) {
    NSDictionary *query = (__bridge NSDictionary *)raw;
    checkIdentity(query);
    assert(!query[(__bridge id)kSecValueData] && !query[(__bridge id)kSecReturnData]);
    assert(query[(__bridge id)kSecReturnAttributes] && query[(__bridge id)kSecReturnRef]);
    if (!saved) return errSecItemNotFound;
    NSMutableDictionary *result = saved.mutableCopy;
    if (!query[(__bridge id)kSecReturnPersistentRef])
        [result removeObjectForKey:(__bridge id)kSecValuePersistentRef];
    *out = CFBridgingRetain(duplicate ? @[result,result] : @[result]);
    return errSecSuccess;
}
static OSStatus add(CFDictionaryRef raw, CFTypeRef *out) {
    NSMutableDictionary *query = [(__bridge NSDictionary *)raw mutableCopy];
    checkIdentity(query);
    assert(!saved && !out && query[(__bridge id)kSecValueData] == testValue);
    [query removeObjectForKey:(__bridge id)kSecValueData];
    query[(__bridge id)kSecValueRef] = [NSObject new];
    query[(__bridge id)kSecValuePersistentRef] = [NSUUID.UUID.UUIDString dataUsingEncoding:NSUTF8StringEncoding];
    query[(__bridge id)kSecAttrModificationDate] = [NSDate date];
    saved = query;
    writes++;
    return errSecSuccess;
}
static OSStatus mutate(CFDictionaryRef raw, CFDictionaryRef changes) {
    NSDictionary *query = (__bridge NSDictionary *)raw;
    checkIdentity(query);
    assert(!authError && !unavailable && !configChanged && !externalEdit);
    assert(evaluations && invalidations == evaluations);
    NSArray *items = query[(__bridge id)kSecMatchItemList];
    assert(items.count == 1 && items.firstObject == saved[(__bridge id)kSecValueRef]);
    assert([query[(__bridge id)kSecAttrGeneric] isEqual:saved[(__bridge id)kSecAttrGeneric]]);
    if (!changes) saved = nil;
    else assert([(__bridge NSDictionary *)changes objectForKey:(__bridge id)kSecValueData] == testValue);
    writes++;
    return errSecSuccess;
}
static int prompt(int op, NSString *key, NSString *account, NSString *name, NSData **value) {
    assert(NSThread.isMainThread);
    assert([account isEqual:expected] && [key isEqual:@"API_TOKEN"]);
    lastPrompt = op;
    if (op != 3) *value = testValue;
    return promptResult;
}
#define DEVSWITCH_QUERY_TEST
#define LAContext MockContext
#define SecItemCopyMatching lookup
#define SecItemAdd add
#define SecItemUpdate mutate
#define SecItemDelete(q) mutate(q, NULL)
#import "../src/keychain.m"

static bool unchanged(const void *config) {
    assert(!NSThread.isMainThread && config == &configChanged);
    return !configChanged;
}
static int run(int op) {
    lastPrompt = 0;
    return ds_keychain(op, expected.UTF8String, "API_TOKEN", "Set A", unchanged, &configChanged);
}

static void testQueries(void) {
    expected = [@"a" stringByPaddingToLength:64 withString:@"a" startingAtIndex:0];
    testValue = [@"disposable" dataUsingEncoding:NSUTF8StringEncoding];
    assert(run(1) == 1 && run(0) == 1 && !lastPrompt);
    assert(ds_keychain(3,expected.UTF8String,"OTHER","Set A",unchanged,&configChanged) == -1);
    duplicate = YES;
    assert(run(3) == -1 && !lastPrompt);
    duplicate = NO;
    promptResult = -2;
    assert(run(2) == -2 && run(3) == -2);
    promptResult = -3;
    assert(run(2) == -3);
    promptResult = 0;
    assert(contexts == 0 && writes == 1);

    NSDictionary *original = saved;
    for (int op = 2; op <= 3; op++) {
        int before = contexts;
        unavailable = YES;
        assert(run(op) == -4);
        unavailable = NO;
        authError = LAErrorUserCancel;
        assert(run(op) == -2);
        authError = LAErrorSystemCancel;
        assert(run(op) == -2);
        authError = LAErrorAppCancel;
        assert(run(op) == -2);
        authError = LAErrorAuthenticationFailed;
        assert(run(op) == -5);
        authError = 0;
        configChanged = YES;
        assert(run(op) == -6);
        configChanged = NO;
        assert(saved == original && contexts == before + 6);
        externalEdit = ^{ saved = nil; };
        assert(run(op) == -6);
        saved = original;
        externalEdit = ^{
            NSMutableDictionary *copy = saved.mutableCopy;
            copy[K(kSecAttrModificationDate)] = NSDate.distantFuture;
            saved = copy;
        };
        assert(run(op) == -6);
        saved = original;
        externalEdit = ^{
            NSMutableDictionary *copy = saved.mutableCopy;
            copy[K(kSecValuePersistentRef)] = [NSData data];
            saved = copy;
        };
        assert(run(op) == -6);
        saved = original;
        externalEdit = nil;
        assert(writes == 1 && contexts == before + 9);
    }
    int before = evaluations;
    assert(run(2) == 1 && run(3) == 0);
    assert(evaluations == before + 2 && writes == 3 && !saved);
    assert(run(2) == -1 && !lastPrompt);
    authError = LAErrorUserCancel;
    assert(run(3) == -2);
    authError = 0;
    externalEdit = ^{ saved = original; };
    assert(run(3) == -6 && saved == original);
    saved = nil;
    externalEdit = nil;
    assert(run(3) == 0 && writes == 3);
    assert(evaluations == before + 5 && invalidations == evaluations);
}

int main(void) {
    @autoreleasepool {
        assert(run(2) == -1); // Never synchronously wait on the main thread.
        dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0), ^{
            @autoreleasepool {
                testQueries();
                CFRunLoopStop(CFRunLoopGetMain());
            }
        });
        assert(CFRunLoopRunInMode(kCFRunLoopDefaultMode, 10, false) == kCFRunLoopRunStopped);
        puts("PASS: Keychain queries, authentication decisions, stale targets and retries");
    }
}
