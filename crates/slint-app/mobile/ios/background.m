#import <UIKit/UIKit.h>

// Only the engine can publish a file. The system daemon and this delegate
// write to an inbox that is private, excluded from backup and bound to the
// current container. Every callback except UIKit's runs on one serial queue.
extern void bodo_session_event(uint64_t token, int64_t received, int64_t total,
                               const void *response, size_t length);
extern void bodo_session_active(bool active);
extern void bodo_session_failed(uint64_t token, bool interrupted, bool storage);

@interface BodoTransfers : NSObject <NSURLSessionDownloadDelegate, UIApplicationDelegate>
@property(nonatomic, strong) NSURL *inbox;
@property(nonatomic, strong) NSOperationQueue *queue;
@property(nonatomic, strong) NSURLSession *session;
@property(nonatomic, copy) NSString *identifier;
@property(nonatomic, strong) NSMutableDictionary<NSString *, NSString *> *urls;
@property(nonatomic, strong) NSMutableDictionary<NSString *, NSNumber *> *tokens;
@property(nonatomic, strong) NSMutableDictionary<NSString *, NSURLSessionDownloadTask *> *tasks;
@property(nonatomic, strong) NSMutableSet<NSString *> *delivering;
@property(nonatomic, copy) void (^completion)(void);
@property(nonatomic) BOOL initialized;
@property(nonatomic) BOOL eventsFinished;
@end

static BodoTransfers *transfers;

@implementation BodoTransfers

- (NSURL *)file:(NSString *)key extension:(NSString *)ext {
    return [self.inbox URLByAppendingPathComponent:[key stringByAppendingPathExtension:ext]];
}

- (void)discard:(NSString *)key {
    [NSFileManager.defaultManager removeItemAtURL:[self file:key extension:@"json"] error:nil];
    [NSFileManager.defaultManager removeItemAtURL:[self file:key extension:@"body"] error:nil];
}

- (void)completeEvents {
    if (!self.eventsFinished || !self.completion || self.delivering.count) return;
    void (^completion)(void) = self.completion;
    self.completion = nil;
    self.eventsFinished = NO;
    dispatch_async(dispatch_get_main_queue(), completion);
}

- (void)application:(UIApplication *)app handleEventsForBackgroundURLSession:(NSString *)identifier
      completionHandler:(void (^)(void))completion {
    if (![identifier isEqualToString:self.identifier]) {
        completion();
        return;
    }
    [self.queue addOperationWithBlock:^{
        self.completion = completion;
        [self completeEvents];
    }];
}

- (void)URLSessionDidFinishEventsForBackgroundURLSession:(NSURLSession *)session {
    self.eventsFinished = YES;
    [self completeEvents];
}

- (void)fail:(NSString *)key error:(NSError *)error storage:(BOOL)storage {
    NSNumber *token = self.tokens[key];
    if (!token) return;
    BOOL interrupted = NO;
    if ([error.domain isEqualToString:NSURLErrorDomain]) {
        switch (error.code) {
            case NSURLErrorTimedOut:
            case NSURLErrorCannotFindHost:
            case NSURLErrorCannotConnectToHost:
            case NSURLErrorNetworkConnectionLost:
            case NSURLErrorDNSLookupFailed:
            case NSURLErrorNotConnectedToInternet:
            case NSURLErrorBackgroundSessionWasDisconnected:
                interrupted = YES;
                break;
            case NSURLErrorCannotCreateFile:
            case NSURLErrorCannotWriteToFile:
            case NSURLErrorCannotMoveFile:
            case NSURLErrorDataLengthExceedsMaximum:
                storage = YES;
                break;
        }
    }
    bodo_session_failed(token.unsignedLongLongValue, interrupted, storage);
}

- (void)deliver:(NSString *)key receipt:(NSData *)receipt {
    NSNumber *token = self.tokens[key];
    if (!token || [self.delivering containsObject:key]) return;
    [self.delivering addObject:key];
    bodo_session_event(token.unsignedLongLongValue, 0, 0, receipt.bytes, receipt.length);
    // Very large checksums may exceed the background execution window. The
    // receipt survives suspension and the next launch can verify it again.
    dispatch_after(dispatch_time(DISPATCH_TIME_NOW, 15 * NSEC_PER_SEC),
                   dispatch_get_global_queue(QOS_CLASS_UTILITY, 0), ^{
        [self.queue addOperationWithBlock:^{
            if (![self.tokens[key] isEqualToNumber:token]) return;
            [self.delivering removeObject:key];
            [self completeEvents];
        }];
    });
}

