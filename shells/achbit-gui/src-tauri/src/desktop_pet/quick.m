// Local accessory to the workbench's existing nonactivating pet.
// Own only the actual control bounds. No transparent overlay or global monitor.
#import <Cocoa/Cocoa.h>
#import <QuartzCore/QuartzCore.h>
#include <stdbool.h>
#include <stdint.h>
extern void ac_quick_stroke(void);
extern bool ac_quick_submit(uint32_t, const char *, size_t);
extern void ac_quick_open(uint32_t);
static uint32_t nextRequest;
static const NSTimeInterval submissionTimeout = 15;
static NSDictionary<NSString *, NSString *> *labels;
static NSString *T(NSString *key) { return labels[key] ?: key; }
static BOOL still(void) { return NSWorkspace.sharedWorkspace.accessibilityDisplayShouldReduceMotion; }

@interface QuickPanel : NSPanel
@property BOOL writing;
@end
@implementation QuickPanel
- (BOOL)canBecomeKeyWindow { return self.writing; }
- (BOOL)canBecomeMainWindow { return NO; }
@end
@interface PetButton : NSButton
@end
@implementation PetButton
- (BOOL)acceptsFirstMouse:(NSEvent *)event { return YES; }
- (BOOL)acceptsFirstResponder { return NO; }
- (void)resetCursorRects { [self addCursorRect:self.bounds cursor:NSCursor.pointingHandCursor]; }
@end

@interface PetEditor : NSTextView
@property(copy) void (^sendBlock)(void);
@property(copy) void (^escapeBlock)(void);
@end
@implementation PetEditor
- (void)drawRect:(NSRect)rect {
    [super drawRect:rect];
    if (!self.string.length && !self.hasMarkedText) {
        [T(@"native.pet.quick.newChat") drawAtPoint:self.textContainerOrigin
          withAttributes:@{NSFontAttributeName:self.font,NSForegroundColorAttributeName:NSColor.placeholderTextColor}];
    }
}
- (void)keyDown:(NSEvent *)event {
    if (self.hasMarkedText) { [super keyDown:event]; return; }
    if (event.keyCode == 53) { self.escapeBlock(); return; }
    if (event.keyCode == 36 || event.keyCode == 76) {
        if (event.modifierFlags & (NSEventModifierFlagShift|NSEventModifierFlagOption)) [self insertNewlineIgnoringFieldEditor:self];
        else self.sendBlock();
        return;
    }
    [super keyDown:event];
}
- (void)performFindPanelAction:(id)sender {}
@end

@interface PetSurface : NSView
@end
@implementation PetSurface
- (void)viewDidChangeEffectiveAppearance { [super viewDidChangeEffectiveAppearance]; [self setNeedsDisplay:YES]; }
- (void)drawRect:(NSRect)rect {
    NSBezierPath *shape=[NSBezierPath bezierPathWithRoundedRect:NSInsetRect(self.bounds,.5,.5) xRadius:19 yRadius:19];
    BOOL dark = [[self.effectiveAppearance bestMatchFromAppearancesWithNames:@[NSAppearanceNameAqua,NSAppearanceNameDarkAqua]] isEqual:NSAppearanceNameDarkAqua];
    [[NSColor colorWithWhite:dark?.19:.998 alpha:1] setFill]; [shape fill];
    [[NSColor colorWithWhite:dark?1:0 alpha:dark?.15:.065] setStroke]; [shape stroke];
}
@end

typedef NS_ENUM(NSInteger, PetSendState) {
    PetEditing, PetOffered, PetSubmitting, PetUnconfirmed, PetRejected, PetAccepted
};
static BOOL preparingUpdate;

