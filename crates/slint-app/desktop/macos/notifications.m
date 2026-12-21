#import <Foundation/Foundation.h>
#import <UserNotifications/UserNotifications.h>

// The listener runs on a Rust worker. Use the bundle directly. Resolving an app
// name through AppleScript can run the text input event loop on that worker.
void bodo_notify(const char *title, const char *body) {
    @autoreleasepool {
        NSBundle *bundle = NSBundle.mainBundle;
        if (!bundle.bundleIdentifier.length || ![bundle.bundlePath.pathExtension isEqualToString:@"app"]) {
            return; // A standalone CLI or test binary has no notification identity.
        }
        if (@available(macOS 10.14, *)) {
            UNMutableNotificationContent *content = [UNMutableNotificationContent new];
            content.title = [NSString stringWithUTF8String:title];
            content.body = [NSString stringWithUTF8String:body];
            UNUserNotificationCenter *center = UNUserNotificationCenter.currentNotificationCenter;
            // Only the first request can ask for permission. Honor a previous denial.
            [center requestAuthorizationWithOptions:UNAuthorizationOptionAlert
                                 completionHandler:^(BOOL granted, NSError *error) {
                if (!granted || error) return;
                UNNotificationRequest *request =
                    [UNNotificationRequest requestWithIdentifier:NSUUID.UUID.UUIDString
                                                        content:content trigger:nil];
                [center addNotificationRequest:request withCompletionHandler:nil];
            }];
        }
    }
}
