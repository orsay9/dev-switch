// Exercise the production worker, main-queue prompt and auth callback with no real user data.
#import <AppKit/AppKit.h>
#import <LocalAuthentication/LocalAuthentication.h>
#import <Security/Security.h>
#import <assert.h>

static NSDictionary *saved, *retained;
static NSString *former;
static BOOL denied, hideCreated;
static NSString *expected;
static BOOL legacy, race;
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
    assert(lastPrompt >= 2 && lastPrompt <= 5);
    contexts++;
    return !unavailable;
}
- (void)evaluatePolicy:(LAPolicy)policy localizedReason:(NSString *)reason
                 reply:(void (^)(BOOL, NSError *))reply {
    assert(policy == LAPolicyDeviceOwnerAuthentication && !unavailable);
    assert([reason containsString:lastPrompt == 2 ? @"교체" : lastPrompt == 4 ? @"등록" : saved ? @"삭제" : @"등록"]);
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
    if (former && [query[(__bridge id)kSecAttrAccount] isEqual:former]) {
        assert([query[(__bridge id)kSecAttrService] isEqual:@"app.devswitch.demo.secret.v1"]);
        return;
    }
    assert([query[(__bridge id)kSecAttrService] isEqual:legacy ? @"app.devswitch.demo.secret.v1" : @"test"]);
    assert([query[(__bridge id)kSecAttrAccount] isEqual:expected]);
}
static OSStatus lookup(CFDictionaryRef raw, CFTypeRef *out) {
    NSDictionary *query = (__bridge NSDictionary *)raw;
    checkIdentity(query);
    assert(!query[(__bridge id)kSecValueData] && !query[(__bridge id)kSecReturnData]);
    assert(query[(__bridge id)kSecReturnAttributes] && query[(__bridge id)kSecReturnRef]);
    if (denied) return errSecAuthFailed;
    NSDictionary *item = [query[(__bridge id)kSecAttrAccount] isEqual:former] ? retained : saved;
    if (!item || (hideCreated && item == saved)) return errSecItemNotFound;
    NSMutableDictionary *result = item.mutableCopy;
    if (!query[(__bridge id)kSecReturnPersistentRef])
        [result removeObjectForKey:(__bridge id)kSecValuePersistentRef];
    *out = CFBridgingRetain(duplicate ? @[result,result] : @[result]);
    return errSecSuccess;
}
static OSStatus add(CFDictionaryRef raw, CFTypeRef *out) {
    NSMutableDictionary *query = [(__bridge NSDictionary *)raw mutableCopy];
    checkIdentity(query);
    if (race) return errSecDuplicateItem;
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
    if ([query[(__bridge id)kSecAttrAccount] isEqual:former]) {
        assert(!changes && items.count == 1 && items.firstObject == retained[(__bridge id)kSecValueRef]);
        assert([query[(__bridge id)kSecAttrGeneric] isEqual:retained[(__bridge id)kSecAttrGeneric]]);
        retained = nil;
        writes++;
        return errSecSuccess;
    }
    assert(items.count == 1 && items.firstObject == saved[(__bridge id)kSecValueRef]);
    assert([query[(__bridge id)kSecAttrGeneric] isEqual:saved[(__bridge id)kSecAttrGeneric]]);
    if (!changes) saved = nil;
    else assert([(__bridge NSDictionary *)changes objectForKey:(__bridge id)kSecValueData] == testValue);
    writes++;
    return errSecSuccess;
}
static int prompt(int op, NSString *text, NSData **value) {
    assert(NSThread.isMainThread);
    if (op == 3 || op == 5) {
        assert([text containsString:expected] && [text containsString:@"test"]);
        assert([text containsString:@"Set A"] && [text containsString:@"등록을 해제"]);
    } else {
        assert([text isEqual:@"Keychain에 저장할 비밀값을 입력하세요."]);
    }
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
    return ds_keychain(op, expected.UTF8String, "test", "Set A", legacy ? "DevSwitch:v1:test" : "DevSwitch:v2:mock", legacy, "", "", unchanged, &configChanged);
}

