// macOS GUI regression: exercise WebKit's real Download Image menu item and compare the saved bytes.
// Run via test_menu_download.py (isolated HTTP fixture).
#import <WebKit/WebKit.h>

extern void octoweb_install_menu_download(WKWebView *, void (^)(NSString *, BOOL, BOOL));

@interface MenuTest : NSObject <WKNavigationDelegate>
@end

static void rightClick(WKWebView *view) {
    NSPoint point = [view convertPoint:NSMakePoint(NSMidX(view.bounds), NSMidY(view.bounds)) toView:nil];
    [view rightMouseDown:[NSEvent mouseEventWithType:NSEventTypeRightMouseDown location:point modifierFlags:0
        timestamp:NSProcessInfo.processInfo.systemUptime windowNumber:view.window.windowNumber context:nil
        eventNumber:1 clickCount:1 pressure:1]];
}

@implementation MenuTest
- (void)webView:(WKWebView *)view didFinishNavigation:(WKNavigation *)navigation {
    rightClick(view);
}
@end

int main(int argc, char **argv) {
    @autoreleasepool {
        [NSApplication sharedApplication];
        NSFileManager *fm = NSFileManager.defaultManager;
        if (argc < 3) return 1;
        NSURL *page = [NSURL URLWithString:@(argv[1])];
        NSString *image = @(argv[2]);
        NSString *name = image.lastPathComponent;
        NSString *stem = name.stringByDeletingPathExtension;
        NSData *png = [NSData dataWithContentsOfFile:image];

        NSWindow *window = [[NSWindow alloc] initWithContentRect:NSMakeRect(0, 0, 350, 250)
            styleMask:NSWindowStyleMaskTitled backing:NSBackingStoreBuffered defer:NO];
        WKWebView *view = [[WKWebView alloc] initWithFrame:window.contentView.bounds];
        window.contentView = view;
        [window orderBack:nil];
        __attribute__((objc_precise_lifetime)) MenuTest *delegate = [MenuTest new];
        view.navigationDelegate = delegate;
        __block NSUInteger saved = 0;
        __block BOOL failed = NO;
        NSURL *downloads = [fm URLsForDirectory:NSDownloadsDirectory inDomains:NSUserDomainMask].firstObject;
        NSURL *first = [downloads URLByAppendingPathComponent:name];
        NSURL *second = [downloads URLByAppendingPathComponent:[stem stringByAppendingString:@" (1).png"]];
        if ([fm fileExistsAtPath:first.path] || [fm fileExistsAtPath:second.path]) return 1;
        octoweb_install_menu_download(view, ^(NSString *path, BOOL finished, BOOL success) {
            if (!finished) return;
            NSURL *expected = saved ? second : first;
            if (!success || ![path isEqual:expected.path] || ![[NSData dataWithContentsOfURL:expected] isEqual:png]) {
                failed = YES;
                return;
            }
            if (++saved == 1) dispatch_async(dispatch_get_main_queue(), ^{ rightClick(view); });
        });
        [NSNotificationCenter.defaultCenter addObserverForName:NSMenuDidBeginTrackingNotification object:nil queue:nil
            usingBlock:^(NSNotification *note) {
                NSMenu *menu = note.object;
                NSInteger index = [menu indexOfItemWithTitle:@"Download Image"];
                [NSRunLoop.mainRunLoop performInModes:@[NSEventTrackingRunLoopMode] block:^{
                    [menu cancelTrackingWithoutAnimation];
                    if (index < 0) { failed = YES; return; }
                    [menu performActionForItemAtIndex:index];
                }];
            }];
        [view loadRequest:[NSURLRequest requestWithURL:page]];
        NSDate *deadline = [NSDate dateWithTimeIntervalSinceNow:10];
        while (!failed && saved < 2 && deadline.timeIntervalSinceNow > 0)
            [NSRunLoop.currentRunLoop runUntilDate:[NSDate dateWithTimeIntervalSinceNow:.05]];
        BOOL passed = saved == 2 && !failed && [view.URL isEqual:page] && [[NSData dataWithContentsOfURL:first] isEqual:png];
        [fm removeItemAtURL:first error:NULL];
        [fm removeItemAtURL:second error:NULL];
        if (!passed) fprintf(stderr, "Download Image: expected two byte-identical PNGs; saved %lu\n", (unsigned long)saved);
        return passed ? 0 : 1;
    }
}
