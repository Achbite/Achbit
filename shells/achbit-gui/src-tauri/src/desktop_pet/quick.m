// Local accessory to the workbench's existing nonactivating pet.
// Own only the actual control bounds. No transparent overlay or global monitor.
#import <Cocoa/Cocoa.h>
#import <QuartzCore/QuartzCore.h>
#include <stdbool.h>
#include <stdint.h>
extern void ac_quick_stroke(void);
extern bool ac_quick_submit(uint32_t, const char *, size_t);
extern void ac_quick_open(uint32_t);
extern bool ac_quick_toggle(void);
extern void ac_quick_hide_card(void);
extern void ac_quick_open_card(void);
extern void ac_quick_list(void);
extern bool ac_quick_can_send(bool writing, bool editable, bool composing, bool hasText);
// Logical dimensions are owned by quick/surface.rs.
typedef struct { double width, height, barWidth, barHeight, cardTop, cardHeight; } PetLayout;
extern PetLayout ac_quick_layout(double available, bool open, double text, bool notice, bool expanded, bool toolbar);
extern bool ac_quick_leave(bool inside, bool writing, bool receipt);
static NSDictionary *activity;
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
@property(copy) NSString *badge;
@end
@implementation PetButton
- (BOOL)acceptsFirstMouse:(NSEvent *)event { return YES; }
- (BOOL)acceptsFirstResponder { return NO; }
- (void)resetCursorRects { [self addCursorRect:self.bounds cursor:NSCursor.pointingHandCursor]; }
- (void)drawRect:(NSRect)rect {
    [super drawRect:rect];
    if (!self.badge.length) return;
    NSDictionary *attrs=@{NSFontAttributeName:[NSFont systemFontOfSize:9 weight:NSFontWeightSemibold],
                          NSForegroundColorAttributeName:NSColor.whiteColor};
    NSSize size=[self.badge sizeWithAttributes:attrs];
    CGFloat width=MAX(13,ceil(size.width)+7);
    NSRect dot=NSMakeRect(NSWidth(self.bounds)-width-4,NSHeight(self.bounds)-18,width,13);
    NSBezierPath *path=[NSBezierPath bezierPathWithRoundedRect:dot xRadius:6.5 yRadius:6.5];
    [NSColor.windowBackgroundColor setStroke]; path.lineWidth=2; [path stroke];
    [NSColor.systemBlueColor setFill]; [path fill];
    [self.badge drawAtPoint:NSMakePoint(NSMidX(dot)-size.width/2,NSMidY(dot)-size.height/2) withAttributes:attrs];
}
@end

@interface PetCard : PetButton
@end
@implementation PetCard
- (void)drawRect:(NSRect)rect {
    NSRect box=NSInsetRect(self.bounds,17,10);
    NSMutableParagraphStyle *style=[NSMutableParagraphStyle new];
    style.alignment=NSTextAlignmentCenter;
    style.lineBreakMode=NSLineBreakByTruncatingTail;
    [activity[@"title"] drawInRect:NSMakeRect(box.origin.x,NSMinY(box),box.size.width,18)
        withAttributes:@{NSFontAttributeName:[NSFont systemFontOfSize:14 weight:NSFontWeightSemibold],
            NSForegroundColorAttributeName:self.highlighted?NSColor.systemBlueColor:NSColor.labelColor,
            NSParagraphStyleAttributeName:style}];
    [activity[@"status"] drawInRect:NSMakeRect(box.origin.x,NSMidY(box),box.size.width,18)
        withAttributes:@{NSFontAttributeName:[NSFont systemFontOfSize:13],
            NSForegroundColorAttributeName:NSColor.secondaryLabelColor, NSParagraphStyleAttributeName:style}];
}
@end

