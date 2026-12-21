// Run on macOS with bash scripts/tests/macos-pet-quick.sh
#import "../../shells/achbit-gui/src-tauri/src/desktop_pet/quick.m"
#include <assert.h>

static unsigned offers;
static bool expanded;
bool ac_quick_toggle(void) { return expanded = !expanded; }
void ac_quick_hide_card(void) { expanded = false; }
void ac_quick_open_card(void) {}
void ac_quick_list(void) {}
void ac_quick_stroke(void) {}
void ac_quick_open(uint32_t request) {}
bool ac_quick_submit(uint32_t request, const char *text, size_t length) {
    offers++;
    return length > 0;
}

int main(void) {
    @autoreleasepool {
        [NSApplication sharedApplication];
        NSPanel *pet = [[NSPanel alloc] initWithContentRect:NSMakeRect(0, 0, 100, 100)
            styleMask:NSWindowStyleMaskBorderless backing:NSBackingStoreBuffered defer:NO];
        ac_quick_attach(pet);
        NSData *payload = [NSJSONSerialization dataWithJSONObject:@{
            @"labels": @{}, @"activity": @{@"title": @"Plan", @"status": @"Waiting", @"badge": @"2"}
        } options:0 error:NULL];
        ac_quick_locale(payload.bytes, payload.length);
        [accessory showTrigger];
        assert(accessory.bell.enabled && accessory.card.hidden);
        [accessory.bell performClick:nil];
        assert(expanded && !accessory.card.hidden);
        accessory.insidePet=accessory.insidePanel=NO;
        [accessory hideIfAway];
        assert(accessory.panel.visible && !accessory.card.hidden && accessory.bell.hidden);
        assert(accessory.trigger.hidden && accessory.list.hidden);
        assert(NSHeight(accessory.card.frame)==56 && NSHeight(accessory.panel.frame)==64);
        [accessory showTrigger];
        assert(!accessory.bell.hidden && !accessory.card.hidden);
        [accessory.bell performClick:nil];
        assert(!expanded && accessory.card.hidden);
        [accessory.bell performClick:nil];
        [accessory hideIfAway];
        // A fresh, unexpanded activity must never inherit the previous title's opt-in.
        ac_quick_locale(payload.bytes, payload.length);
        assert(!accessory.panel.visible && !expanded);
        [accessory showTrigger];
        [accessory.bell performClick:nil];
        [accessory.trigger performClick:nil];
        assert(accessory.panel.writing && !accessory.card.hidden);
        assert(!accessory.send.enabled);
        [accessory.input setMarkedText:@"拼" selectedRange:NSMakeRange(1,0) replacementRange:NSMakeRange(NSNotFound,0)];
        assert(accessory.input.hasMarkedText);
        assert(!accessory.send.enabled);
        [accessory submit];
        assert(!offers);
        [accessory.input insertText:@"拼" replacementRange:NSMakeRange(NSNotFound,0)];
        assert(!accessory.input.hasMarkedText && accessory.send.enabled);
        [accessory.input setMarkedText:@"音" selectedRange:NSMakeRange(1,0) replacementRange:NSMakeRange(NSNotFound,0)];
        assert(!accessory.send.enabled);
        [accessory.input unmarkText];
        assert(accessory.send.enabled);
        assert(ac_quick_hold_for_update(true) && !accessory.send.enabled);
        ac_quick_resume();
        assert(accessory.send.enabled);
        accessory.input.string = @"Keep this draft";
        [accessory.input setMarkedText:@"音" selectedRange:NSMakeRange(1,0)
            replacementRange:NSMakeRange(accessory.input.string.length,0)];
        assert(accessory.input.hasMarkedText);
        assert(!accessory.send.enabled);
        [accessory collapse];
        [accessory showTrigger];
        [accessory.bell performClick:nil];
        [accessory.trigger performClick:nil];
        assert([accessory.input.string hasPrefix:@"Keep this draft"]);
        assert(!accessory.input.hasMarkedText);
        assert(accessory.send.enabled);
        assert(expanded && !accessory.card.hidden);
        [accessory submit];
        uint32_t expired = accessory.request;
        assert(accessory.state == PetOffered && offers == 1);

        // Keep the run loop busy past the deadline, then deliver the claim before the timer.
        [NSThread sleepForTimeInterval:15.1];
        assert(!ac_quick_claim(expired));
        assert(!accessory.pending && accessory.hasText && accessory.input.editable);
        assert(ac_quick_hold_for_update(false));
        ac_quick_resume();

        [accessory submit];
        uint32_t retry = accessory.request;
        assert(retry != expired && offers == 2);
        assert(!ac_quick_reply(expired, true));
        assert(ac_quick_claim(retry) && !ac_quick_claim(retry));
        [accessory timeout];
        [accessory submit];
        assert(accessory.pending && offers == 2);
        assert(ac_quick_hold_for_update(true));
        ac_quick_resume();
        assert(ac_quick_reply(retry, true) && !ac_quick_reply(retry, true));
        assert(!accessory.hasText && accessory.responded);
        assert(!expanded && accessory.card.hidden && !accessory.panel.writing);
        ac_quick_detach();
        puts("PASS pinned activity and toolbar, IME guard and recovery, expired offer, guarded draft, exclusive retry and delayed reply");
    }
    return 0;
}
