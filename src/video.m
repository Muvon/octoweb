// WebKit snapshots only the requested view (even when it is parked off-screen).
// No desktop capture permission, browser chrome, intermediate images or encoder process.
#import <AVFoundation/AVFoundation.h>
#import <QuartzCore/QuartzCore.h>
#import <VideoToolbox/VideoToolbox.h>
#import <WebKit/WebKit.h>
#import <UniformTypeIdentifiers/UniformTypeIdentifiers.h>
#import <objc/runtime.h>
#include <stdbool.h>

typedef int32_t (^Reply)(int32_t, const char *);
static const double limit = 15.0;
static char recorderKey;

@interface OWRecorder : NSObject <AVAssetWriterDelegate, WKScriptMessageHandler> {
@public
    __weak WKWebView *view;
    Reply started, stopped;
    NSString *failure;
    BOOL finishing, finished, busy;
    NSInteger width, height, frames;
    NSUInteger skipped, traceDropped;
    double began, duration, requestedAt, lastFrame, longestGap;
    NSMutableArray *trace;
    __weak WKUserContentController *controller;
    NSMutableData *movie; // Compressed segments only. Nothing touches disk until explicit collection.
    WKSnapshotConfiguration *snapshot;
    dispatch_source_t timer;
    dispatch_queue_t encoder;
    AVAssetWriter *writer;
    AVAssetWriterInput *input;
    AVAssetWriterInputPixelBufferAdaptor *pixels;
}
- (NSString *)prepare:(NSUInteger)fps;
- (void)tick;
- (void)finish:(NSString *)error;
- (void)deliver;
@end

// Main-queue only. Completed clips belong to their WKWebView, not to the active tab.
static __weak OWRecorder *active;

@implementation OWRecorder
- (void)assetWriter:(AVAssetWriter *)sender didOutputSegmentData:(NSData *)data
        segmentType:(AVAssetSegmentType)type {
    @synchronized (self) {
        if (movie.length + data.length > 8 * 1024 * 1024) {
            movie = nil;
            dispatch_async(dispatch_get_main_queue(), ^{ [self finish:@"Recording exceeded 8 MiB"]; });
        } else {
            [movie appendData:data];
        }
    }
}

- (NSString *)prepare:(NSUInteger)fps {
    CGSize size = view.bounds.size;
    if (size.width < 2 || size.height < 2) return @"Tab has no drawable viewport";
    double scale = MIN(1, 1280.0 / MAX(size.width, size.height));
    width = MAX(2, 2 * (NSInteger)(size.width * scale / 2));
    height = MAX(2, 2 * (NSInteger)(size.height * scale / 2));
    snapshot = [WKSnapshotConfiguration new];
    snapshot.afterScreenUpdates = NO;

    movie = [NSMutableData data];
    writer = [[AVAssetWriter alloc] initWithContentType:UTTypeMPEG4Movie];
    writer.delegate = self;
    writer.outputFileTypeProfile = AVFileTypeProfileMPEG4AppleHLS;
    writer.preferredOutputSegmentInterval = CMTimeMake(1, 1);
    writer.initialSegmentStartTime = kCMTimeZero;
    NSDictionary *settings = @{ AVVideoCodecKey: AVVideoCodecTypeH264, AVVideoWidthKey:@(width),
        AVVideoHeightKey:@(height),
        AVVideoCompressionPropertiesKey:@{ AVVideoAverageBitRateKey:@3000000, AVVideoAllowFrameReorderingKey:@NO },
        AVVideoEncoderSpecificationKey:
            @{ (__bridge NSString *)kVTVideoEncoderSpecification_EnableHardwareAcceleratedVideoEncoder:@YES } };
    input = [AVAssetWriterInput assetWriterInputWithMediaType:AVMediaTypeVideo outputSettings:settings];
    input.expectsMediaDataInRealTime = YES;
    pixels = [AVAssetWriterInputPixelBufferAdaptor assetWriterInputPixelBufferAdaptorWithAssetWriterInput:input
        sourcePixelBufferAttributes:@{ (id)kCVPixelBufferPixelFormatTypeKey:@(kCVPixelFormatType_32BGRA),
            (id)kCVPixelBufferWidthKey:@(width), (id)kCVPixelBufferHeightKey:@(height),
            (id)kCVPixelBufferCGBitmapContextCompatibilityKey:@YES }];
    if (![writer canAddInput:input]) return @"H.264 encoder unavailable";
    [writer addInput:input];
    if (![writer startWriting]) return writer.error.localizedDescription ?: @"Cannot start video encoder";
    [writer startSessionAtSourceTime:kCMTimeZero];
    encoder = dispatch_queue_create("octoweb.video.encode", DISPATCH_QUEUE_SERIAL);
    timer = dispatch_source_create(DISPATCH_SOURCE_TYPE_TIMER, 0, 0, dispatch_get_main_queue());
    trace = [NSMutableArray array];
    controller = view.configuration.userContentController;
    [controller addScriptMessageHandler:self name:@"octowebVideoEvent"];
    requestedAt = CACurrentMediaTime();
    dispatch_source_set_timer(timer, DISPATCH_TIME_NOW, NSEC_PER_SEC / fps, NSEC_PER_MSEC);
    dispatch_source_set_event_handler(timer, ^{ [self tick]; });
    dispatch_resume(timer);
    return nil;
}

