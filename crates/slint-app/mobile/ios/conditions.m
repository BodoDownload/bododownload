// Native readings are sampled off the render thread. Return two bits per signal
// (unknown, false, true), in network / Wi-Fi / external power order.
#import <Foundation/Foundation.h>
#import <Network/Network.h>
#import <stdatomic.h>
#import <TargetConditionals.h>
#if TARGET_OS_IOS
#import <UIKit/UIKit.h>
#else
#import <IOKit/ps/IOPowerSources.h>
#import <IOKit/ps/IOPSKeys.h>
#endif

static atomic_int pathBits;
static atomic_int powerBits;
static nw_path_monitor_t monitor;

int bodo_transfer_conditions(void) {
    static dispatch_once_t once;
    dispatch_once(&once, ^{
        if (@available(macOS 10.14, iOS 12.0, *)) {
            monitor = nw_path_monitor_create();
            nw_path_monitor_set_queue(monitor, dispatch_get_global_queue(QOS_CLASS_UTILITY, 0));
            nw_path_monitor_set_update_handler(monitor, ^(nw_path_t path) {
                BOOL online = nw_path_get_status(path) == nw_path_status_satisfied;
                BOOL wifi = online && nw_path_uses_interface_type(path, nw_interface_type_wifi);
                atomic_store(&pathBits, (online ? 2 : 1) | ((wifi ? 2 : 1) << 2));
            });
            nw_path_monitor_start(monitor);
        }
#if TARGET_OS_IOS
        dispatch_async(dispatch_get_main_queue(), ^{
            UIDevice *device = UIDevice.currentDevice;
            device.batteryMonitoringEnabled = YES;
            void (^update)(NSNotification *) = ^(NSNotification *note) {
                (void)note;
                UIDeviceBatteryState state = device.batteryState;
                atomic_store(&powerBits, state == UIDeviceBatteryStateUnknown ? 0 :
                    state == UIDeviceBatteryStateUnplugged ? 1 : 2);
            };
            [NSNotificationCenter.defaultCenter addObserverForName:UIDeviceBatteryStateDidChangeNotification
                object:nil queue:NSOperationQueue.mainQueue usingBlock:update];
            update(nil);
        });
#endif
    });
#if !TARGET_OS_IOS
    CFTypeRef info = IOPSCopyPowerSourcesInfo();
    if (info) {
        CFStringRef source = IOPSGetProvidingPowerSourceType(info);
        atomic_store(&powerBits, !source ? 0 : CFEqual(source, CFSTR(kIOPSACPowerValue)) ? 2 : 1);
        CFRelease(info);
    }
#endif
    return atomic_load(&pathBits) | (atomic_load(&powerBits) << 4);
}
