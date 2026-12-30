// The view libmpv draws the player's picture into on macOS. It lies under GPUI's own view, so the
// picture stays on the graphics card and the controls are composited over it by the system.
// Built with ARC. `src/video_surface.rs` is the only caller.
#define GL_SILENCE_DEPRECATION
#import <Cocoa/Cocoa.h>
#import <IOKit/IOKitLib.h>
#import <OpenGL/OpenGL.h>
#import <OpenGL/gl3.h>
#import <QuartzCore/QuartzCore.h>
#include <dlfcn.h>
#include <math.h>
#include <stdatomic.h>

// Draws one picture into `fbo`, or acknowledges it without drawing when `width` is 0.
typedef void (*NuvioDraw)(void *context, int fbo, int width, int height, int depth);

@interface NuvioVideoLayer : CAOpenGLLayer
@end

@implementation NuvioVideoLayer {
@public
    CGLPixelFormatObj _format;
    CGLContextObj _gl;
    GLint _depth;
    dispatch_queue_t _queue;
    NSRecursiveLock *_displayLock;
    NSRecursiveLock *_drawLock;
    NuvioDraw _draw;
    void *_drawContext;
    atomic_bool _wanted;
    atomic_bool _forced;
    atomic_bool _queued;
    atomic_bool _painted;
    atomic_ullong _drawn;
    atomic_ullong _skipped;
}

- (instancetype)init {
    if (!(self = [super init])) return nil;
    const CGLPixelFormatAttribute deep[] = {
        kCGLPFAOpenGLProfile, (CGLPixelFormatAttribute)kCGLOGLPVersion_3_2_Core, kCGLPFAAccelerated,
        kCGLPFADoubleBuffer, kCGLPFAColorSize, (CGLPixelFormatAttribute)64, kCGLPFAColorFloat,
        kCGLPFAAllowOfflineRenderers, kCGLPFASupportsAutomaticGraphicsSwitching, (CGLPixelFormatAttribute)0};
    const CGLPixelFormatAttribute plain[] = {
        kCGLPFAOpenGLProfile, (CGLPixelFormatAttribute)kCGLOGLPVersion_3_2_Core, kCGLPFAAccelerated,
        kCGLPFADoubleBuffer, kCGLPFAAllowOfflineRenderers, (CGLPixelFormatAttribute)0};
    GLint found = 0;
    _depth = 16;
    if (CGLChoosePixelFormat(deep, &_format, &found) != kCGLNoError || !_format) {
        _depth = 8;
        if (CGLChoosePixelFormat(plain, &_format, &found) != kCGLNoError || !_format) return nil;
    }
    if (CGLCreateContext(_format, NULL, &_gl) != kCGLNoError || !_gl) return nil;
    const GLint interval = 1;
    CGLSetParameter(_gl, kCGLCPSwapInterval, &interval);
    CGLEnable(_gl, kCGLCEMPEngine);
    _queue = dispatch_queue_create("nuvio.video.layer",
        dispatch_queue_attr_make_with_qos_class(DISPATCH_QUEUE_SERIAL, QOS_CLASS_USER_INTERACTIVE, 0));
    _displayLock = [NSRecursiveLock new];
    _drawLock = [NSRecursiveLock new];
    self.opaque = YES;
    self.backgroundColor = NSColor.blackColor.CGColor;
    self.asynchronous = NO;
    self.needsDisplayOnBoundsChange = YES;
    if (_depth > 8) self.contentsFormat = kCAContentsFormatRGBA16Float;
    // Without one, the system takes a layer of floating point numbers for linear light and shows it
    // too bright.
    CGColorSpaceRef space = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
    self.colorspace = space;
    CGColorSpaceRelease(space);
    return self;
}

- (void)dealloc {
    if (_gl) CGLReleaseContext(_gl);
    if (_format) CGLReleasePixelFormat(_format);
}