// External app fixture. Match public attributes only, without reading ownership metadata.
static NSArray *consumer(NSDictionary *filter) {
    NSMutableArray *matches = [NSMutableArray array];
    for (NSDictionary *item in retained ? @[saved,retained] : @[saved]) {
        BOOL matchesAll = YES;
        for (NSString *key in filter) if (![filter[key] isEqual:item[key]]) matchesAll = NO;
        if (matchesAll) [matches addObject:item];
    }
    return matches;
}
static int transition(BOOL remove) {
    return remove ? ds_keychain(5,former.UTF8String,"test","Set A","DevSwitch:v1:test",true,
                                expected.UTF8String,"DevSwitch:v2:mock",unchanged,&configChanged)
                  : ds_keychain(4,expected.UTF8String,"test","Set A","DevSwitch:v2:mock",false,
                                former.UTF8String,"DevSwitch:v1:test",unchanged,&configChanged);
}
static int rollback(void) {
    return ds_keychain(3, expected.UTF8String, "test", "Set A", "DevSwitch:v2:mock", false,
                       former.UTF8String, "DevSwitch:v1:test", unchanged, &configChanged);
}
static void testQueries(void) {
    expected = @"test";
    assert(!validField(@"  ") && !validField(@"a\nb") && validField(@"한글.X-y"));
    for (NSNumber *op in @[@1, @2, @4]) {
        NSString *text = confirmation(op.intValue, @"로컬 개발", address(@"test",@"DevSwitch",NO), address(@"test",@"old",YES));
        assert([text isEqual:@"Keychain에 저장할 비밀값을 입력하세요."]);
    }
    NSString *retire = confirmation(5,@"로컬 개발",address(@"test",@"old",YES),address(@"test",@"x",NO));
    assert([retire containsString:@"Account  old"] && [retire containsString:@"Account  x"]);
    race = YES;
    assert(run(1) == -7 && !saved);
    race = NO;
    testValue = [@"disposable" dataUsingEncoding:NSUTF8StringEncoding];
    assert(run(1) == 1 && run(0) == 1 && !lastPrompt);
    assert(ds_keychain(3,expected.UTF8String,"test","Set A","foreign",false,"","",unchanged,&configChanged) == -7);
    assert([saved[K(kSecAttrLabel)] isEqual:@"test"]);
    assert([consumer(@{K(kSecAttrService):@"test"}) isEqual:@[saved]]);
    assert(([consumer(@{K(kSecAttrService):@"test", K(kSecAttrAccount):@"test"}) isEqual:@[saved]]));
    assert([consumer(@{K(kSecAttrLabel):@"test"}) isEqual:@[saved]]);
    denied = YES;
    assert(run(0)==-1 && run(3)==-1 && !lastPrompt);
    denied = NO;
    assert(run(1)==-7 && !lastPrompt);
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
    legacy = YES;
    expected = [@"a" stringByPaddingToLength:64 withString:@"a" startingAtIndex:0];
    NSMutableDictionary *old = original.mutableCopy;
    [old addEntriesFromDictionary:address(@"test", expected, YES)];
    old[K(kSecAttrGeneric)] = [@"DevSwitch:v1:test" dataUsingEncoding:NSUTF8StringEncoding];
    saved = old;
    assert(run(0)==1 && run(2)==1 && run(3)==0);
    legacy = NO;
    former = expected;
    expected = @"x";
    retained = old;
    before = evaluations;
    authError = LAErrorUserCancel;
    assert(transition(NO)==-2 && !saved && retained==old);
    authError = 0;
    externalEdit = ^{
        NSMutableDictionary *copy = old.mutableCopy;
        copy[K(kSecAttrModificationDate)] = NSDate.distantFuture;
        retained = copy;
    };
    assert(transition(NO)==-6 && !saved);
    externalEdit = nil;
    retained = old;
    hideCreated = YES;
    assert(transition(NO)==-8 && saved && retained==old);
    hideCreated = NO;
    assert(run(0)==1 && transition(NO)==-7);
    saved = nil; // Fresh attempt after a simulated external removal.
    assert(transition(NO)==1 && saved && retained==old);
    assert([saved[K(kSecAttrAccount)] isEqual:@"x"]);
    NSDictionary *created = saved;
    externalEdit = ^{saved = nil;};
    assert(transition(YES)==-6 && retained==old);
    externalEdit = nil;
    saved = created;
    assert(transition(YES)==0 && !retained && saved==created);
    assert(evaluations==before+6);

    // A rollback must preserve the exact legacy item across authentication.
    int priorWrites = writes;
    assert(rollback() == -6 && saved == created);
    retained = old;
    externalEdit = ^{ retained = nil; };
    assert(rollback() == -6 && saved == created);
    retained = old;
    externalEdit = ^{
        NSMutableDictionary *copy = old.mutableCopy;
        copy[K(kSecValuePersistentRef)] = [NSData data];
        retained = copy;
    };
    assert(rollback() == -6 && saved == created && writes == priorWrites);
    retained = old;
    externalEdit = nil;
    assert(rollback() == 0 && !saved && retained == old && writes == priorWrites + 1);

    // Existing v0.2.4 addresses still work.
    saved = nil;
    former = nil;
    expected = @"DevSwitch";
    before = evaluations;
    promptResult = -2;
    assert(run(1) == -2 && !saved);
    promptResult = 0;
    assert(run(1) == 1 && run(0) == 1 && evaluations == before);
    assert(([consumer(@{K(kSecAttrService):@"test", K(kSecAttrAccount):@"DevSwitch"}) isEqual:@[saved]]));
    assert(run(2) == 1 && run(3) == 0 && !saved && evaluations == before + 2);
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