@interface PetEditor : NSTextView
@property(copy) void (^sendBlock)(void);
@property(copy) void (^escapeBlock)(void);
@property(copy) void (^compositionChanged)(void);
@end
@implementation PetEditor
// Marking and unmarking can leave the text unchanged.
- (void)setMarkedText:(id)text selectedRange:(NSRange)selection replacementRange:(NSRange)replacement {
    [super setMarkedText:text selectedRange:selection replacementRange:replacement];
    if (self.compositionChanged) self.compositionChanged();
}
- (void)unmarkText {
    [super unmarkText];
    if (self.compositionChanged) self.compositionChanged();
}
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
@property NSRect bar, card;
@property BOOL writing;
@end
@implementation PetSurface
- (void)viewDidChangeEffectiveAppearance { [super viewDidChangeEffectiveAppearance]; [self setNeedsDisplay:YES]; }
- (void)drawRect:(NSRect)rect {
    BOOL dark = [[self.effectiveAppearance bestMatchFromAppearancesWithNames:@[NSAppearanceNameAqua,NSAppearanceNameDarkAqua]] isEqual:NSAppearanceNameDarkAqua];
    NSRectFillUsingOperation(self.bounds, NSCompositingOperationClear);
    NSColor *paper=[NSColor colorWithWhite:dark?.19:.998 alpha:1];
    [paper setFill];
    CGFloat radius=MIN(22,NSHeight(self.bar)/2);
    [[NSBezierPath bezierPathWithRoundedRect:self.bar xRadius:radius yRadius:radius] fill];
    if (!self.writing && !NSIsEmptyRect(self.bar)) {
        [NSColor.separatorColor setFill];
        for (NSInteger i=1;i<3;i++)
            NSRectFill(NSMakeRect(NSMinX(self.bar)+NSWidth(self.bar)*i/3,NSMidY(self.bar)-10,.5,20));
    }
    if (!NSIsEmptyRect(self.card)) {
        if (NSMinY(self.card)>0) {
            [[NSColor colorWithWhite:dark?.16:.94 alpha:1] setFill];
            [[NSBezierPath bezierPathWithRoundedRect:NSInsetRect(NSOffsetRect(self.card,0,-8),11,0) xRadius:28 yRadius:28] fill];
        }
        [paper setFill];
        [[NSBezierPath bezierPathWithRoundedRect:self.card xRadius:28 yRadius:28] fill];
    }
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
@property(strong) PetButton *trigger,*send,*close,*list,*bell;
@property(strong) PetCard *card;
@property BOOL expanded, cardOnly;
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
- (void)syncSend;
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
    self.trigger.contentTintColor=NSColor.labelColor;
    self.list=[self button:@"waveform" action:@selector(listChats)];
    self.bell=[self button:@"bell" action:@selector(toggleCard)];
    self.card=[[PetCard alloc] initWithFrame:NSZeroRect];
    self.card.bordered=NO; self.card.target=self; self.card.action=@selector(openCard);
    [p.contentView addSubview:self.card];
    self.close=[self button:@"xmark" action:@selector(collapse)];
    self.close.contentTintColor=NSColor.secondaryLabelColor;
    self.close.wantsLayer=YES; self.close.layer.cornerRadius=12;
    self.send=[self button:@"arrow.up" action:@selector(submit)];
    self.send.wantsLayer=YES; self.send.layer.cornerRadius=12;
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
    edit.compositionChanged=^{ [weak syncSend]; };
    for (NSNotificationName n in @[NSWindowDidMoveNotification,NSWindowDidResizeNotification,NSWindowDidChangeScreenNotification])
        [NSNotificationCenter.defaultCenter addObserver:self selector:@selector(follow:) name:n object:pet];
    return self;
}
- (void)follow:(NSNotification *)note {
    if (!self.panel.visible) return;
    if (!self.panel.writing && !self.responded) self.cardOnly=YES;
    [self layout];
}
- (void)hide {
    ac_quick_hide_card(); self.expanded=NO; self.cardOnly=NO;
    [NSObject cancelPreviousPerformRequestsWithTarget:self selector:@selector(hideIfAway) object:nil];
    self.insidePanel=NO; [self.panel orderOut:nil];
}
- (void)listChats { [self hide]; ac_quick_list(); }
- (void)toggleCard { self.expanded=ac_quick_toggle(); [self layout]; }
- (void)openCard { ac_quick_open_card(); [self collapse]; }
- (void)hideIfAway {
    if (ac_quick_leave(self.insidePet || self.insidePanel, self.panel.writing, self.responded)) {
        self.cardOnly=YES;
        [self layout];
    }
}
- (void)mouseEntered:(NSEvent *)event {
    if (event.trackingArea==self.petTracking) self.insidePet=YES;
    else self.insidePanel=YES;
    [NSObject cancelPreviousPerformRequestsWithTarget:self selector:@selector(hideIfAway) object:nil];
    if (!self.panel.writing && (!self.panel.visible || (self.insidePet && self.cardOnly))
        && !(NSEvent.pressedMouseButtons & 1)) [self showTrigger];
}
- (void)mouseExited:(NSEvent *)event {
    if (event.trackingArea==self.petTracking) self.insidePet=NO;
    else self.insidePanel=NO;
    [self performSelector:@selector(hideIfAway) withObject:nil afterDelay:.28];
}
- (BOOL)hasText {
    return [self.input.string stringByTrimmingCharactersInSet:NSCharacterSet.whitespaceAndNewlineCharacterSet].length>0;
}
- (BOOL)canSend {
    return ac_quick_can_send(self.panel.writing,!preparingUpdate&&!self.pending,self.input.hasMarkedText,self.hasText);
}
- (void)syncSend {
    self.send.enabled=self.canSend;
    self.send.alphaValue=self.send.enabled?1:.42;
}
- (void)layout {
    QuickPanel *p=self.panel;
    NSRect pet=self.pet.frame, screen=(self.pet.screen ?: NSScreen.mainScreen).visibleFrame;
    BOOL open=p.writing;
    NSString *label=self.responded?T(@"native.pet.quick.view"):(self.hasText?T(@"native.pet.quick.resume"):T(@"native.pet.quick.message"));
    self.trigger.toolTip=label;
    self.trigger.image=[NSImage imageWithSystemSymbolName:self.responded?@"arrow.up.right":@"square.and.pencil" accessibilityDescription:nil];
    [self.trigger setAccessibilityLabel:label];
    BOOL active=[activity[@"badge"] length]>0;
    self.list.enabled=self.bell.enabled=active&&!preparingUpdate;
    self.list.hidden=self.bell.hidden=open || self.cardOnly;
    self.list.toolTip=T(@"native.pet.quick.activities");
    self.bell.toolTip=self.expanded?T(@"native.pet.quick.collapseActivity"):T(@"native.pet.quick.showActivity");
    [self.list setAccessibilityLabel:self.list.toolTip];
    [self.bell setAccessibilityLabel:self.bell.toolTip];
    self.bell.badge=self.expanded?nil:activity[@"badge"];
    self.bell.image=[NSImage imageWithSystemSymbolName:self.expanded?@"chevron.down":@"bell" accessibilityDescription:nil];
    self.card.hidden=!self.expanded;
    self.card.enabled=!preparingUpdate;
    [self.card setAccessibilityLabel:self.expanded?[NSString stringWithFormat:@"%@ · %@",activity[@"title"],activity[@"status"]]:@""];
    [self.card setNeedsDisplay:YES]; [self.bell setNeedsDisplay:YES];
    [self.input setAccessibilityLabel:T(@"native.pet.quick.newChat")];
    [self.close setAccessibilityLabel:T(@"native.pet.quick.collapseComposer")];
    [self.send setAccessibilityLabel:T(@"native.pet.quick.sendMessage")];
    self.trigger.hidden=open || self.cardOnly; self.close.hidden=!open; self.scroll.hidden=!open;
    BOOL delayed=self.state==PetUnconfirmed, showNotice=delayed||self.state==PetRejected;
    self.send.hidden=!open; self.notice.hidden=!open||!showNotice;
    self.notice.textColor=delayed?NSColor.secondaryLabelColor:NSColor.systemRedColor;
    self.notice.stringValue=delayed?T(@"native.pet.quick.pending")
        :T(@"native.pet.quick.rejected");
    CGFloat available=screen.size.width-14;
    PetLayout layout=ac_quick_layout(available,open,24,showNotice,self.expanded,!self.cardOnly);
    if (!layout.height) { [self hide]; return; }
    CGFloat width=layout.width, extra=showNotice?22:0, textHeight=24;
    if (open) {
        self.scroll.frame=NSMakeRect(39,9+extra,width-78,24);
        [self.input.layoutManager ensureLayoutForTextContainer:self.input.textContainer];
        CGFloat text=ceil([self.input.layoutManager usedRectForTextContainer:self.input.textContainer].size.height)+3;
        textHeight=MAX(24,MIN(text,104));
        layout=ac_quick_layout(available,open,textHeight,showNotice,self.expanded,!self.cardOnly);
    }
    BOOL stack=self.expanded && ![activity[@"badge"] isEqual:@"1"];
    CGFloat height=layout.height+(stack?8:0);
    CGFloat x=MAX(NSMinX(screen)+7,MIN(NSMaxX(screen)-width-7,round(NSMidX(pet)-width/2)));
    CGFloat y=NSMinY(pet)-height-7;
    if (y<NSMinY(screen)+5) y=NSMaxY(pet)+5;
    y=MAX(NSMinY(screen)+4,MIN(NSMaxY(screen)-height-4,y));
    [p setFrame:NSMakeRect(x,y,width,height) display:YES];
    PetSurface *surface=(PetSurface *)p.contentView;
    CGFloat left=(width-layout.barWidth)/2, bottom=height-layout.barHeight, cell=layout.barWidth/3;
    surface.writing=open;
    surface.bar=NSMakeRect(left,bottom,layout.barWidth,layout.barHeight);
    self.trigger.frame=NSMakeRect(left,bottom,cell,layout.barHeight);
    self.list.frame=NSOffsetRect(self.trigger.frame,cell,0);
    self.bell.frame=NSOffsetRect(self.list.frame,cell,0);
    surface.card=self.expanded?NSMakeRect(0,height-layout.cardTop-layout.cardHeight,width,layout.cardHeight):NSZeroRect;
    self.card.frame=surface.card;
    if (open) {
        self.scroll.frame=NSMakeRect(39,bottom+8+extra,width-78,textHeight);
        self.notice.frame=NSMakeRect(20,bottom+6,width-40,18);
        self.close.frame=NSMakeRect(10,bottom+10+extra,24,24);
        self.send.frame=NSMakeRect(width-34,bottom+10+extra,24,24);
    }
    self.trigger.enabled=!preparingUpdate;
    self.input.editable=!preparingUpdate&&!self.pending;
    [self syncSend];
    self.close.layer.backgroundColor=NSColor.quaternaryLabelColor.CGColor;
    self.send.layer.backgroundColor=NSColor.systemBlueColor.CGColor;
    self.send.contentTintColor=NSColor.whiteColor;
    [self.input setNeedsDisplay:YES]; [p.contentView setNeedsDisplay:YES]; [p invalidateShadow];
}
- (void)showTrigger {
    self.cardOnly=NO;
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
    // An interrupted input method may never send the final unmark. Keep the draft.
    if (self.input.hasMarkedText) {
        [self.input unmarkText];
        [self.input.inputContext discardMarkedText];
    }
    [self hide];
}
- (void)textDidChange:(NSNotification *)notification {
    self.lastInput=NSProcessInfo.processInfo.systemUptime;
    if (self.state==PetRejected) self.state=PetEditing;
    [self layout]; [self.input scrollRangeToVisible:self.input.selectedRange];
    ac_quick_stroke();
}
- (void)submit {
    if (!self.canSend) return;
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
    self.state=PetAccepted;
    [self collapse]; [self showTrigger];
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
    NSDictionary *payload=[NSJSONSerialization JSONObjectWithData:data options:0 error:NULL];
    labels=payload[@"labels"]; activity=payload[@"activity"];
    accessory.expanded=[activity[@"expanded"] boolValue];
    if (accessory.panel.visible) [accessory layout];
}
void ac_quick_detach(void) { ac_quick_hide_card(); [accessory discard]; accessory=nil; activity=nil; }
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
