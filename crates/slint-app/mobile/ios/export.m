#import <UIKit/UIKit.h>
#import <QuickLook/QuickLook.h>

void bodo_open_update(const char *url) {
    NSURL *link = [NSURL URLWithString:[NSString stringWithUTF8String:url]];
    if ([link.scheme isEqualToString:@"https"]) {
        [UIApplication.sharedApplication openURL:link options:@{} completionHandler:nil];
    }
}

bool bodo_reduce_motion(void) {
    return UIAccessibilityIsReduceMotionEnabled();
}

@interface BodoPreview : QLPreviewController <QLPreviewControllerDataSource>
@property(nonatomic, strong) NSURL *file;
@end

@implementation BodoPreview
- (NSInteger)numberOfPreviewItemsInPreviewController:(QLPreviewController *)controller {
    return 1;
}
- (id<QLPreviewItem>)previewController:(QLPreviewController *)controller previewItemAtIndex:(NSInteger)index {
    return self.file;
}
@end

void bodo_open_file(const char *file) {
    NSURL *source = [NSURL fileURLWithPath:[NSString stringWithUTF8String:file]];
    dispatch_async(dispatch_get_main_queue(), ^{
        for (UIScene *scene in UIApplication.sharedApplication.connectedScenes) {
            if (scene.activationState != UISceneActivationStateForegroundActive ||
                ![scene isKindOfClass:UIWindowScene.class]) continue;
            for (UIWindow *window in ((UIWindowScene *)scene).windows) {
                if (!window.isKeyWindow) continue;
                UIViewController *controller = window.rootViewController;
                while (controller.presentedViewController) controller = controller.presentedViewController;
                if ([QLPreviewController canPreviewItem:source]) {
                    BodoPreview *preview = [BodoPreview new];
                    preview.file = source;
                    preview.dataSource = preview;
                    [controller presentViewController:preview animated:YES completion:nil];
                } else {
                    UIActivityViewController *actions = [[UIActivityViewController alloc]
                        initWithActivityItems:@[source] applicationActivities:nil];
                    actions.popoverPresentationController.sourceView = controller.view;
                    actions.popoverPresentationController.sourceRect = controller.view.bounds;
                    [controller presentViewController:actions animated:YES completion:nil];
                }
                return;
            }
        }
    });
}

// Winit creates its UIView before UIApplicationMain. Bind that window to the
// single foreground scene, including after the OS disconnects a scene.
static __weak UIView *slintView;
static __weak UIWindowScene *activeScene;

static void attachSlintWindow(void) {
    UIWindow *window = slintView.window;
    if (!window || !activeScene) return;
    window.windowScene = activeScene;
    window.frame = activeScene.coordinateSpace.bounds;
    [window makeKeyAndVisible];
    [(id<UIWindowSceneDelegate>)activeScene.delegate setWindow:window];
}

void bodo_register_view(void *view) {
    slintView = (__bridge UIView *)view;
    attachSlintWindow();
}

@interface BodoSceneDelegate : UIResponder <UIWindowSceneDelegate>
@property (nonatomic, strong) UIWindow *window;
@end

@implementation BodoSceneDelegate
- (void)scene:(UIScene *)scene willConnectToSession:(UISceneSession *)session
      options:(UISceneConnectionOptions *)options {
    if (![scene isKindOfClass:UIWindowScene.class]) return;
    activeScene = (UIWindowScene *)scene;
    attachSlintWindow();
}
@end
