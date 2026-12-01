#import <AVKit/AVKit.h>
#import <AppKit/AppKit.h>

static NSPopover *moviePopover;

@interface OWMovieController : NSViewController <NSPopoverDelegate>
@end

@implementation OWMovieController
- (void)popoverDidClose:(NSNotification *)note {
    AVPlayerView *view = (AVPlayerView *)self.view;
    [view.player pause];
    view.player = nil;
    if (moviePopover == note.object) moviePopover = nil;
}
@end

void octoweb_close_movie(void) {
    [moviePopover close];
}

void octoweb_play_movie(NSView *anchor, NSString *path, double x, double y) {
    octoweb_close_movie();
    AVURLAsset *asset = [AVURLAsset URLAssetWithURL:[NSURL fileURLWithPath:path]
        options:@{AVURLAssetReferenceRestrictionsKey: @(AVAssetReferenceRestrictionForbidAll)}];
    AVPlayerView *view = [[AVPlayerView alloc] initWithFrame:NSMakeRect(0, 0, 480, 270)];
    view.player = [AVPlayer playerWithPlayerItem:[AVPlayerItem playerItemWithAsset:asset]];
    view.showsFullScreenToggleButton = YES;
    [view setAccessibilityLabel:path.lastPathComponent];

    OWMovieController *controller = [OWMovieController new];
    controller.view = view;
    moviePopover = [NSPopover new];
    moviePopover.contentViewController = controller;
    moviePopover.delegate = controller;
    moviePopover.behavior = NSPopoverBehaviorTransient;
    NSRect bounds = anchor.bounds;
    NSRect point = NSMakeRect(NSMinX(bounds) + x * NSWidth(bounds),
        NSMinY(bounds) + (anchor.isFlipped ? y : 1 - y) * NSHeight(bounds), 1, 1);
    [moviePopover showRelativeToRect:point ofView:anchor preferredEdge:NSRectEdgeMinX];
    [view.player play];
}