@interface PetQuick : NSObject<NSTextViewDelegate,NSWindowDelegate>
@property(weak) NSPanel *pet;
@property(strong) NSTrackingArea *petTracking;
@property(strong) QuickPanel *panel;
@property(strong) PetButton *trigger,*send,*close;
@property(strong) PetEditor *input;
@property(strong) NSScrollView *scroll;
@property(strong) NSTextField *notice;
@property BOOL insidePet, insidePanel;
@property PetSendState state;
@property NSTimeInterval lastInput;
@property NSTimeInterval claimDeadline;
@property(readonly) BOOL pending, responded;
@property uint32_t request;
- (void)showTrigger;
- (void)collapse;
- (void)submit;
- (void)layout;
@end

@implementation PetQuick
- (BOOL)pending {
    return self.state==PetOffered || self.state==PetSubmitting || self.state==PetUnconfirmed;
}
- (BOOL)responded { return self.state==PetAccepted; }
- (NSTrackingArea *)track:(NSView *)view {
    NSTrackingArea *area=[[NSTrackingArea alloc] initWithRect:NSZeroRect
        options:NSTrackingMouseEnteredAndExited|NSTrackingActiveAlways|NSTrackingInVisibleRect
        owner:self userInfo:nil];
    [view addTrackingArea:area];
    return area;
}
- (PetButton *)button:(NSString *)symbol action:(SEL)action {
    PetButton *b=[[PetButton alloc] initWithFrame:NSZeroRect];
    b.bordered=NO; b.title=@""; b.font=[NSFont systemFontOfSize:13 weight:NSFontWeightMedium];
    b.image=[NSImage imageWithSystemSymbolName:symbol accessibilityDescription:nil];
    b.imagePosition=NSImageOnly; b.target=self; b.action=action;
    b.focusRingType=NSFocusRingTypeNone;
    [self.panel.contentView addSubview:b]; return b;
}
- (instancetype)initWithPet:(NSPanel *)pet {
    if (!(self=[super init])) return nil;
    self.pet=pet;
    self.panel=[[QuickPanel alloc] initWithContentRect:NSMakeRect(0,0,96,38)
        styleMask:NSWindowStyleMaskNonactivatingPanel backing:NSBackingStoreBuffered defer:NO];
    QuickPanel *p=self.panel;
    p.delegate=self;
    p.title=@"Achbit Pet Quick Chat"; p.opaque=NO; p.backgroundColor=NSColor.clearColor;
    p.hasShadow=YES; p.releasedWhenClosed=NO; p.hidesOnDeactivate=NO;
    p.level=pet.level; p.excludedFromWindowsMenu=YES;
    p.collectionBehavior=NSWindowCollectionBehaviorCanJoinAllSpaces|NSWindowCollectionBehaviorFullScreenAuxiliary;
    p.animationBehavior=NSWindowAnimationBehaviorNone;
    p.contentView=[[PetSurface alloc] initWithFrame:NSMakeRect(0,0,96,38)];
    self.petTracking=[self track:pet.contentView]; [self track:p.contentView];
    self.trigger=[self button:@"square.and.pencil" action:@selector(write:)];
    self.trigger.imagePosition=NSImageLeading; self.trigger.imageHugsTitle=YES;
    self.trigger.contentTintColor=NSColor.labelColor;
    self.close=[self button:@"xmark" action:@selector(collapse)];
    self.close.contentTintColor=NSColor.secondaryLabelColor;
    self.send=[self button:@"arrow.up" action:@selector(submit)];
    self.send.wantsLayer=YES; self.send.layer.cornerRadius=13;
    self.send.image=[[NSImage imageWithSystemSymbolName:@"arrow.up" accessibilityDescription:nil]
        imageWithSymbolConfiguration:[NSImageSymbolConfiguration configurationWithPointSize:14 weight:NSFontWeightSemibold]];
    self.scroll=[[NSScrollView alloc] initWithFrame:NSMakeRect(36,10,240,20)];
    self.scroll.drawsBackground=NO; self.scroll.borderType=NSNoBorder;
    self.scroll.hasVerticalScroller=NO; self.scroll.hasHorizontalScroller=NO;
    PetEditor *edit=[[PetEditor alloc] initWithFrame:self.scroll.bounds]; self.input=edit;
    edit.richText=NO; edit.importsGraphics=NO; edit.allowsUndo=YES; edit.drawsBackground=NO;
    edit.font=[NSFont systemFontOfSize:14]; edit.textColor=NSColor.labelColor;
    edit.insertionPointColor=NSColor.labelColor; edit.textContainerInset=NSMakeSize(0,1);
    edit.textContainer.lineFragmentPadding=0; edit.textContainer.widthTracksTextView=YES;
    edit.minSize=NSMakeSize(0,20); edit.maxSize=NSMakeSize(10000,100000);
    edit.autoresizingMask=NSViewWidthSizable; edit.verticallyResizable=YES; edit.horizontallyResizable=NO;
    edit.automaticQuoteSubstitutionEnabled=NO; edit.automaticDashSubstitutionEnabled=NO;
    edit.automaticSpellingCorrectionEnabled=NO; edit.delegate=self;
    self.scroll.documentView=edit; [p.contentView addSubview:self.scroll];
    self.notice=[NSTextField labelWithString:@""]; self.notice.textColor=NSColor.systemRedColor;
    self.notice.font=[NSFont systemFontOfSize:11]; [p.contentView addSubview:self.notice];
    __weak PetQuick *weak=self;
    edit.sendBlock=^{ [weak submit]; }; edit.escapeBlock=^{ [weak collapse]; };
    for (NSNotificationName n in @[NSWindowDidMoveNotification,NSWindowDidResizeNotification,NSWindowDidChangeScreenNotification])
        [NSNotificationCenter.defaultCenter addObserver:self selector:@selector(follow:) name:n object:pet];
    return self;
}
- (void)follow:(NSNotification *)note {
    if (!self.panel.visible) return;
    if (!self.panel.writing && !self.responded) [self hide];
    else [self layout];
}
- (void)hide {
    [NSObject cancelPreviousPerformRequestsWithTarget:self selector:@selector(hideIfAway) object:nil];
    self.insidePanel=NO; [self.panel orderOut:nil];
}
- (void)hideIfAway {
    if (!self.insidePet && !self.insidePanel && !self.panel.writing && !self.responded) [self hide];
}
- (void)mouseEntered:(NSEvent *)event {
    if (event.trackingArea==self.petTracking) self.insidePet=YES;
    else self.insidePanel=YES;
    [NSObject cancelPreviousPerformRequestsWithTarget:self selector:@selector(hideIfAway) object:nil];
    if (!self.panel.writing && !self.panel.visible && !(NSEvent.pressedMouseButtons & 1)) [self showTrigger];
}
- (void)mouseExited:(NSEvent *)event {
    if (event.trackingArea==self.petTracking) self.insidePet=NO;
    else self.insidePanel=NO;
    [self performSelector:@selector(hideIfAway) withObject:nil afterDelay:.28];
}
- (BOOL)hasText {
    return [self.input.string stringByTrimmingCharactersInSet:NSCharacterSet.whitespaceAndNewlineCharacterSet].length>0;
}
- (void)layout {
    QuickPanel *p=self.panel;
    NSRect pet=self.pet.frame, screen=(self.pet.screen ?: NSScreen.mainScreen).visibleFrame;
    BOOL open=p.writing;
    NSString *label=self.responded?T(@"native.pet.quick.view"):(self.hasText?T(@"native.pet.quick.resume"):T(@"native.pet.quick.message"));
    self.trigger.title=[@" " stringByAppendingString:label];
    self.trigger.image=[NSImage imageWithSystemSymbolName:self.responded?@"arrow.up.right":@"square.and.pencil" accessibilityDescription:nil];
    [self.trigger setAccessibilityLabel:label];
    [self.input setAccessibilityLabel:T(@"native.pet.quick.newChat")];
    [self.close setAccessibilityLabel:T(@"native.pet.quick.collapseComposer")];
    [self.send setAccessibilityLabel:T(@"native.pet.quick.sendMessage")];
    self.trigger.hidden=open; self.close.hidden=!open; self.scroll.hidden=!open;
    BOOL delayed=self.state==PetUnconfirmed, showNotice=delayed||self.state==PetRejected;
    self.send.hidden=!open; self.notice.hidden=!open||!showNotice;
    self.notice.textColor=delayed?NSColor.secondaryLabelColor:NSColor.systemRedColor;
    self.notice.stringValue=delayed?T(@"native.pet.quick.pending")
        :T(@"native.pet.quick.rejected");
    CGFloat width=open?MIN(342,screen.size.width-16):MAX(92,ceil(self.trigger.intrinsicContentSize.width)+28);
    CGFloat extra=showNotice?20:0, textHeight=20;
    if (open) {
        self.scroll.frame=NSMakeRect(36,11+extra,width-84,20);
        [self.input.layoutManager ensureLayoutForTextContainer:self.input.textContainer];
        CGFloat text=ceil([self.input.layoutManager usedRectForTextContainer:self.input.textContainer].size.height)+3;
        textHeight=MAX(20,MIN(text,96));
    }
    CGFloat height=open?textHeight+22+extra:38;
    CGFloat x=MAX(NSMinX(screen)+7,MIN(NSMaxX(screen)-width-7,round(NSMidX(pet)-width/2)));
    CGFloat y=NSMinY(pet)-height-7;
    if (y<NSMinY(screen)+5) y=NSMaxY(pet)+5;
    y=MAX(NSMinY(screen)+4,MIN(NSMaxY(screen)-height-4,y));
    [p setFrame:NSMakeRect(x,y,width,height) display:YES];
    self.trigger.frame=p.contentView.bounds;
    self.scroll.frame=NSMakeRect(36,11+extra,width-84,textHeight);
    self.notice.frame=NSMakeRect(36,7,width-80,16);
    self.close.frame=NSMakeRect(5,7+extra,28,28);
    self.send.frame=NSMakeRect(width-34,8+extra,26,26);
    self.trigger.enabled=!preparingUpdate;
    self.input.editable=!preparingUpdate&&!self.pending;
    self.send.enabled=self.hasText&&self.input.editable;
    self.send.alphaValue=self.send.enabled?1:.3;
    self.send.layer.backgroundColor=NSColor.labelColor.CGColor;
    self.send.contentTintColor=NSColor.windowBackgroundColor;
    [self.input setNeedsDisplay:YES]; [p.contentView setNeedsDisplay:YES]; [p invalidateShadow];
}
- (void)showTrigger {
    [self layout];
    if (self.panel.visible) return;
    self.panel.alphaValue=still()?1:0;
    [self.panel orderFrontRegardless];
    if (!still()) [NSAnimationContext runAnimationGroup:^(NSAnimationContext *ctx){
        ctx.duration=.12; self.panel.animator.alphaValue=1;
    } completionHandler:nil];
}
- (void)write:(id)sender {
    if (preparingUpdate) return;
    if (self.responded) {
        [NSObject cancelPreviousPerformRequestsWithTarget:self selector:@selector(endReceipt) object:nil];
        self.state=PetEditing; [self hide]; ac_quick_open(self.request); return;
    }
    self.panel.writing=YES; [self layout];
    self.panel.becomesKeyOnlyIfNeeded=NO;
    [self.panel makeKeyAndOrderFront:nil]; [self.panel makeFirstResponder:self.input];
    [self.input scrollRangeToVisible:self.input.selectedRange];
}
- (void)windowDidResignKey:(NSNotification *)note {
    if (self.panel.writing) [self collapse];
}
- (void)collapse {
    self.panel.writing=NO;
    [self hide];
}
- (void)textDidChange:(NSNotification *)notification {
    self.lastInput=NSProcessInfo.processInfo.systemUptime;
    if (self.state==PetRejected) self.state=PetEditing;
    [self layout]; [self.input scrollRangeToVisible:self.input.selectedRange];
    ac_quick_stroke();
}
- (void)submit {
    if (preparingUpdate || self.pending || !self.panel.writing || !self.hasText || self.input.hasMarkedText) return;
    self.state=PetOffered;
    self.request=++nextRequest;
    self.claimDeadline=NSProcessInfo.processInfo.systemUptime+submissionTimeout;
    [self layout];
    NSString *text = self.input.string;
    if (!ac_quick_submit(self.request, text.UTF8String, [text lengthOfBytesUsingEncoding:NSUTF8StringEncoding])) [self finish:NO];
    else [self performSelector:@selector(timeout) withObject:nil afterDelay:submissionTimeout];
}
- (void)timeout {
    if (self.state==PetOffered) [self finish:NO];
    else if (self.state==PetSubmitting) {
        self.state=PetUnconfirmed;
        [self layout];
    }
}
- (void)endReceipt {
    if (!self.responded) return;
    self.state=PetEditing;
    [self layout]; [self hideIfAway];
}
- (void)finish:(BOOL)success {
    if (!self.pending) return;
    [NSObject cancelPreviousPerformRequestsWithTarget:self selector:@selector(timeout) object:nil];
    if (!success) {
        self.state=PetRejected; [self layout];
        if (self.panel.writing) [self.panel makeFirstResponder:self.input];
        return;
    }
    self.input.string=@""; [self.input.undoManager removeAllActionsWithTarget:self.input];
    self.state=PetAccepted; self.panel.writing=NO;
    [self.panel resignKeyWindow]; [self showTrigger];
    [self performSelector:@selector(endReceipt) withObject:nil afterDelay:3.2];
}
- (void)discard {
    [NSObject cancelPreviousPerformRequestsWithTarget:self];
    [NSNotificationCenter.defaultCenter removeObserver:self];
    [self.pet.contentView removeTrackingArea:self.petTracking];
    self.panel.delegate=nil; [self.panel orderOut:nil];
}
@end
static PetQuick *accessory;
void ac_quick_attach(NSPanel *owner) {
    [accessory discard]; accessory=[[PetQuick alloc] initWithPet:owner];
}
void ac_quick_locale(const uint8_t *bytes, size_t length) {
    NSData *data = [NSData dataWithBytes:bytes length:length];
    labels = [NSJSONSerialization JSONObjectWithData:data options:0 error:NULL];
    if (accessory.panel.visible) [accessory layout];
}
void ac_quick_detach(void) { [accessory discard]; accessory=nil; }
// Claim on the main thread before creating a Session. An expired offer cannot start later.
bool ac_quick_claim(uint32_t request) {
    if (accessory.state!=PetOffered || accessory.request!=request) return false;
    // A busy main run loop can deliver the claim before the overdue timer.
    if (NSProcessInfo.processInfo.systemUptime >= accessory.claimDeadline) {
        [accessory timeout];
        return false;
    }
    accessory.state=PetSubmitting;
    return true;
}
bool ac_quick_hold_for_update(bool manual) {
    BOOL draft=accessory.input.string.length || accessory.input.hasMarkedText || accessory.pending;
    BOOL recent=accessory.lastInput>0 && NSProcessInfo.processInfo.systemUptime-accessory.lastInput<15;
    if (!manual && (draft || recent)) return true;
    preparingUpdate=YES;
    [accessory layout];
    return draft;
}
void ac_quick_resume(void) {
    preparingUpdate=NO;
    [accessory layout];
}
bool ac_quick_reply(uint32_t request, bool success) {
    if (!accessory.pending || accessory.request != request) return false;
    [accessory finish:success];
    return true;
}