- (CGLPixelFormatObj)copyCGLPixelFormatForDisplayMask:(uint32_t)mask {
    return CGLRetainPixelFormat(_format);
}
- (CGLContextObj)copyCGLContextForPixelFormat:(CGLPixelFormatObj)format {
    return CGLRetainContext(_gl);
}
- (BOOL)canDrawInCGLContext:(CGLContextObj)gl pixelFormat:(CGLPixelFormatObj)format
               forLayerTime:(CFTimeInterval)t displayTime:(const CVTimeStamp *)ts {
    return atomic_load(&_wanted) || atomic_load(&_forced);
}

- (void)drawInCGLContext:(CGLContextObj)gl pixelFormat:(CGLPixelFormatObj)format
            forLayerTime:(CFTimeInterval)t displayTime:(const CVTimeStamp *)ts {
    [_drawLock lock];
    atomic_store(&_wanted, false);
    atomic_store(&_forced, false);
    atomic_store(&_painted, true);
    // The system says how large the layer's buffer is, which is behind `bounds` during a resize.
    GLint fbo = 0, view[4] = {0};
    glGetIntegerv(GL_DRAW_FRAMEBUFFER_BINDING, &fbo);
    glGetIntegerv(GL_VIEWPORT, view);
    if (_draw && view[2] > 1 && view[3] > 1) {
        _draw(_drawContext, fbo, view[2], view[3], _depth);
        atomic_fetch_add(&_drawn, 1);
    } else {
        glClearColor(0, 0, 0, 1);
        glClear(GL_COLOR_BUFFER_BIT);
    }
    glFlush();
    [_drawLock unlock];
}

- (void)display {
    [_displayLock lock];
    if (NSThread.isMainThread) {
        [super display];
    } else {
        [CATransaction begin];
        [super display];
        [CATransaction commit];
    }
    [CATransaction flush];
    [_displayLock unlock];
}

- (void)request:(BOOL)force {
    if (force) atomic_store(&_forced, true);
    atomic_store(&_wanted, true);
    if (atomic_exchange(&_queued, true)) return;
    dispatch_async(_queue, ^{
        atomic_store(&self->_queued, false);
        atomic_store(&self->_painted, false);
        [self display];
        // A hidden or covered window is not drawn. libmpv would wait for each picture otherwise.
        // What came in while this one was drawn has its own turn next.
        if (!atomic_load(&self->_painted) && atomic_exchange(&self->_wanted, false)) {
            [self->_drawLock lock];
            if (self->_draw) {
                CGLLockContext(self->_gl);
                CGLSetCurrentContext(self->_gl);
                self->_draw(self->_drawContext, 0, 0, 0, 0);
                CGLUnlockContext(self->_gl);
                atomic_fetch_add(&self->_skipped, 1);
            }
            [self->_drawLock unlock];
        }
    });
}
@end

// The panel's peak in nits, as `player_bridge.mm` of the release finds it. 0 when it is not known.
static double nits(double value) {
    return isfinite(value) && value >= 100 && value <= 10000 ? value : 0;
}
static double display_peak(CGDirectDisplayID display) {
    static CFDictionaryRef (*describe)(CGDirectDisplayID);
    static dispatch_once_t once;
    dispatch_once(&once, ^{
        void *library = dlopen("/System/Library/Frameworks/CoreDisplay.framework/CoreDisplay", RTLD_LAZY | RTLD_LOCAL);
        describe = library ? dlsym(library, "CoreDisplay_DisplayCreateInfoDictionary") : NULL;
    });
    NSDictionary *info = describe ? CFBridgingRelease(describe(display)) : nil;
    id backlight = info[@"DisplayBacklight"];
    for (id value in @[info[@"NonReferencePeakHDRLuminance"] ?: @0,
             [backlight isKindOfClass:NSDictionary.class] ? backlight[@"NonReferencePeakHDRLuminance"] ?: @0
                                                          : backlight ?: @0]) {
        if (![value isKindOfClass:NSNumber.class]) continue;
        double peak = nits([value doubleValue]);
        if (peak > 0) return peak;
    }
    return 0;
}
static double registry_peak(void) {
    io_iterator_t found = IO_OBJECT_NULL;
    if (IOServiceGetMatchingServices(MACH_PORT_NULL, IOServiceMatching("IOMobileFramebufferShim"), &found)
        != KERN_SUCCESS) return 0;
    double peak = 0;
    for (io_object_t service; (service = IOIteratorNext(found)); IOObjectRelease(service)) {
        for (NSString *name in @[@"IOMFBIndicatorNitsCap", @"RTPLCBLNitsCap", @"BLNitsCap"]) {
            id value = CFBridgingRelease(
                IORegistryEntryCreateCFProperty(service, (__bridge CFStringRef)name, kCFAllocatorDefault, 0));
            if ([value isKindOfClass:NSNumber.class]) peak = fmax(peak, nits([value doubleValue] / 65536));
        }
    }
    IOObjectRelease(found);
    return peak;
}

