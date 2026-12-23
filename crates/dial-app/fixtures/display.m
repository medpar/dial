// Gives a machine without a Retina screen one, and makes it the main display
// for as long as this runs:  display <points wide> <points high>
//   clang -fobjc-arc -framework Cocoa display.m -o display
#import <Cocoa/Cocoa.h>

@interface CGVirtualDisplayMode : NSObject
- (instancetype)initWithWidth:(NSUInteger)w height:(NSUInteger)h refreshRate:(CGFloat)r;
@end
@interface CGVirtualDisplaySettings : NSObject
@property(nonatomic) unsigned int hiDPI;
@property(retain, nonatomic) NSArray<CGVirtualDisplayMode *> *modes;
@end
@interface CGVirtualDisplayDescriptor : NSObject
@property(retain, nonatomic) dispatch_queue_t queue;
@property(retain, nonatomic) NSString *name;
@property(nonatomic) unsigned int maxPixelsWide, maxPixelsHigh;
@property(nonatomic) CGSize sizeInMillimeters;
@property(nonatomic) unsigned int vendorID, productID, serialNum;
@end
@interface CGVirtualDisplay : NSObject
- (instancetype)initWithDescriptor:(CGVirtualDisplayDescriptor *)d;
- (BOOL)applySettings:(CGVirtualDisplaySettings *)s;
@property(readonly, nonatomic) unsigned int displayID;
@end

int main(int argc, char **argv) {
  @autoreleasepool {
    unsigned w = argc > 2 ? atoi(argv[1]) : 1440, h = argc > 2 ? atoi(argv[2]) : 900;
    CGVirtualDisplayDescriptor *d = [NSClassFromString(@"CGVirtualDisplayDescriptor") new];
    if (!d) return fprintf(stderr, "no virtual displays here\n"), 1;
    d.queue = dispatch_get_main_queue();
    d.name = @"Shots";
    d.maxPixelsWide = w * 2;
    d.maxPixelsHigh = h * 2;
    d.sizeInMillimeters = CGSizeMake(w * 0.2, h * 0.2);
    d.vendorID = 0x3456;
    d.productID = 0x1234;
    d.serialNum = 1;
    CGVirtualDisplay *v = [[NSClassFromString(@"CGVirtualDisplay") alloc] initWithDescriptor:d];
    CGVirtualDisplaySettings *s = [NSClassFromString(@"CGVirtualDisplaySettings") new];
    s.hiDPI = 1;
    Class Mode = NSClassFromString(@"CGVirtualDisplayMode");
    s.modes = @[
      [[Mode alloc] initWithWidth:w * 2 height:h * 2 refreshRate:60],
      [[Mode alloc] initWithWidth:w height:h refreshRate:60],
    ];
    if (![v applySettings:s]) return fprintf(stderr, "no such display\n"), 1;
    CGDirectDisplayID me = v.displayID, old = CGMainDisplayID();
    [NSThread sleepForTimeInterval:2];

    // The mode with two pixels per point.
    NSDictionary *all = @{(__bridge id)kCGDisplayShowDuplicateLowResolutionModes : @YES};
    NSArray *modes = CFBridgingRelease(CGDisplayCopyAllDisplayModes(me, (__bridge CFDictionaryRef)all));
    CGDisplayModeRef best = NULL;
    for (id m in modes) {
      CGDisplayModeRef mode = (__bridge CGDisplayModeRef)m;
      if (CGDisplayModeGetWidth(mode) == w && CGDisplayModeGetPixelWidth(mode) == w * 2) best = mode;
    }
    CGDisplayConfigRef c;
    CGBeginDisplayConfiguration(&c);
    if (best) CGConfigureDisplayWithDisplayMode(c, me, best, NULL);
    CGConfigureDisplayOrigin(c, me, 0, 0);
    if (old != me) CGConfigureDisplayOrigin(c, old, w, 0);
    CGError e = CGCompleteDisplayConfiguration(c, kCGConfigureForSession);
    [NSThread sleepForTimeInterval:2];
    CGDisplayModeRef now = CGDisplayCopyDisplayMode(me);
    printf("display %u: %zux%zu points, %zu pixels wide, main %d, error %d\n", me,
           CGDisplayModeGetWidth(now), CGDisplayModeGetHeight(now), CGDisplayModeGetPixelWidth(now),
           CGMainDisplayID() == me, e);
    fflush(stdout);
    [[NSRunLoop mainRunLoop] addPort:[NSPort port] forMode:NSDefaultRunLoopMode];
    [[NSRunLoop mainRunLoop] run];
  }
}
