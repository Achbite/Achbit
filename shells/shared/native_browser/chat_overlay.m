// The Reader is a sibling of the main GUI WebView. Keep Wry's full content
// coordinates and give AppKit and Core Animation the same rounded exclusion.
#import <AppKit/AppKit.h>
#import <QuartzCore/QuartzCore.h>

@interface AchbitBrowserHost : NSView
- (void)setChat:(NSRect)rect radius:(CGFloat)radius;
@end

@implementation AchbitBrowserHost {
    NSRect _chat;
    CGFloat _radius;
    CAShapeLayer *_mask;
    CALayer *_shadow;
}

- (NSView *)hitTest:(NSPoint)point {
    NSPoint local = [self convertPoint:point fromView:self.superview];
    if (_mask && !CGPathContainsPoint(_mask.path, NULL, local, true)) return nil;
    NSView *hit = [super hitTest:point];
    return hit == self ? nil : hit;
}

- (void)updateMask {
    // The GUI reports top-left points. This unflipped host is the same size
    // as the window content, even when a fixed preview is letterboxed.
    CGRect rect = _chat;
    rect.origin.y = NSHeight(self.bounds) - NSMaxY(_chat);
    CGPathRef hole = CGPathCreateWithRoundedRect(rect, _radius, _radius, NULL);
    CGMutablePathRef path = CGPathCreateMutable();
    CGPathAddRect(path, NULL, self.bounds);
    CGPathAddPath(path, NULL, hole);
    [CATransaction begin];
    [CATransaction setDisableActions:YES];
    _mask.frame = self.bounds;
    _mask.path = path;
    _shadow.frame = self.bounds;
    _shadow.shadowPath = hole;
    [CATransaction commit];
    CGPathRelease(path);
    CGPathRelease(hole);
}

- (void)setFrameSize:(NSSize)size {
    [super setFrameSize:size];
    if (_mask) [self updateMask];
}

- (void)setChat:(NSRect)rect radius:(CGFloat)radius {
    _chat = rect;
    _radius = radius;
    if (NSIsEmptyRect(rect)) {
        self.layer.mask = nil;
        _mask = nil;
        [_shadow removeFromSuperlayer];
        _shadow = nil;
        return;
    }
    if (!_mask) {
        _mask = [CAShapeLayer layer];
        _mask.fillRule = kCAFillRuleEvenOdd;
        _shadow = [CALayer layer];
        _shadow.zPosition = 1;
        _shadow.shadowOpacity = 0.13;
        _shadow.shadowOffset = CGSizeMake(0, -3);
        _shadow.shadowRadius = 10;
        [self.layer addSublayer:_shadow];
        self.layer.mask = _mask;
    }
    [self updateMask];
}

- (void)willRemoveSubview:(NSView *)subview {
    [super willRemoveSubview:subview];
    // Wry closes the child, so retire its otherwise empty host after removal.
    dispatch_async(dispatch_get_main_queue(), ^{
        if (self.subviews.count == 0) [self removeFromSuperview];
    });
}
@end

bool AchbitInstallBrowserHost(NSView *page) {
    NSView *parent = page.superview;
    if (!parent) return false;
    if ([parent isKindOfClass:AchbitBrowserHost.class]) return true;
    AchbitBrowserHost *host = [[AchbitBrowserHost alloc] initWithFrame:parent.bounds];
    host.autoresizingMask = NSViewWidthSizable | NSViewHeightSizable;
    host.wantsLayer = YES;
    [parent addSubview:host positioned:NSWindowAbove relativeTo:page];
    [host addSubview:page];
    return true;
}

void AchbitBrowserChatFrame(NSView *page, double left, double top,
                            double width, double height, double radius) {
    AchbitBrowserHost *host = (AchbitBrowserHost *)page.superview;
    if ([host isKindOfClass:AchbitBrowserHost.class]) {
        [host setChat:NSMakeRect(left, top, width, height) radius:radius];
    }
}