// taskDescription is the stable queue UUID. Also check the request and
// taskIdentifier so a callback from a cancelled attempt cannot win a retry.
- (BOOL)owns:(NSURLSessionDownloadTask *)task {
    NSString *key = task.taskDescription;
    if (!key || ![self.urls[key] isEqualToString:task.originalRequest.URL.absoluteString]) return NO;
    NSURLSessionDownloadTask *known = self.tasks[key];
    if (!known && !self.initialized) self.tasks[key] = task;
    return self.tasks[key].taskIdentifier == task.taskIdentifier && self.tasks[key] != nil;
}

- (void)attach:(NSString *)key {
    if (!self.initialized || !self.tokens[key]) return;
    NSURLSessionDownloadTask *task = self.tasks[key];
    NSData *receipt = [NSData dataWithContentsOfURL:[self file:key extension:@"json"]];
    if (receipt) {
        [task cancel];
        [self.tasks removeObjectForKey:key];
        [self deliver:key receipt:receipt];
        return;
    }
    if (!task) {
        [self discard:key];
        NSURL *url = [NSURL URLWithString:self.urls[key]];
        if (![url.scheme isEqualToString:@"https"] || ![url.absoluteString isEqualToString:self.urls[key]]) {
            [self fail:key error:nil storage:NO];
            return;
        }
        NSMutableURLRequest *request = [NSMutableURLRequest requestWithURL:url];
        [request setValue:@"identity" forHTTPHeaderField:@"Accept-Encoding"];
        [request setValue:@"BodoDownload (+https://bododownload.com)" forHTTPHeaderField:@"User-Agent"];
        task = [self.session downloadTaskWithRequest:request];
        task.taskDescription = key;
        self.tasks[key] = task;
    }
    if (task.state == NSURLSessionTaskStateSuspended) [task resume];
    if (task.countOfBytesReceived > 0) {
        bodo_session_event(self.tokens[key].unsignedLongLongValue, task.countOfBytesReceived,
                           task.countOfBytesExpectedToReceive, NULL, 0);
    }
}

- (void)launch:(NSNotification *)notification {
    // winit 0.30 passes nil for the application delegate, leaving its
    // notification observers and BodoSceneDelegate independent of this role.
    UIApplication *app = notification.object;
    if (!app.delegate) app.delegate = self;
    NSURLSessionConfiguration *config =
        [NSURLSessionConfiguration backgroundSessionConfigurationWithIdentifier:self.identifier];
    config.sessionSendsLaunchEvents = YES;
    config.discretionary = NO;
    config.URLCredentialStorage = nil;
    config.HTTPCookieStorage = nil;
    config.HTTPShouldSetCookies = NO;
    config.URLCache = nil;
    config.requestCachePolicy = NSURLRequestReloadIgnoringLocalCacheData;
    self.session = [NSURLSession sessionWithConfiguration:config delegate:self delegateQueue:self.queue];
    [self.session getAllTasksWithCompletionHandler:^(NSArray<NSURLSessionTask *> *tasks) {
        [self.queue addOperationWithBlock:^{
            for (NSURLSessionTask *task in tasks) {
                if (![task isKindOfClass:NSURLSessionDownloadTask.class] ||
                    ![self owns:(NSURLSessionDownloadTask *)task]) {
                    [task cancel];
                }
            }
            NSArray<NSURL *> *files = [NSFileManager.defaultManager contentsOfDirectoryAtURL:self.inbox
                includingPropertiesForKeys:nil options:0 error:nil];
            for (NSURL *file in files) {
                NSString *key = file.lastPathComponent.stringByDeletingPathExtension;
                if (!self.urls[key] && [[NSUUID alloc] initWithUUIDString:key] &&
                    ([file.pathExtension isEqualToString:@"json"] || [file.pathExtension isEqualToString:@"body"])) {
                    [NSFileManager.defaultManager removeItemAtURL:file error:nil];
                }
            }
            self.initialized = YES;
            for (NSString *key in self.tokens) [self attach:key];
        }];
    }];
}

- (void)URLSession:(NSURLSession *)session downloadTask:(NSURLSessionDownloadTask *)task
      didWriteData:(int64_t)bytes totalBytesWritten:(int64_t)received
      totalBytesExpectedToWrite:(int64_t)total {
    if (![self owns:task]) return;
    NSNumber *token = self.tokens[task.taskDescription];
    if (token) bodo_session_event(token.unsignedLongLongValue, received, total, NULL, 0);
}

