// Test-only, never merged. What macOS does with a Metal layer that has no color space, and with one
// that has its display's own (#315). Usage: layer_space [profile.icc]: with a profile, the display
// gets that one first, and its old one back at the end.
//
// The rule, written before the first run:
// COLORS  "display" may differ from "none" nowhere (0 of 255), while at least one other space differs
//         by more than 3. Otherwise the capture can't tell, and nothing is shown.
// TIME    from a present to the refresh that shows it: the 95 % range of "display" minus "none" lies
//         within 1 ms to each side. Without shown times nothing is shown.
//
// 23 December, after the first run on macOS 15 (colors the same, time NOT CLEAR ENOUGH: a 30 Hz display
// and random starts gave +-3.8 and +-2.2 ms). The rule stays. Only the measurement gets finer: every
// block starts its presents at the same evenly spread moments between two refreshes, and there are 80
// blocks instead of 12.
//
// 23 December, third and last run, after the second one (colors the same in all four checks, time NOT
// CLEAR ENOUGH twice: +-1.06 and +-1.17 ms). Rule and evaluation stay, 1.99 included, though it is a
// little wide for more blocks. Only the number of blocks goes from 80 to 240. Only this run counts, the
// earlier ones are not added to it, and there is no fourth. "Yes" needs all of it: SAME COLORS in both
// captures and NO TIME LOST, with the display's own profile and with Display P3. Anything else is no.
#import <AppKit/AppKit.h>
#import <ColorSync/ColorSync.h>
#import <Metal/Metal.h>
#import <QuartzCore/QuartzCore.h>
#include <dlfcn.h>
#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/sysctl.h>
#include <unistd.h>

enum { SIDE = 16, PATCHES = SIDE * SIDE, TIMED = 40, BLOCKS = 240 };

static NSWindow *window;
static CAMetalLayer *layer;
static id<MTLCommandQueue> queue;
static id<MTLBuffer> picture;
static NSUInteger across, high, rowBytes;

// 128 grays in steps of 2, then 125 colors of 5 levels each. 0xAARRGGBB.
static uint32_t patch(int i) {
    if (i < 128) {
        uint32_t gray = (uint32_t)i * 2;
        return 0xff000000u | gray << 16 | gray << 8 | gray;
    }
    static const uint32_t level[5] = { 0, 64, 128, 192, 255 };
    int c = (i - 128) % 125;
    return 0xff000000u | level[c / 25] << 16 | level[c / 5 % 5] << 8 | level[c % 5];
}

static void pump(double seconds) {
    NSDate *until = [NSDate dateWithTimeIntervalSinceNow:seconds];
    for (;;) {
        @autoreleasepool {
            NSEvent *event = [NSApp nextEventMatchingMask:NSEventMaskAny
                                                untilDate:until
                                                   inMode:NSDefaultRunLoopMode
                                                  dequeue:YES];
            if (event) {
                [NSApp sendEvent:event];
            }
        }
        if (until.timeIntervalSinceNow <= 0) {
            return;
        }
    }
}

// Presents the picture as SDL does: from the command buffer, with the display's sync.
static bool present(void (^shown)(double)) {
    @autoreleasepool {
        id<CAMetalDrawable> drawable = [layer nextDrawable];
        if (!drawable) {
            return false;
        }
        id<MTLCommandBuffer> work = [queue commandBuffer];
        id<MTLBlitCommandEncoder> copy = [work blitCommandEncoder];
        [copy copyFromBuffer:picture
                   sourceOffset:0
              sourceBytesPerRow:rowBytes
            sourceBytesPerImage:rowBytes * high
                     sourceSize:MTLSizeMake(across, high, 1)
                      toTexture:drawable.texture
               destinationSlice:0
               destinationLevel:0
              destinationOrigin:MTLOriginMake(0, 0, 0)];
        [copy endEncoding];
        if (shown) {
            [drawable addPresentedHandler:^(id<MTLDrawable> one) {
                shown(one.presentedTime);
            }];
        }
        [work presentDrawable:drawable];
        [work commit];
        return true;
    }
}

static NSString *spaceName(CGColorSpaceRef space) {
    if (!space) {
        return @"none";
    }
    NSColorSpace *known = [[NSColorSpace alloc] initWithCGColorSpace:space];
    return known.localizedName ?: @"without a name";
}

static void give(CGColorSpaceRef space) {
    layer.colorspace = space;
    [CATransaction flush];
    pump(0.1);
}

