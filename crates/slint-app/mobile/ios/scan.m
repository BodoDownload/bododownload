#import <AVFoundation/AVFoundation.h>
#import <UIKit/UIKit.h>

extern void bodo_scanned(const char *code);

@interface BodoScanner : UIViewController <AVCaptureMetadataOutputObjectsDelegate>
@property(nonatomic, strong) AVCaptureSession *capture;
@property(nonatomic, strong) AVCaptureVideoPreviewLayer *preview;
@property(nonatomic, strong) dispatch_queue_t worker;
@property(nonatomic) BOOL finished;
@end

@implementation BodoScanner
- (void)viewDidLoad {
    [super viewDidLoad];
    self.view.backgroundColor = UIColor.blackColor;
    self.worker = dispatch_queue_create("com.bododownload.client.slint.camera", DISPATCH_QUEUE_SERIAL);
    self.capture = [AVCaptureSession new];
    self.preview = [AVCaptureVideoPreviewLayer layerWithSession:self.capture];
    self.preview.videoGravity = AVLayerVideoGravityResizeAspectFill;
    [self.view.layer addSublayer:self.preview];

    UIButton *cancel = [UIButton buttonWithConfiguration:UIButtonConfiguration.filledButtonConfiguration primaryAction:nil];
    cancel.translatesAutoresizingMaskIntoConstraints = NO;
    [cancel setTitle:@"Cancel" forState:UIControlStateNormal];
    [cancel addTarget:self action:@selector(cancel) forControlEvents:UIControlEventTouchUpInside];
    [self.view addSubview:cancel];
    [NSLayoutConstraint activateConstraints:@[
        [cancel.centerXAnchor constraintEqualToAnchor:self.view.centerXAnchor],
        [cancel.bottomAnchor constraintEqualToAnchor:self.view.safeAreaLayoutGuide.bottomAnchor constant:-28],
        [cancel.heightAnchor constraintGreaterThanOrEqualToConstant:44]
    ]];

    dispatch_async(self.worker, ^{
        AVCaptureDevice *camera = [AVCaptureDevice defaultDeviceWithMediaType:AVMediaTypeVideo];
        AVCaptureDeviceInput *input = camera ? [AVCaptureDeviceInput deviceInputWithDevice:camera error:NULL] : nil;
        AVCaptureMetadataOutput *output = [AVCaptureMetadataOutput new];
        if (input && [self.capture canAddInput:input]) {
            [self.capture addInput:input];
            if ([self.capture canAddOutput:output]) {
                [self.capture addOutput:output];
                if ([output.availableMetadataObjectTypes containsObject:AVMetadataObjectTypeQRCode]) {
                    [output setMetadataObjectsDelegate:self queue:dispatch_get_main_queue()];
                    output.metadataObjectTypes = @[AVMetadataObjectTypeQRCode];
                    [self.capture startRunning];
                    return;
                }
            }
        }
        dispatch_async(dispatch_get_main_queue(), ^{ [self finish:@""]; });
    });
}
- (void)viewDidLayoutSubviews {
    [super viewDidLayoutSubviews];
    self.preview.frame = self.view.bounds;
    UIInterfaceOrientation orientation = self.view.window.windowScene.interfaceOrientation;
    if (orientation != UIInterfaceOrientationUnknown && self.preview.connection.isVideoOrientationSupported)
        self.preview.connection.videoOrientation = (AVCaptureVideoOrientation)orientation;
}
- (void)cancel { [self finish:nil]; }
- (void)finish:(NSString *)code {
    if (self.finished) return;
    self.finished = YES;
    dispatch_async(self.worker, ^{ [self.capture stopRunning]; });
    [self dismissViewControllerAnimated:YES completion:^{
        if (code) bodo_scanned(code.UTF8String);
    }];
}
- (void)captureOutput:(AVCaptureOutput *)output didOutputMetadataObjects:(NSArray *)objects
       fromConnection:(AVCaptureConnection *)connection {
    for (AVMetadataMachineReadableCodeObject *object in objects) {
        if (object.stringValue) { [self finish:object.stringValue]; return; }
    }
}
@end

void bodo_scan(void) {
    [AVCaptureDevice requestAccessForMediaType:AVMediaTypeVideo completionHandler:^(BOOL granted) {
        dispatch_async(dispatch_get_main_queue(), ^{
            if (granted) {
                for (UIScene *scene in UIApplication.sharedApplication.connectedScenes) {
                    if (![scene isKindOfClass:UIWindowScene.class] ||
                        scene.activationState != UISceneActivationStateForegroundActive) continue;
                    for (UIWindow *window in ((UIWindowScene *)scene).windows) {
                        if (!window.isKeyWindow || window.rootViewController.presentedViewController) continue;
                        BodoScanner *scanner = [BodoScanner new];
                        scanner.modalPresentationStyle = UIModalPresentationFullScreen;
                        [window.rootViewController presentViewController:scanner animated:YES completion:nil];
                        return;
                    }
                }
            }
            bodo_scanned("");
        });
    }];
}

bool bodo_exclude_downloads(const char *path) {
    NSURL *dir = [NSURL fileURLWithPath:[NSString stringWithUTF8String:path] isDirectory:YES];
    return [dir setResourceValue:@YES forKey:NSURLIsExcludedFromBackupKey error:NULL];
}