- (void)URLSession:(NSURLSession *)session downloadTask:(NSURLSessionDownloadTask *)task
      didFinishDownloadingToURL:(NSURL *)location {
    if (![self owns:task]) return;
    NSString *key = task.taskDescription;
    NSHTTPURLResponse *response = (NSHTTPURLResponse *)task.response;
    if (![response isKindOfClass:NSHTTPURLResponse.class] || !response.URL) {
        [self fail:key error:nil storage:NO];
        return;
    }
    NSMutableDictionary *headers = [NSMutableDictionary dictionary];
    for (NSString *name in @[@"Content-Length", @"Content-Encoding", @"Content-Range",
                             @"Repr-Digest", @"Content-Digest", @"Digest"]) {
        NSString *value = [response valueForHTTPHeaderField:name];
        if (value) headers[name] = value;
    }
    NSData *receipt = [NSJSONSerialization dataWithJSONObject:@{
        @"original": self.urls[key], @"url": response.URL.absoluteString,
        @"status": @(response.statusCode), @"headers": headers
    } options:0 error:nil];
    // The URL supplied by Foundation ceases to be usable when we return.
    // Install the receipt last so a crash can never accept a partial file.
    NSURL *body = [self file:key extension:@"body"];
    if (!receipt || ![NSFileManager.defaultManager moveItemAtURL:location toURL:body error:nil] ||
        ![receipt writeToURL:[self file:key extension:@"json"] options:NSDataWritingAtomic error:nil]) {
        [self fail:key error:nil storage:YES];
        return;
    }
    [self deliver:key receipt:receipt];
}

- (void)URLSession:(NSURLSession *)session task:(NSURLSessionTask *)task didCompleteWithError:(NSError *)error {
    if (![task isKindOfClass:NSURLSessionDownloadTask.class] || ![self owns:(NSURLSessionDownloadTask *)task]) return;
    NSString *key = task.taskDescription;
    [self.tasks removeObjectForKey:key];
    if (error && ![self.delivering containsObject:key]) [self fail:key error:error storage:NO];
}

@end

bool bodo_session_connect(const char *directory, const void *records, size_t length) {
    NSData *data = [NSData dataWithBytes:records length:length];
    NSDictionary *urls = [NSJSONSerialization JSONObjectWithData:data options:0 error:nil];
    if (![urls isKindOfClass:NSDictionary.class] || transfers) return false;
    transfers = [BodoTransfers new];
    transfers.inbox = [NSURL fileURLWithPath:[NSString stringWithUTF8String:directory] isDirectory:YES];
    transfers.identifier = [NSBundle.mainBundle.bundleIdentifier stringByAppendingString:@".transfers.v1"];
    transfers.queue = [NSOperationQueue new];
    transfers.queue.maxConcurrentOperationCount = 1;
    transfers.urls = urls.mutableCopy;
    transfers.tasks = [NSMutableDictionary dictionary];
    transfers.tokens = [NSMutableDictionary dictionary];
    transfers.delivering = [NSMutableSet set];
    [NSNotificationCenter.defaultCenter addObserverForName:UISceneDidActivateNotification
        object:nil queue:NSOperationQueue.mainQueue usingBlock:^(NSNotification *note) {
            if ([note.object isKindOfClass:UIWindowScene.class]) bodo_session_active(true);
        }];
    [NSNotificationCenter.defaultCenter addObserverForName:UISceneWillDeactivateNotification
        object:nil queue:NSOperationQueue.mainQueue usingBlock:^(NSNotification *note) {
            if ([note.object isKindOfClass:UIWindowScene.class]) bodo_session_active(false);
        }];
    [NSNotificationCenter.defaultCenter addObserver:transfers selector:@selector(launch:)
        name:UIApplicationDidFinishLaunchingNotification object:nil];
    return true;
}

void bodo_session_start(const char *identifier, const char *address, uint64_t token) {
    @autoreleasepool {
        NSString *key = [NSString stringWithUTF8String:identifier];
        NSString *url = [NSString stringWithUTF8String:address];
        [transfers.queue addOperationWithBlock:^{
            transfers.urls[key] = url;
            transfers.tokens[key] = @(token);
            [transfers attach:key];
        }];
    }
}

void bodo_session_finish(const char *identifier) {
    @autoreleasepool {
        NSString *key = [NSString stringWithUTF8String:identifier];
        [transfers.queue addOperationWithBlock:^{
            [transfers.tokens removeObjectForKey:key];
            [transfers.urls removeObjectForKey:key];
            [transfers.tasks[key] cancel];
            [transfers.tasks removeObjectForKey:key];
            [transfers discard:key];
            [transfers.delivering removeObject:key];
            [transfers completeEvents];
        }];
    }
}