// The middle of every patch, in the capture's own color space: nothing is converted here.
static bool readPatches(CGImageRef image, uint8_t out[PATCHES][3]) {
    size_t w = CGImageGetWidth(image), h = CGImageGetHeight(image);
    CGColorSpaceRef space = CGImageGetColorSpace(image);
    if (!space || w < SIDE * 8 || h < SIDE * 8 || CGColorSpaceGetModel(space) != kCGColorSpaceModelRGB) {
        return false;
    }
    uint8_t *bytes = calloc(h, w * 4);
    CGContextRef context = CGBitmapContextCreate(bytes, w, h, 8, w * 4, space,
        (uint32_t)kCGImageAlphaPremultipliedFirst | (uint32_t)kCGBitmapByteOrder32Little);
    if (!context) {
        free(bytes);
        return false;
    }
    CGContextSetBlendMode(context, kCGBlendModeCopy);
    CGContextSetInterpolationQuality(context, kCGInterpolationNone);
    CGContextDrawImage(context, CGRectMake(0, 0, w, h), image);
    CGContextRelease(context);
    for (int i = 0; i < PATCHES; i++) {
        size_t x = (size_t)((i % SIDE + 0.5) * w / SIDE), y = (size_t)((i / SIDE + 0.5) * h / SIDE);
        const uint8_t *at = bytes + y * w * 4 + x * 4;
        out[i][0] = at[2];
        out[i][1] = at[1];
        out[i][2] = at[0];
    }
    free(bytes);
    return true;
}

// The window as the window server puts it together. Its own window needs no permission. The call left
// the SDK's headers with macOS 15, so it is looked up.
static CGImageRef captureWindow(void) {
    typedef CGImageRef (*Capture)(CGRect, uint32_t, uint32_t, uint32_t);
    Capture capture = (Capture)dlsym(RTLD_DEFAULT, "CGWindowListCreateImage");
    // This window only (8), without its frame (1), at full resolution (8).
    return capture ? capture(CGRectNull, 8, (uint32_t)window.windowNumber, 1 | 8) : NULL;
}

// The whole screen through the system's own tool.
static CGImageRef captureScreen(void) {
    NSString *path = [NSTemporaryDirectory() stringByAppendingPathComponent:@"layer-space.png"];
    [NSFileManager.defaultManager removeItemAtPath:path error:nil];
    NSTask *task = [[NSTask alloc] init];
    task.executableURL = [NSURL fileURLWithPath:@"/usr/sbin/screencapture"];
    task.arguments = @[ @"-x", @"-m", @"-t", @"png", path ];
    if (![task launchAndReturnError:nil]) {
        return NULL;
    }
    [task waitUntilExit];
    NSData *data = [NSData dataWithContentsOfFile:path];
    NSBitmapImageRep *rep = data ? [NSBitmapImageRep imageRepWithData:data] : nil;
    return rep.CGImage ? CGImageRetain(rep.CGImage) : NULL;
}

static void colors(NSString *way, CGImageRef (*capture)(void), NSArray<NSArray *> *states) {
    static uint8_t first[PATCHES][3], now[PATCHES][3];
    bool any = false;
    int own = -1, other = -1;
    for (NSArray *state in states) {
        NSString *label = state[0];
        CGColorSpaceRef space = state[1] == NSNull.null ? NULL : (__bridge CGColorSpaceRef)state[1];
        give(space);
        for (int i = 0; i < 6; i++) {
            present(nil);
            pump(0.03);
        }
        pump(0.25);
        CGImageRef image = capture();
        bool read = image && readPatches(image, now);
        if (!read) {
            printf("COLORS %s, %s: no capture\n", way.UTF8String, label.UTF8String);
            if (image) {
                CGImageRelease(image);
            }
            continue;
        }
        if (!any) {
            memcpy(first, now, sizeof(now));
            any = true;
        }
        int most = 0, count = 0, drawn = 0;
        for (int i = 0; i < PATCHES; i++) {
            uint32_t want = patch(i);
            int away = 0;
            for (int c = 0; c < 3; c++) {
                away = MAX(away, abs(now[i][c] - first[i][c]));
                drawn = MAX(drawn, abs(now[i][c] - (int)(want >> (16 - 8 * c) & 0xff)));
            }
            most = MAX(most, away);
            count += away > 0;
        }
        printf("COLORS %s, layer \"%s\": differs from the first in %d of %d patches, at most %d of 255; from "
               "what was drawn at most %d; grays 48 76 100 130 became %d %d %d %d; capture %zux%zu in %s\n",
               way.UTF8String, label.UTF8String, count, PATCHES, most, drawn, now[24][0], now[38][0],
               now[50][0], now[65][0], CGImageGetWidth(image), CGImageGetHeight(image),
               spaceName(CGImageGetColorSpace(image)).UTF8String);
        CGImageRelease(image);
        if ([label hasPrefix:@"none"] || [label hasPrefix:@"display"]) {
            own = MAX(own, most);
        } else {
            other = MAX(other, most);
        }
    }
    const char *verdict = own < 0 || other <= 3 ? "CAN'T TELL" : own == 0 ? "SAME COLORS" : "COLORS CHANGE";
    printf("VERDICT colors, %s: %s (none and display at most %d apart, another space up to %d)\n",
           way.UTF8String, verdict, own, other);
}