// Called only on the serial encoder queue. The pool is recycled by AVFoundation.
- (NSString *)append:(CGImageRef)image time:(double)seconds {
    CVPixelBufferRef buffer = NULL;
    CVPixelBufferPoolRef pool = pixels.pixelBufferPool;
    if (!pool || CVPixelBufferPoolCreatePixelBuffer(NULL, pool, &buffer) != kCVReturnSuccess)
        return @"Cannot allocate a video frame";
    if (CVPixelBufferLockBaseAddress(buffer, 0) != kCVReturnSuccess) {
        CVPixelBufferRelease(buffer);
        return @"Cannot lock video buffer";
    }
    CGColorSpaceRef rgb = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
    CGContextRef ctx = CGBitmapContextCreate(CVPixelBufferGetBaseAddress(buffer), width, height, 8,
        CVPixelBufferGetBytesPerRow(buffer), rgb, kCGBitmapByteOrder32Little | kCGImageAlphaNoneSkipFirst);
    CGColorSpaceRelease(rgb);
    if (ctx) {
        double w = CGImageGetWidth(image), h = CGImageGetHeight(image);
        double scale = MIN(width / w, height / h);
        CGContextSetRGBFillColor(ctx, 0, 0, 0, 1);
        CGContextFillRect(ctx, CGRectMake(0, 0, width, height));
        CGContextDrawImage(ctx, CGRectMake((width-w*scale)/2, (height-h*scale)/2, w*scale, h*scale), image);
        CGContextRelease(ctx);
    }
    CVPixelBufferUnlockBaseAddress(buffer, 0);
    BOOL ok = ctx && [pixels appendPixelBuffer:buffer withPresentationTime:CMTimeMakeWithSeconds(seconds, 60000)];
    CVPixelBufferRelease(buffer);
    return ok ? nil : (writer.error.localizedDescription ?: @"Cannot append video frame");
}

- (void)tick {
    if (finishing) return;
    double now = CACurrentMediaTime();
    if (!view.window) { [self finish:@"Tab closed during recording"]; return; }
    if (began && now - began >= limit) { [self finish:nil]; return; }
    if (!frames && now - requestedAt > 4) { [self finish:@"Timed out capturing the first frame"]; return; }
    // Backpressure: skip this tick instead of accumulating snapshots or duplicating a late frame.
    unsigned long ticks = dispatch_source_get_data(timer);
    if (ticks > 1) skipped += ticks - 1; // Timer expirations coalesced while the main queue was busy.
    if (busy || !input.readyForMoreMediaData) { skipped++; return; }
    CGSize size = view.bounds.size;
    if (size.width < 2 || size.height < 2) { [self finish:@"Tab has no drawable viewport"]; return; }
    snapshot.snapshotWidth = @(size.width * MIN(width / size.width, height / size.height)
                               / MAX(1, view.window.backingScaleFactor));
    busy = YES;
    [view takeSnapshotWithConfiguration:snapshot completionHandler:^(NSImage *image, NSError *error) {
        if (self->finishing) return;
        CGImageRef cg = [image CGImageForProposedRect:NULL context:nil hints:nil];
        if (!cg) { [self finish:error.localizedDescription ?: @"WebKit returned an empty snapshot"]; return; }
        double capture = CACurrentMediaTime();
        if (!self->began) self->began = capture;
        double offset = capture - self->began;
        if (offset >= limit) { [self finish:nil]; return; }
        CGImageRetain(cg);
        dispatch_async(self->encoder, ^{
            NSString *problem = [self append:cg time:offset];
            CGImageRelease(cg);
            dispatch_async(dispatch_get_main_queue(), ^{
                self->busy = NO;
                if (problem) { [self finish:problem]; return; }
                self->longestGap = MAX(self->longestGap, offset - self->lastFrame);
                self->lastFrame = offset;
                self->frames++;
                if (self->started && !self->finishing) {
                    Reply reply = self->started;
                    self->started = nil;
                    if (!reply(true, "Recording started")) [self finish:@"Recording client disconnected"];
                }
            });
        });
    }];
}

// Timestamp receipt, on the same monotonic clock as video PTS; never retain arbitrary page data.
- (void)userContentController:(WKUserContentController *)sender didReceiveScriptMessage:(WKScriptMessage *)msg {
    if (!began || finishing || msg.webView != view || !msg.frameInfo.isMainFrame) return;
    double offset = CACurrentMediaTime() - began;
    if (offset >= limit) return;
    id kind = msg.body;
    if (![kind isKindOfClass:NSString.class] || ![@[@"click", @"navigation", @"console_error", @"request_failed"] containsObject:kind]) return;
    if (trace.count >= 128) { traceDropped++; return; }
    [trace addObject:@{ @"time_ms":@(llround(offset * 1000)), @"kind":kind }];
}