@interface NuvioVideoView : NSView
@property(nonatomic, strong) NuvioVideoLayer *video;
- (void)readScreen;
@end
@implementation NuvioVideoView {
@public
    CGDirectDisplayID _display;
    _Atomic double _headroom;
    _Atomic double _panelPeak;
}
// On the main thread. How far above white the screen can go, and the brightest its panel gets.
- (void)readScreen {
    NSScreen *screen = self.window.screen ?: NSScreen.mainScreen;
    atomic_store(&_headroom, screen ? screen.maximumPotentialExtendedDynamicRangeColorComponentValue : 1.0);
    CGDirectDisplayID display = [screen.deviceDescription[@"NSScreenNumber"] unsignedIntValue];
    if (display == _display) return;
    _display = display;
    double peak = display_peak(display);
    atomic_store(&_panelPeak, peak > 0 ? peak : registry_peak());
}
// While the window was hidden, pictures were passed over. The last of them is drawn when it is back.
- (void)viewWillMoveToWindow:(NSWindow *)window {
    [super viewWillMoveToWindow:window];
    NSNotificationCenter *center = NSNotificationCenter.defaultCenter;
    NSNotificationName name = NSWindowDidChangeOcclusionStateNotification;
    if (self.window) [center removeObserver:self name:name object:self.window];
    if (window) [center addObserver:self selector:@selector(occlusionChanged:) name:name object:window];
}
- (void)occlusionChanged:(NSNotification *)change {
    if (self.window.occlusionState & NSWindowOcclusionStateVisible) [self.video request:YES];
}
- (NSView *)hitTest:(NSPoint)point { return nil; }
- (BOOL)acceptsFirstResponder { return NO; }
@end

// On the main thread, where GPUI runs. NULL without a usable graphics card.
void *nuvio_video_open(void) {
    NuvioVideoLayer *layer = [NuvioVideoLayer new];
    if (!layer) return NULL;
    NuvioVideoView *view = [[NuvioVideoView alloc] initWithFrame:NSMakeRect(0, 0, 1, 1)];
    view.video = layer;
    view.layer = layer;
    view.wantsLayer = YES;
    return (void *)CFBridgingRetain(view);
}

// On the main thread. Puts the picture right under `host`, GPUI's view, from its top left corner.
void nuvio_video_place(void *raw, void *host_raw, int width, int height) {
    NuvioVideoView *view = (__bridge NuvioVideoView *)raw;
    NSView *host = (__bridge NSView *)host_raw;
    NSView *parent = host.superview;
    if (!parent) return;
    if (view.superview != parent) {
        [view removeFromSuperview];
        [parent addSubview:view positioned:NSWindowBelow relativeTo:host];
    }
    CGFloat scale = host.window.backingScaleFactor ?: 1;
    CGFloat w = width / scale, h = height / scale;
    NSRect frame = NSMakeRect(NSMinX(host.frame), NSMaxY(host.frame) - h, w, h);
    [CATransaction begin];
    CATransaction.disableActions = YES;
    view.video.contentsScale = scale;
    view.frame = frame;
    [CATransaction commit];
    [view readScreen];
    [view.video request:YES];
}

