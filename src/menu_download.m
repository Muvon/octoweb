#import <WebKit/WebKit.h>
#import <objc/runtime.h>

typedef void (^DownloadEvent)(NSString *path, BOOL finished, BOOL success);
static char handlerKey, downloadKey;

@interface OWMenuDownload : NSObject <WKDownloadDelegate>
@property(copy) DownloadEvent notify;
@property(copy) NSURL *destination;
@end

@implementation OWMenuDownload
- (void)download:(WKDownload *)download decideDestinationUsingResponse:(NSURLResponse *)response
        suggestedFilename:(NSString *)suggestion completionHandler:(void (^)(NSURL *))reply {
    NSFileManager *fm = NSFileManager.defaultManager;
    NSURL *dir = [fm URLsForDirectory:NSDownloadsDirectory inDomains:NSUserDomainMask].firstObject;
    NSString *name = suggestion.lastPathComponent;
    if (!name.length || [name isEqual:@"."] || [name isEqual:@".."] || [name isEqual:@"/"]) name = @"image";
    NSURL *url = [dir URLByAppendingPathComponent:name isDirectory:NO];
    for (NSUInteger i = 1; url && [fm fileExistsAtPath:url.path]; i++) {
        NSString *next = [NSString stringWithFormat:@"%@ (%lu)", name.stringByDeletingPathExtension, (unsigned long)i];
        if (name.pathExtension.length) next = [next stringByAppendingPathExtension:name.pathExtension];
        url = [dir URLByAppendingPathComponent:next isDirectory:NO];
    }
    self.destination = url;
    if (url) self.notify(url.path, NO, YES);
    reply(url); // WKDownload never overwrites an existing file.
}

- (void)downloadDidFinish:(WKDownload *)download {
    self.notify(self.destination.path, YES, YES);
}

- (void)download:(WKDownload *)download didFailWithError:(NSError *)error resumeData:(NSData *)data {
    self.notify(self.destination.path, YES, NO);
}
@end

// WebKit sends menu-created downloads here, not through either navigation-to-download callback.
static void menuDownload(id delegate, SEL cmd, WKWebView *view, WKDownload *download) {
    DownloadEvent notify = objc_getAssociatedObject(view, &handlerKey);
    if (!notify) return;
    OWMenuDownload *handler = [OWMenuDownload new];
    handler.notify = notify;
    objc_setAssociatedObject(download, &downloadKey, handler, OBJC_ASSOCIATION_RETAIN_NONATOMIC);
    download.delegate = handler; // WebKit keeps only a weak reference.
}

void octoweb_install_menu_download(WKWebView *view, DownloadEvent notify) {
    id<WKNavigationDelegate> delegate = view.navigationDelegate;
    SEL action = NSSelectorFromString(@"_webView:contextMenuDidCreateDownload:");
    objc_setAssociatedObject(view, &handlerKey, notify, OBJC_ASSOCIATION_COPY_NONATOMIC);
    if (delegate && ![delegate respondsToSelector:action] &&
        class_addMethod([delegate class], action, (IMP)menuDownload, "v@:@@")) {
        // Delegate capabilities are cached at assignment. Refresh the first view as well.
        view.navigationDelegate = delegate;
    }
}
