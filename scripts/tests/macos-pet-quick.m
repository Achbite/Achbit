// Run on macOS with clang -fobjc-arc -framework Cocoa -framework QuartzCore scripts/tests/macos-pet-quick.m -o /tmp/achbit-pet-test
#import "../../shells/achbit-gui/src-tauri/src/desktop_pet/quick.m"
#include <assert.h>

static unsigned offers;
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
        accessory.panel.writing = YES;
        accessory.input.string = @"Keep this draft";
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
        ac_quick_detach();
        puts("PASS expired offer, guarded draft, exclusive retry and delayed reply");
    }
    return 0;
}
