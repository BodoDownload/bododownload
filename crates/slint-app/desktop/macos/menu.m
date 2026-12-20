#import <AppKit/AppKit.h>

extern void bodo_action(const char *, const char *);
extern void bodo_fill_menu(void);

@interface BodoMenu : NSObject<NSMenuDelegate>
@property(nonatomic,strong) NSStatusItem *status;
@property(nonatomic,strong) NSMenuItem *speed, *remaining, *transfers, *pause;
@end

static BodoMenu *owner;

@implementation BodoMenu
- (NSMenuItem *)item:(NSString *)title action:(NSString *)action menu:(NSMenu *)menu {
    NSMenuItem *item = [menu addItemWithTitle:title action:action ? @selector(invoke:) : nil keyEquivalent:@""];
    item.target = self;
    item.representedObject = action;
    item.enabled = action != nil;
    return item;
}
- (void)invoke:(NSMenuItem *)item {
    NSString *action = item.representedObject;
    NSString *value = @"";
    if ([action isEqual:@"paste"]) {
        value = [NSPasteboard.generalPasteboard stringForType:NSPasteboardTypeString] ?: @"";
    } else if ([action hasPrefix:@"pause:"]) {
        value = [action substringFromIndex:6];
        action = @"pause";
    }
    bodo_action(action.UTF8String,value.UTF8String);
}
- (void)menuNeedsUpdate:(NSMenu *)menu { bodo_fill_menu(); }
- (void)reopen:(NSAppleEventDescriptor *)event reply:(NSAppleEventDescriptor *)reply {
    bodo_action("open","");
}
// Slint installs a new application menu on first window activation. Route
// its Quit item through the same checkpoint path as the status menu.
- (void)connectQuit {
    for (NSMenuItem *item in NSApp.mainMenu.itemArray.firstObject.submenu.itemArray) {
        if (item.action == @selector(terminate:)) {
            item.target = self;
            item.action = @selector(invoke:);
            item.representedObject = @"quit";
        }
    }
}
- (void)windowBecameKey:(NSNotification *)notification {
    dispatch_async(dispatch_get_main_queue(), ^{ [self connectQuit]; });
}
- (void)install:(NSData *)svg {
    self.status = [NSStatusBar.systemStatusBar statusItemWithLength:NSSquareStatusItemLength];
    NSImage *image = [[NSImage alloc] initWithData:svg];
    image.size = NSMakeSize(18,18);
    image.template = YES;
    self.status.button.image = image;
    self.status.button.toolTip = @"BodoDownload";
    NSMenu *menu = [[NSMenu alloc] initWithTitle:@"BodoDownload"];
    menu.autoenablesItems = NO;
    menu.delegate = self;
    self.speed = [self item:@"No active downloads" action:nil menu:menu];
    self.remaining = [self item:@"Time remaining: —" action:nil menu:menu];
    [menu addItem:NSMenuItem.separatorItem];
    self.transfers = [self item:@"Active downloads" action:nil menu:menu];
    self.transfers.submenu = [[NSMenu alloc] initWithTitle:@"Active downloads"];
    self.transfers.submenu.autoenablesItems = NO;
    self.pause = [self item:@"Pause all" action:@"pause-all" menu:menu];
    [menu addItem:NSMenuItem.separatorItem];
    [self item:@"Paste link" action:@"paste" menu:menu];
    [self item:@"Open BodoDownload" action:@"open" menu:menu];
    [self item:@"Quit BodoDownload" action:@"quit" menu:menu];
    self.status.menu = menu;
    [NSNotificationCenter.defaultCenter addObserver:self selector:@selector(windowBecameKey:)
        name:NSWindowDidBecomeKeyNotification object:nil];
    [self windowBecameKey:nil];
    [NSAppleEventManager.sharedAppleEventManager setEventHandler:self andSelector:@selector(reopen:reply:)
        forEventClass:kCoreEventClass andEventID:kAEReopenApplication];
}
@end

void bodo_tray_install(const void *bytes, size_t length) {
    owner = [BodoMenu new];
    [owner install:[NSData dataWithBytes:bytes length:length]];
}
void bodo_tray_set(const char *speed, const char *remaining, bool active, bool canPause) {
    owner.speed.title = [NSString stringWithUTF8String:speed];
    owner.remaining.title = [NSString stringWithUTF8String:remaining];
    owner.transfers.enabled = active;
    owner.pause.enabled = canPause;
    [owner.transfers.submenu removeAllItems];
}
void bodo_tray_row(const char *title, const char *identifier, bool enabled) {
    NSString *cmd = [@"pause:" stringByAppendingString:[NSString stringWithUTF8String:identifier]];
    NSMenuItem *item = [owner item:[NSString stringWithUTF8String:title] action:cmd menu:owner.transfers.submenu];
    item.enabled = enabled;
}
void bodo_app_front(void) {
    [NSApp activateIgnoringOtherApps:YES];
    for (NSWindow *win in NSApp.orderedWindows) {
        if (win.canBecomeMainWindow && [win.title isEqualToString:@"BodoDownload"]) {
            [win makeKeyAndOrderFront:nil];
            break;
        }
    }
}