static void timing(CGColorSpaceRef display, double refresh) {
    double mean[2][BLOCKS / 2];
    int told[2] = { 0, 0 }, untold = 0, at[2] = { 0, 0 };
    for (int block = 0; block < BLOCKS; block++) {
        int with = block % 4 == 1 || block % 4 == 2;  // A B B A
        give(with ? display : NULL);
        double sum = 0, last = CACurrentMediaTime();
        int count = 0;
        for (int i = -5; i < TIMED; i++) {
            // 17 and 40 share no divisor: each of the 40 moments comes once in a block, in a mixed order.
            double start = last + ((i + TIMED) * 17 % TIMED + 0.5) / TIMED * refresh;
            while (start < CACurrentMediaTime() + 0.0005) {
                start += refresh;
            }
            usleep((useconds_t)((start - CACurrentMediaTime()) * 1e6));
            dispatch_semaphore_t done = dispatch_semaphore_create(0);
            __block double when = 0;
            start = CACurrentMediaTime();
            if (!present(^(double time) {
                    when = time;
                    dispatch_semaphore_signal(done);
                })) {
                untold++;
                continue;
            }
            long late = dispatch_semaphore_wait(done, dispatch_time(DISPATCH_TIME_NOW, 500 * NSEC_PER_MSEC));
            bool known = !late && when > 0;
            if (known) {
                last = when;
            }
            if (i < 0) {
                continue;
            }
            if (!known) {
                untold++;
                continue;
            }
            sum += (when - start) * 1000;
            count++;
        }
        told[with] += count;
        mean[with][at[with]++] = count ? sum / count : NAN;
    }
    double average[2] = { 0, 0 }, spread[2] = { 0, 0 };
    int n = BLOCKS / 2;
    for (int with = 0; with < 2; with++) {
        printf("TIME %s, ms from present to shown, blocks:", with ? "display" : "none");
        for (int i = 0; i < n; i++) {
            printf(" %.2f", mean[with][i]);
            average[with] += mean[with][i] / n;
        }
        for (int i = 0; i < n; i++) {
            spread[with] += pow(mean[with][i] - average[with], 2) / (n - 1);
        }
        printf("; mean %.2f, %d told\n", average[with], told[with]);
    }
    double away = average[1] - average[0], range = 1.99 * sqrt((spread[0] + spread[1]) / n);  // t, 78 degrees
    const char *verdict = isnan(away) || told[0] < TIMED * n * 5 / 6 || told[1] < TIMED * n * 5 / 6 ? "CAN'T TELL"
        : fabs(away) + range <= 1.0                                     ? "NO TIME LOST"
        : away - range > 0                                              ? "SLOWER"
                                                                        : "NOT CLEAR ENOUGH";
    printf("VERDICT time: %s (display minus none %+.2f ms, 95 %% range +-%.2f, %d without a time)\n", verdict,
           away, range, untold);
}

static CGColorSpaceRef displaySpace(CGDirectDisplayID display) {
    return CGDisplayCopyColorSpace(display);
}

static bool setProfile(CGDirectDisplayID display, NSString *path) {
    CFUUIDRef device = CGDisplayCreateUUIDFromDisplayID(display);
    if (!device) {
        return false;
    }
    NSDictionary *info = path ? @{
        (__bridge NSString *)kColorSyncDeviceDefaultProfileID : [NSURL fileURLWithPath:path],
        (__bridge NSString *)kColorSyncProfileUserScope : (__bridge NSString *)kCFPreferencesCurrentUser,
    } : nil;
    bool set = ColorSyncDeviceSetCustomProfiles(kColorSyncDisplayDeviceClass, device, (__bridge CFDictionaryRef)info);
    CFRelease(device);
    pump(2);
    return set;
}

