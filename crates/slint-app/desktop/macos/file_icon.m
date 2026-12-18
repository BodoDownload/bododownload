#import <AppKit/AppKit.h>
#import <UniformTypeIdentifiers/UniformTypeIdentifiers.h>

// Resolve the handler without giving Launch Services any download path.
bool bodo_handler_icon(const char *extension, uint8_t *rgba, int edge) {
    @autoreleasepool {
        if (@available(macOS 12.0, *)) {
            NSWorkspace *workspace = NSWorkspace.sharedWorkspace;
            UTType *type = [UTType typeWithFilenameExtension:[NSString stringWithUTF8String:extension]];
            if (!type) return false;
            NSURL *app = [workspace URLForApplicationToOpenContentType:type];
            if (!app) return false;
            NSImage *icon = [workspace iconForFile:app.path];
            NSBitmapImageRep *bitmap = [[NSBitmapImageRep alloc]
                initWithBitmapDataPlanes:NULL pixelsWide:edge pixelsHigh:edge bitsPerSample:8
                samplesPerPixel:4 hasAlpha:YES isPlanar:NO colorSpaceName:NSDeviceRGBColorSpace
                bytesPerRow:edge * 4 bitsPerPixel:32];
            NSGraphicsContext *context = [NSGraphicsContext graphicsContextWithBitmapImageRep:bitmap];
            if (!icon || !context || !bitmap.bitmapData) return false;
            [NSGraphicsContext saveGraphicsState];
            @try {
                NSGraphicsContext.currentContext = context;
                [icon drawInRect:NSMakeRect(0, 0, edge, edge) fromRect:NSZeroRect
                       operation:NSCompositingOperationCopy fraction:1];
                memcpy(rgba, bitmap.bitmapData, edge * edge * 4);
                return true;
            } @finally {
                [NSGraphicsContext restoreGraphicsState];
            }
        }
        return false;
    }
}
