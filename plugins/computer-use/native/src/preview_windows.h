// Included after ACShare and the primary maps. Only admitted visual observes acquire a stream.
// A parked stream retains its own frame source, never an input observation or a second Agent.
static NSMutableDictionary<NSString *, NSMutableArray<ACShare *> *> *ParkedWindows;
static NSArray<ACShare *> *OwnedWindows(NSString *key) {
    @synchronized (ACShare.class) {
        NSMutableArray *all = [NSMutableArray new];
        if (!key) {
            [all addObjectsFromArray:PreviewSources.allValues ?: @[]];
            for (NSArray *others in ParkedWindows.allValues) [all addObjectsFromArray:others];
        } else {
            if (PreviewSources[key]) [all addObject:PreviewSources[key]];
            if (ParkedWindows[key]) [all addObjectsFromArray:ParkedWindows[key]];
        }
        return all;
    }
}
// All mutations originate on the main queue. Socket readers snapshot membership under the class lock.
static void SelectWindowSource(NSString *key, ACShare *next) {
    ACShare *old = Shares[key];
    if (old == next) return;
    if (old) {
        ac_computer_feedback_clear(old.window, old.generation);
        @synchronized (old) {
            old.previewOnly = YES; old.generation = NextGeneration(); old.notBefore = mach_absolute_time();
            old.toolFrame = nil; old.latestFrame = nil; old.pointerPosition = nil;
        }
    }
    @synchronized (ACShare.class) {
        if (!PreviewSources) PreviewSources = [NSMutableDictionary new];
        if (!ParkedWindows) ParkedWindows = [NSMutableDictionary new];
        NSMutableArray *others = ParkedWindows[key] ?: [NSMutableArray new];
        [others removeObjectIdenticalTo:next]; if (old) [others addObject:old];
        if (others.count) ParkedWindows[key] = others; else [ParkedWindows removeObjectForKey:key];
        Shares[key] = next; PreviewSources[key] = next;
    }
    @synchronized (next) { next.previewOnly = NO; }
}
static void ForgetWindowSource(ACShare *share) {
    @synchronized (ACShare.class) {
        NSString *key = share.key;
        if (Shares[key] == share) [Shares removeObjectForKey:key];
        if (PreviewSources[key] == share) [PreviewSources removeObjectForKey:key];
        [ParkedWindows[key] removeObjectIdenticalTo:share];
        if (!ParkedWindows[key].count) [ParkedWindows removeObjectForKey:key];
    }
}
static ACShare *FindWindowSource(NSString *key, uint32_t window) {
    for (ACShare *entry in OwnedWindows(key)) if (entry.window == window) return entry;
    return nil;
}