void nuvio_video_close(void *raw) {
    dispatch_async(dispatch_get_main_queue(), ^{
        NuvioVideoView *view = CFBridgingRelease(raw);
        [view removeFromSuperview];
    });
}

// The rest is for any thread.

// What was last read of the screen the view is on. Has it read again for the next time.
void nuvio_video_screen(void *raw, double *headroom, double *peak) {
    NuvioVideoView *view = (__bridge NuvioVideoView *)raw;
    *headroom = atomic_load(&view->_headroom);
    *peak = atomic_load(&view->_panelPeak);
    dispatch_async(dispatch_get_main_queue(), ^{ [view readScreen]; });
}
// What the numbers in the layer mean from now on: PQ up to `peak` nits, or sRGB when `peak` is 0.
void nuvio_video_set_range(void *raw, double peak, bool p3) {
    NuvioVideoView *view = (__bridge NuvioVideoView *)raw;
    dispatch_async(dispatch_get_main_queue(), ^{
        NuvioVideoLayer *layer = view.video;
        BOOL hdr = peak > 0;
        CGColorSpaceRef space = CGColorSpaceCreateWithName(
            !hdr ? kCGColorSpaceSRGB : p3 ? kCGColorSpaceDisplayP3_PQ : kCGColorSpaceITUR_2100_PQ);
        [CATransaction begin];
        CATransaction.disableActions = YES;
        layer.wantsExtendedDynamicRangeContent = hdr;
        layer.colorspace = space;
        // Only some versions of the system take this for an OpenGL layer.
        if ([layer respondsToSelector:@selector(setEDRMetadata:)]) {
            [(id)layer setEDRMetadata:hdr
                ? [CAEDRMetadata HDR10MetadataWithMinLuminance:0 maxLuminance:peak opticalOutputScale:1] : nil];
        }
        [CATransaction commit];
        CGColorSpaceRelease(space);
        [layer request:YES];
    });
}
void nuvio_video_lock(void *raw) {
    NuvioVideoLayer *layer = ((__bridge NuvioVideoView *)raw).video;
    CGLLockContext(layer->_gl);
    CGLSetCurrentContext(layer->_gl);
}
void nuvio_video_unlock(void *raw) {
    NuvioVideoLayer *layer = ((__bridge NuvioVideoView *)raw).video;
    CGLSetCurrentContext(NULL);
    CGLUnlockContext(layer->_gl);
}
// Once this returns, the function given before is not running and will not be called again.
void nuvio_video_set_draw(void *raw, NuvioDraw draw, void *context) {
    NuvioVideoLayer *layer = ((__bridge NuvioVideoView *)raw).video;
    [layer->_drawLock lock];
    layer->_draw = draw;
    layer->_drawContext = context;
    [layer->_drawLock unlock];
    if (draw) [layer request:YES];
}
void nuvio_video_request(void *raw) {
    @autoreleasepool {
        [((__bridge NuvioVideoView *)raw).video request:NO];
    }
}
void nuvio_video_counts(void *raw, unsigned long long *drawn, unsigned long long *skipped, int *depth) {
    NuvioVideoLayer *layer = ((__bridge NuvioVideoView *)raw).video;
    *drawn = atomic_load(&layer->_drawn);
    *skipped = atomic_load(&layer->_skipped);
    *depth = layer->_depth;
}
void *nuvio_video_symbol(void *context, const char *name) {
    (void)context;
    static void *library;
    static dispatch_once_t once;
    dispatch_once(&once, ^{
        library = dlopen("/System/Library/Frameworks/OpenGL.framework/OpenGL", RTLD_LAZY | RTLD_LOCAL);
    });
    return library && name ? dlsym(library, name) : NULL;
}