int main(int argc, const char **argv) {
    @autoreleasepool {
        setvbuf(stdout, NULL, _IOLBF, 0);
        [NSApplication sharedApplication];
        [NSApp setActivationPolicy:NSApplicationActivationPolicyRegular];
        [NSApp finishLaunching];
        CGDirectDisplayID display = CGMainDisplayID();
        NSString *profile = argc > 1 ? @(argv[1]) : nil;
        if (profile) {
            printf("the display gets %s: %s\n", argv[1], setProfile(display, profile) ? "yes" : "refused");
        }
        NSScreen *screen = NSScreen.screens.firstObject;
        id<MTLDevice> device = MTLCreateSystemDefaultDevice();
        if (!screen || !device) {
            printf("no screen or no Metal here\n");
            return 1;
        }
        char model[128] = "?";
        size_t length = sizeof(model);
        sysctlbyname("hw.model", model, &length, NULL, 0);
        CGColorSpaceRef own = displaySpace(display);
        printf("macOS %s, %s, %s, %ld Hz, scale %.0f, display space: %s\n",
               NSProcessInfo.processInfo.operatingSystemVersionString.UTF8String, model, device.name.UTF8String,
               (long)screen.maximumFramesPerSecond, screen.backingScaleFactor, spaceName(own).UTF8String);
        if (!own) {
            return 1;
        }

        window = [[NSWindow alloc] initWithContentRect:screen.frame
                                             styleMask:NSWindowStyleMaskBorderless
                                               backing:NSBackingStoreBuffered
                                                 defer:NO];
        window.releasedWhenClosed = NO;
        window.level = NSMainMenuWindowLevel + 2;
        window.opaque = YES;
        layer = [CAMetalLayer layer];
        layer.device = device;
        layer.pixelFormat = MTLPixelFormatBGRA8Unorm;
        layer.framebufferOnly = NO;
        layer.opaque = YES;
        layer.contentsScale = screen.backingScaleFactor;
        across = (NSUInteger)(screen.frame.size.width * screen.backingScaleFactor);
        high = (NSUInteger)(screen.frame.size.height * screen.backingScaleFactor);
        layer.drawableSize = CGSizeMake(across, high);
        NSView *view = [[NSView alloc] initWithFrame:NSMakeRect(0, 0, screen.frame.size.width, screen.frame.size.height)];
        view.layer = layer;
        view.wantsLayer = YES;
        window.contentView = view;
        [window makeKeyAndOrderFront:nil];
        [NSApp activateIgnoringOtherApps:YES];
        pump(1);

        queue = [device newCommandQueue];
        rowBytes = (across * 4 + 255) & ~(NSUInteger)255;
        picture = [device newBufferWithLength:rowBytes * high options:MTLResourceStorageModeShared];
        for (NSUInteger y = 0; y < high; y++) {
            uint32_t *row = (uint32_t *)((uint8_t *)picture.contents + y * rowBytes);
            for (NSUInteger x = 0; x < across; x++) {
                row[x] = patch((int)(y * SIDE / high * SIDE + x * SIDE / across));
            }
        }

        CGColorSpaceRef srgb = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
        CGColorSpaceRef p3 = CGColorSpaceCreateWithName(kCGColorSpaceDisplayP3);
        CGColorSpaceRef adobe = CGColorSpaceCreateWithName(kCGColorSpaceAdobeRGB1998);
        NSArray *states = @[
            @[ @"none", NSNull.null ],
            @[ @"display", (__bridge id)own ],
            @[ @"sRGB", (__bridge id)srgb ],
            @[ @"Display P3", (__bridge id)p3 ],
            @[ @"Adobe RGB", (__bridge id)adobe ],
            @[ @"none again", NSNull.null ],
            @[ @"display again", (__bridge id)own ],
        ];
        colors(@"window capture", captureWindow, states);
        colors(@"screencapture", captureScreen, states);
        timing(own, 1.0 / (screen.maximumFramesPerSecond > 0 ? screen.maximumFramesPerSecond : 60));

        CGColorSpaceRelease(srgb);
        CGColorSpaceRelease(p3);
        CGColorSpaceRelease(adobe);
        CGColorSpaceRelease(own);
        [window orderOut:nil];
        if (profile) {
            setProfile(display, nil);
        }
    }
    return 0;
}