- (void)finish:(NSString *)error {
    if (error) failure = error;
    if (finishing) return;
    finishing = YES;
    [controller removeScriptMessageHandlerForName:@"octowebVideoEvent"];
    dispatch_source_cancel(timer);
    timer = nil;
    duration = began ? MIN(limit, CACurrentMediaTime() - began) : 0;
    void (^done)(void) = ^{
        dispatch_async(dispatch_get_main_queue(), ^{
            self->failure = self->failure ?: self->writer.error.localizedDescription;
            self->finished = YES;
            self->writer = nil;
            self->input = nil;
            self->pixels = nil;
            active = nil;
            if (self->started) {
                self->started(false, (self->failure ?: @"No video frames captured").UTF8String);
                self->started = nil;
                objc_setAssociatedObject(self->view, &recorderKey, nil, OBJC_ASSOCIATION_RETAIN_NONATOMIC);
            }
            if (self->failure) self->movie = nil;
            if (self->stopped) {
                [self deliver];
            } else {
                // Do not keep an abandoned clip (or a failed start) alive with this timer.
                __weak OWRecorder *weak = self;
                dispatch_after(dispatch_time(DISPATCH_TIME_NOW, 120 * NSEC_PER_SEC), dispatch_get_main_queue(), ^{
                    OWRecorder *r = weak;
                    if (r && objc_getAssociatedObject(r->view, &recorderKey) == r)
                        objc_setAssociatedObject(r->view, &recorderKey, nil, OBJC_ASSOCIATION_RETAIN_NONATOMIC);
                });
            }
        });
    };
    dispatch_async(encoder, ^{
        if (error || !self->duration || self->writer.status != AVAssetWriterStatusWriting) {
            if (self->writer.status == AVAssetWriterStatusWriting) [self->writer cancelWriting];
            done();
        } else {
            [self->writer endSessionAtSourceTime:CMTimeMakeWithSeconds(self->duration, 60000)];
            [self->input markAsFinished];
            [self->writer finishWritingWithCompletionHandler:done];
        }
    });
}

- (void)deliver {
    if (!finished || !stopped) return;
    NSFileManager *fm = NSFileManager.defaultManager;
    NSURL *dir = [fm.temporaryDirectory URLByAppendingPathComponent:NSUUID.UUID.UUIDString isDirectory:YES];
    NSURL *file = [dir URLByAppendingPathComponent:@"viewport.mp4"];
    NSError *error = nil;
    BOOL created = NO, handedOff = NO;
    if (!failure && !movie.length) failure = @"Encoder produced no video";
    if (!failure) {
        created = [fm createDirectoryAtURL:dir withIntermediateDirectories:NO
                                attributes:@{NSFilePosixPermissions:@0700} error:&error];
        if (!created || ![movie writeToURL:file options:NSDataWritingWithoutOverwriting error:&error])
            failure = error.localizedDescription ?: @"Cannot save video";
    }
    if (failure) stopped(false, failure.UTF8String);
    else {
        NSDictionary *result = @{ @"path":file.path, @"mime_type":@"video/mp4", @"frames":@(frames),
            @"skipped_capture_attempts":@(skipped), @"longest_gap_ms":@(llround(MAX(longestGap, duration - lastFrame) * 1000)),
            @"trace":trace, @"trace_dropped":@(traceDropped), @"bytes":@(movie.length), @"width":@(width), @"height":@(height), @"duration_ms":@(llround(duration * 1000)) };
        NSData *json = [NSJSONSerialization dataWithJSONObject:result options:0 error:nil];
        handedOff = stopped(true, [[NSString alloc] initWithData:json encoding:NSUTF8StringEncoding].UTF8String);
    }
    if (created && !handedOff) [fm removeItemAtURL:dir error:nil];
    stopped = nil;
    objc_setAssociatedObject(view, &recorderKey, nil, OBJC_ASSOCIATION_RETAIN_NONATOMIC);
}
@end

void octoweb_record_video(WKWebView *view, uint32_t fps, Reply reply) {
    OWRecorder *r = objc_getAssociatedObject(view, &recorderKey);
    if (fps) {
        if (r) { reply(false, "This tab already has a recording; call browser_stop_video to collect it"); return; }
        if (active) { reply(false, "Another recording is active"); return; }
        r = [OWRecorder new];
        r->view = view;
        r->started = reply;
        NSString *error = [r prepare:fps];
        if (error) { reply(false, error.UTF8String); return; }
        objc_setAssociatedObject(view, &recorderKey, r, OBJC_ASSOCIATION_RETAIN_NONATOMIC);
        active = r;
    } else {
        if (!r) { reply(false, "No recording on this tab"); return; }
        if (r->started || r->stopped) { reply(false, "Recording start or stop already in progress"); return; }
        r->stopped = reply;
        if (r->finished) [r deliver]; else [r finish:nil];
    }
}

void octoweb_cancel_video(void) {
    [active finish:@"Recording cancelled: agent tools paused"];
}
