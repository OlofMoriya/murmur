#import <AppKit/AppKit.h>
#import <ApplicationServices/ApplicationServices.h>
#import <Carbon/Carbon.h>
#include <stdint.h>
#include <stdbool.h>
#include <math.h>
#include <dlfcn.h>
#include <string.h>

typedef struct { double x, y, w, h; } PGRect;
typedef struct { uint32_t id, key, mods; } PGBinding;
extern void pg_tick(bool dirty, bool trusted);
extern void pg_space_changed(void);
extern void pg_action(uint32_t id);
extern void pg_space_cancel(void);
extern uint32_t pg_space_desktop_count(uint32_t *current);
extern void pg_group_named(uint32_t display, uint64_t group, const char *name, const char *key);
extern void pg_grouping_choice(uint32_t action, uint64_t token);
extern void pg_mouse(uint32_t phase, double x, double y);
extern void pg_screen(uint32_t screen, PGRect rect, const char *name);
extern void pg_closed(uint64_t id);
extern void pg_window(uint64_t id, uint32_t screen, PGRect rect, const char *bundle,
                      const char *title, bool visible, bool focused, bool eligible);

static bool dirty = true;
static double spaceSettlesAt;
static NSStatusItem *statusItem;
static NSMenuItem *statusLine;
static uint32_t menuState = 2;
static uint64_t nextWindow = 1;
static NSMutableDictionary<NSNumber *, id> *apps;
static NSMutableDictionary<NSNumber *, id> *windows;
static NSMutableSet<NSNumber *> *closedWindows;
static NSMutableArray *workspaceObservers;
static id mouseMonitor;
static EventHotKeyRef hotkeys[256];

@interface PGApp : NSObject
@property AXUIElementRef ax;
@property AXObserverRef observer;
@end
@implementation PGApp
- (void)dealloc {
    if (_observer) {
        CFRunLoopRemoveSource(CFRunLoopGetMain(), AXObserverGetRunLoopSource(_observer), kCFRunLoopCommonModes);
        CFRelease(_observer);
    }
    if (_ax) CFRelease(_ax);
}
@end

@interface PGWindow : NSObject
@property AXUIElementRef ax;
@property pid_t pid;
@property CGWindowID serverID;
@end
@implementation PGWindow
- (void)dealloc { if (_ax) CFRelease(_ax); }
@end

static id axGet(AXUIElementRef ax, CFStringRef key) {
    CFTypeRef value = NULL;
    if (!ax || AXUIElementCopyAttributeValue(ax, key, &value) != kAXErrorSuccess) return nil;
    return CFBridgingRelease(value);
}
static NSString *axString(AXUIElementRef ax, CFStringRef key) {
    id value = axGet(ax, key);
    return [value isKindOfClass:NSString.class] ? value : @"";
}
static bool axBool(AXUIElementRef ax, CFStringRef key) {
    id value = axGet(ax, key);
    return [value isKindOfClass:NSNumber.class] && [value boolValue];
}
static bool axFrame(AXUIElementRef ax, CGRect *frame) {
    id p = axGet(ax, kAXPositionAttribute), s = axGet(ax, kAXSizeAttribute);
    return p && s && CFGetTypeID((__bridge CFTypeRef)p) == AXValueGetTypeID() &&
        CFGetTypeID((__bridge CFTypeRef)s) == AXValueGetTypeID() &&
        AXValueGetValue((__bridge AXValueRef)p, kAXValueCGPointType, &frame->origin) &&
        AXValueGetValue((__bridge AXValueRef)s, kAXValueCGSizeType, &frame->size) &&
        !CGRectIsEmpty(*frame);
}
static PGRect convert(CGRect r) { return (PGRect){ r.origin.x, r.origin.y, r.size.width, r.size.height }; }
static CGRect screenRect(NSRect r, CGFloat top) { return CGRectMake(r.origin.x, top - NSMaxY(r), r.size.width, r.size.height); }
static uint32_t screenID(NSScreen *screen) { return [screen.deviceDescription[@"NSScreenNumber"] unsignedIntValue]; }
static uint32_t pickScreen(NSArray<NSScreen *> *screens, CGFloat top, CGRect frame) {
    double best = 0;
    uint32_t id = 0;
    for (NSScreen *screen in screens) {
        CGRect intersection = CGRectIntersection(frame, screenRect(screen.frame, top));
        double area = CGRectIsNull(intersection) ? 0 : intersection.size.width * intersection.size.height;
        if (area > best) { best = area; id = screenID(screen); }
    }
    return id;
}
static void axEvent(AXObserverRef observer, AXUIElementRef ax, CFStringRef name, void *ctx) {
    (void)observer; (void)ctx; dirty = true;
    if (CFEqual(name, kAXUIElementDestroyedNotification)) {
        for (NSNumber *key in windows) {
            PGWindow *window = windows[key];
            if (CFEqual(window.ax, ax)) { [closedWindows addObject:key]; break; }
        }
    }
}
static PGApp *observeApp(pid_t pid) {
    PGApp *app = apps[@(pid)];
    if (app) return app;
    app = [PGApp new];
    app.ax = AXUIElementCreateApplication(pid);
    AXUIElementSetMessagingTimeout(app.ax, 0.12);
    AXObserverRef observer = NULL;
    if (AXObserverCreate(pid, axEvent, &observer) == kAXErrorSuccess) {
        app.observer = observer;
        for (NSString *name in @[(__bridge NSString *)kAXWindowCreatedNotification,
                                 (__bridge NSString *)kAXFocusedWindowChangedNotification,
                                 (__bridge NSString *)kAXApplicationActivatedNotification,
                                 (__bridge NSString *)kAXApplicationHiddenNotification,
                                 (__bridge NSString *)kAXApplicationShownNotification]) {
            AXObserverAddNotification(observer, app.ax, (__bridge CFStringRef)name, NULL);
        }
        CFRunLoopAddSource(CFRunLoopGetMain(), AXObserverGetRunLoopSource(observer), kCFRunLoopCommonModes);
    }
    apps[@(pid)] = app;
    return app;
}
static void watchWindow(PGApp *app, AXUIElementRef ax, bool add) {
    if (!app.observer) return;
    for (NSString *name in @[(__bridge NSString *)kAXUIElementDestroyedNotification,
                             (__bridge NSString *)kAXWindowMiniaturizedNotification,
                             (__bridge NSString *)kAXWindowDeminiaturizedNotification,
                             (__bridge NSString *)kAXMovedNotification,
                             (__bridge NSString *)kAXResizedNotification,
                             (__bridge NSString *)kAXTitleChangedNotification]) {
        if (add) AXObserverAddNotification(app.observer, ax, (__bridge CFStringRef)name, NULL);
        else AXObserverRemoveNotification(app.observer, ax, (__bridge CFStringRef)name);
    }
}
// Optional read-only identity bridge. When unavailable, AX identity and
// geometry still work, but overlap never proves the frontmost drag source.
static CGWindowID serverIDFor(AXUIElementRef ax) {
    typedef AXError (*AXWindowIDFn)(AXUIElementRef, CGWindowID *);
    static AXWindowIDFn lookup;
    static dispatch_once_t once;
    dispatch_once(&once, ^{ lookup = (AXWindowIDFn)dlsym(RTLD_DEFAULT,"_AXUIElementGetWindow"); });
    CGWindowID id = kCGNullWindowID;
    @try { return lookup && lookup(ax,&id) == kAXErrorSuccess ? id : kCGNullWindowID; }
    @catch (NSException *exception) { (void)exception; return kCGNullWindowID; }
}
static NSNumber *windowID(PGApp *app, pid_t pid, AXUIElementRef ax, CGWindowID serverID) {
    for (NSNumber *key in windows.allKeys) {
        PGWindow *w = windows[key];
        if (w.pid != pid || (w.serverID && serverID && w.serverID != serverID)) continue;
        const bool sameAX = CFEqual(w.ax, ax);
        if (!sameAX && (!serverID || w.serverID != serverID)) continue;
        if (serverID) w.serverID = serverID;
        if (!sameAX) {
            watchWindow(app,w.ax,false);
            CFRelease(w.ax);
            w.ax = (AXUIElementRef)CFRetain(ax);
            [closedWindows removeObject:key];
            watchWindow(app,ax,true);
        }
        return key;
    }
    PGWindow *w = [PGWindow new];
    w.pid = pid;
    w.serverID = serverID;
    w.ax = (AXUIElementRef)CFRetain(ax);
    NSNumber *key = @(nextWindow++);
    windows[key] = w;
    watchWindow(app, ax, true);
    return key;
}

@interface PGSample : NSObject
@property (strong) NSNumber *key;
@property CGWindowID serverID;
@property CGRect frame;
@property (strong) NSString *title;
@property bool focused;
@property bool eligible;
@property bool onScreenCandidate;
@end
@implementation PGSample
@end

static bool sameFrame(CGRect a, CGRect b) {
    return fabs(a.origin.x-b.origin.x) <= 2 && fabs(a.origin.y-b.origin.y) <= 2 &&
        fabs(a.size.width-b.size.width) <= 2 && fabs(a.size.height-b.size.height) <= 2;
}

void pg_scan(void) {
    NSArray<NSScreen *> *screens = NSScreen.screens;
    CGFloat top = NSMaxY(screens.firstObject.frame);
    for (NSScreen *screen in screens) pg_screen(screenID(screen), convert(screenRect(screen.visibleFrame, top)), screen.localizedName.UTF8String ?: "");

    NSArray<NSDictionary *> *cg = CFBridgingRelease(CGWindowListCopyWindowInfo(
        kCGWindowListOptionOnScreenOnly | kCGWindowListExcludeDesktopElements, kCGNullWindowID));
    NSMutableDictionary<NSNumber *, NSNumber *> *owners = [NSMutableDictionary new];
    NSMutableDictionary<NSNumber *, NSMutableArray<NSValue *> *> *visible = [NSMutableDictionary new];
    const pid_t ownPID = NSProcessInfo.processInfo.processIdentifier;
    for (NSDictionary *row in cg) {
        NSNumber *pid = row[(__bridge NSString *)kCGWindowOwnerPID];
        if (pid.intValue == ownPID) continue; // Murmur overlays never count as tiles.
        NSNumber *number = row[(__bridge NSString *)kCGWindowNumber];
        if (pid && number) owners[number] = pid;
        if ([row[(__bridge NSString *)kCGWindowLayer] intValue] != 0) continue;
        NSDictionary *bounds = row[(__bridge NSString *)kCGWindowBounds];
        CGRect rect;
        if (!pid || !bounds || !CGRectMakeWithDictionaryRepresentation((__bridge CFDictionaryRef)bounds, &rect)) continue;
        if (!visible[pid]) visible[pid] = [NSMutableArray new];
        [visible[pid] addObject:[NSValue valueWithRect:NSRectFromCGRect(rect)]];
    }
    NSWorkspace *workspace = NSWorkspace.sharedWorkspace;
    pid_t front = workspace.frontmostApplication.processIdentifier;
    NSMutableSet<NSNumber *> *running = [NSMutableSet new];
    for (NSRunningApplication *runningApp in workspace.runningApplications) {
        pid_t pid = runningApp.processIdentifier;
        if (pid <= 0 || pid == ownPID || runningApp.terminated) continue;
        NSNumber *pidKey = @(pid);
        [running addObject:pidKey];
        if (runningApp.activationPolicy != NSApplicationActivationPolicyRegular) continue;
        PGApp *app = observeApp(pid);
        id elements = axGet(app.ax, kAXWindowsAttribute);
        if (![elements isKindOfClass:NSArray.class]) continue;
        id focused = pid == front ? axGet(app.ax, kAXFocusedWindowAttribute) : nil;
        NSMutableArray<PGSample *> *samples = [NSMutableArray new];
        for (id object in elements) {
            AXUIElementRef ax = (__bridge AXUIElementRef)object;
            if (CFGetTypeID(ax) != AXUIElementGetTypeID()) continue;
            NSString *sub = axString(ax, kAXSubroleAttribute);
            if (![sub isEqualToString:(__bridge NSString *)kAXStandardWindowSubrole]) continue;
            PGSample *s = [PGSample new];
            s.serverID = serverIDFor(ax);
            s.key = windowID(app, pid, ax, s.serverID);
            s.title = axString(ax, kAXTitleAttribute);
            s.focused = focused && CFEqual((__bridge CFTypeRef)focused, ax);
            s.eligible = !axBool(ax, CFSTR("AXFullScreen"));
            Boolean canMove = false, canResize = false;
            AXUIElementIsAttributeSettable(ax, kAXPositionAttribute, &canMove);
            AXUIElementIsAttributeSettable(ax, kAXSizeAttribute, &canResize);
            s.eligible = s.eligible && canMove && canResize;
            CGRect frame = CGRectZero;
            bool hasFrame = axFrame(ax, &frame);
            s.frame = frame;
            s.onScreenCandidate = hasFrame && !runningApp.hidden && !axBool(ax, kAXMinimizedAttribute);
            [samples addObject:s];
        }
        for (PGSample *s in samples) {
            bool onScreen = false;
            if (s.onScreenCandidate) {
                if (s.serverID) {
                    // An exact identity is unaffected when a float shares or
                    // covers a tile's frame. Never infer another Space's frame.
                    onScreen = [owners[@(s.serverID)] isEqual:pidKey];
                } else {
                    NSUInteger matches = 0, competing = 0;
                    for (NSValue *rect in visible[pidKey]) if (sameFrame(s.frame, NSRectToCGRect(rect.rectValue))) matches++;
                    if (matches) {
                        for (PGSample *other in samples) if (other.onScreenCandidate && sameFrame(s.frame, other.frame)) competing++;
                        onScreen = matches >= competing;
                    }
                }
                if (!s.serverID && NSProcessInfo.processInfo.systemUptime >= spaceSettlesAt) onScreen = onScreen || s.focused;
            }
            uint32_t screen = onScreen ? pickScreen(screens, top, s.frame) : 0;
            pg_window(s.key.unsignedLongLongValue, screen, convert(s.frame),
                      runningApp.bundleIdentifier.UTF8String ?: "", s.title.UTF8String ?: "", screen != 0, s.focused, s.eligible);
        }
    }
    // AX 'destroyed' sometimes describes an accessibility wrapper that will
    // be recreated when its Space is active. Confirm known windows against
    // the all-Spaces list, not the short on-screen list used for tiling.
    NSArray<NSDictionary *> *allWindows = closedWindows.count ? CFBridgingRelease(CGWindowListCopyWindowInfo(kCGWindowListOptionAll,kCGNullWindowID)) : nil;
    NSMutableDictionary<NSNumber *,NSNumber *> *allOwners = nil;
    if (allWindows.count) {
        allOwners = [NSMutableDictionary new];
        for (NSDictionary *row in allWindows) {
            NSNumber *number=row[(__bridge NSString *)kCGWindowNumber], *owner=row[(__bridge NSString *)kCGWindowOwnerPID];
            if (number && owner) allOwners[number]=owner;
        }
    }
    const bool settled = NSProcessInfo.processInfo.systemUptime >= spaceSettlesAt;
    for (NSNumber *key in windows.allKeys) {
        PGWindow *w = windows[key];
        bool closed = ![running containsObject:@(w.pid)];
        if (!closed && [closedWindows containsObject:key]) {
            if (w.serverID) closed = allOwners && ![allOwners[@(w.serverID)] isEqual:@(w.pid)];
            else closed = settled;
        }
        if (closed) {
            watchWindow(apps[@(w.pid)], w.ax, false);
            [windows removeObjectForKey:key];
            pg_closed(key.unsignedLongLongValue);
        }
    }
    [closedWindows removeAllObjects];
    for (NSNumber *pid in apps.allKeys) if (![running containsObject:pid]) [apps removeObjectForKey:pid];
}

// Identify the actual frontmost window at mouse-down. A frame overlap is
// not evidence that a tiled window was grabbed underneath a floating one.
uint64_t pg_drag_hit_at(double x, double y, bool *covered) {
    *covered = true;
    NSArray<NSDictionary *> *ordered = CFBridgingRelease(CGWindowListCopyWindowInfo(
        kCGWindowListOptionOnScreenOnly | kCGWindowListExcludeDesktopElements, kCGNullWindowID));
    pid_t coveringPid = 0;
    for (NSDictionary *row in ordered) {
        NSDictionary *bounds = row[(__bridge NSString *)kCGWindowBounds];
        CGRect rect;
        if (!bounds || !CGRectMakeWithDictionaryRepresentation((__bridge CFDictionaryRef)bounds,&rect) || !CGRectContainsPoint(rect,CGPointMake(x,y))) continue;
        pid_t pid = [row[(__bridge NSString *)kCGWindowOwnerPID] intValue];
        const CGWindowID number = [row[(__bridge NSString *)kCGWindowNumber] unsignedIntValue];
        if (number) for (NSNumber *key in windows) {
            PGWindow *w = windows[key];
            if (w.pid == pid && w.serverID == number) return key.unsignedLongLongValue;
        }
        if ([row[(__bridge NSString *)kCGWindowLayer] intValue] == 0) {
            // This window physically covers the point but does not have a
            // bridged AX ID. Do not accidentally select another mapped window.
            for (PGWindow *w in windows.allValues) if (w.pid == pid && w.serverID) return 0;
            coveringPid = pid;
            break;
        }
    }
    *covered = ordered == nil || coveringPid != 0;
    AXUIElementRef system = AXUIElementCreateSystemWide();
    AXUIElementSetMessagingTimeout(system, 0.12);
    AXUIElementRef raw = NULL;
    AXError error = AXUIElementCopyElementAtPosition(system, x, y, &raw);
    CFRelease(system);
    if (error != kAXErrorSuccess || !raw) return 0;
    id hit = CFBridgingRelease(raw);
    AXUIElementRef ax = (__bridge AXUIElementRef)hit;
    id top = axGet(ax, kAXTopLevelUIElementAttribute);
    if (top && CFGetTypeID((__bridge CFTypeRef)top) != AXUIElementGetTypeID()) top = nil;
    id containing = top ?: axGet(ax, kAXWindowAttribute);
    pid_t pid = 0;
    AXUIElementGetPid(ax, &pid);
    if (coveringPid && pid != coveringPid) return 0;
    for (NSNumber *key in windows) {
        PGWindow *w = windows[key];
        if (pid == w.pid && (CFEqual(w.ax, ax) || (containing && CFEqual(w.ax, (__bridge CFTypeRef)containing)))) {
            return key.unsignedLongLongValue;
        }
    }
    return 0;
}

uint64_t pg_drag_source_at(double x, double y) {
    bool covered;
    return pg_drag_hit_at(x, y, &covered);
}

bool pg_space_window(uint64_t id, AXUIElementRef *ax, CGRect *frame) {
    PGWindow *w = windows[@(id)];
    if (!w || !axFrame(w.ax, frame)) return false;
    *ax = w.ax;
    return true;
}

static bool setValue(AXUIElementRef ax, CFStringRef attr, AXValueType type, const void *value) {
    AXValueRef wrapped = AXValueCreate(type, value);
    if (!wrapped) return false;
    AXError err = AXUIElementSetAttributeValue(ax, attr, wrapped);
    CFRelease(wrapped);
    return err == kAXErrorSuccess;
}
bool pg_place(uint64_t id, PGRect target) {
    @autoreleasepool {
        PGWindow *w = windows[@(id)];
        if (!w) return false;
        CGRect current;
        CGRect desired = CGRectMake(target.x, target.y, target.w, target.h);
        if (axFrame(w.ax, &current) && sameFrame(current, desired)) return true;
        CGPoint p = desired.origin;
        CGSize s = desired.size;
        setValue(w.ax, kAXPositionAttribute, kAXValueCGPointType, &p);
        bool resized = setValue(w.ax, kAXSizeAttribute, kAXValueCGSizeType, &s);
        bool moved = setValue(w.ax, kAXPositionAttribute, kAXValueCGPointType, &p);
        return resized && moved;
    }
}
bool pg_focus(uint64_t id) {
    @autoreleasepool {
        PGWindow *w = windows[@(id)];
        if (!w) return false;
        PGApp *app = apps[@(w.pid)];
        NSRunningApplication *target = [NSRunningApplication runningApplicationWithProcessIdentifier:w.pid];
        if (!target) return false;
        if (!target.active) [target activateWithOptions:0];
        AXUIElementSetAttributeValue(w.ax, kAXMainAttribute, kCFBooleanTrue);
        if (app) AXUIElementSetAttributeValue(app.ax, kAXFocusedWindowAttribute, w.ax);
        AXError result = AXUIElementPerformAction(w.ax, kAXRaiseAction);
        dirty = true;
        return result == kAXErrorSuccess;
    }
}

static OSStatus hotkeyHandler(EventHandlerCallRef handler, EventRef event, void *data) {
    (void)handler; (void)data;
    EventHotKeyID key;
    if (GetEventParameter(event, kEventParamDirectObject, typeEventHotKeyID, NULL,
                          sizeof(key), NULL, &key) != noErr || key.signature != 0x50475244) return eventNotHandledErr;
    pg_action(key.id);
    return noErr;
}
int32_t pg_bind(PGBinding binding) {
    if (binding.id >= 256 || hotkeys[binding.id]) return paramErr;
    return RegisterEventHotKey(binding.key, binding.mods, (EventHotKeyID){0x50475244,binding.id},
                              GetApplicationEventTarget(), 0, &hotkeys[binding.id]);
}
void pg_unbind(uint32_t id) {
    if (id < 256 && hotkeys[id]) { UnregisterEventHotKey(hotkeys[id]); hotkeys[id] = NULL; }
}
// Mode keys are tapped only while the one-shot prefix is armed. Carbon
// remains responsible for ordinary, modified global hotkeys.
static CFMachPortRef prefixTap;
static CFRunLoopSourceRef prefixSource;
static PGBinding prefixBindings[64];
static size_t prefixCount;
static uint32_t prefixModifiers;
static uint64_t prefixGeneration;

static CGEventRef prefixKey(CGEventTapProxy proxy, CGEventType type, CGEventRef event, void *ctx) {
    (void)proxy; (void)ctx;
    if (type == kCGEventTapDisabledByTimeout && prefixTap) CGEventTapEnable(prefixTap, true);
    if (type != kCGEventKeyDown || !prefixCount || CGEventGetIntegerValueField(event, kCGKeyboardEventAutorepeat)) return event;
    const CGEventFlags flags = CGEventGetFlags(event);
    uint32_t modifiers = ((flags & kCGEventFlagMaskCommand) ? cmdKey : 0) |
        ((flags & kCGEventFlagMaskShift) ? shiftKey : 0) |
        ((flags & kCGEventFlagMaskAlternate) ? optionKey : 0) |
        ((flags & kCGEventFlagMaskControl) ? controlKey : 0);
    uint32_t key = (uint32_t)CGEventGetIntegerValueField(event, kCGKeyboardEventKeycode);
    uint32_t action = 0;
    for (size_t i = 0; i < prefixCount; ++i) {
        PGBinding b = prefixBindings[i];
        if (b.key == key && b.mods == modifiers) { action = b.id; break; }
        if (b.key == key && b.mods == (modifiers & ~prefixModifiers)) action = b.id;
    }
    if (!action) return event;
    prefixCount = 0;
    uint64_t generation = prefixGeneration;
    dispatch_async(dispatch_get_main_queue(), ^{
        if (generation == prefixGeneration) pg_action(action);
    });
    return NULL;
}
void pg_prefix_close(void) {
    prefixGeneration++;
    prefixCount = 0;
    if (prefixSource) {
        CFRunLoopRemoveSource(CFRunLoopGetMain(), prefixSource, kCFRunLoopCommonModes);
        CFRelease(prefixSource);
        prefixSource = NULL;
    }
    if (prefixTap) {
        CFMachPortInvalidate(prefixTap);
        CFRelease(prefixTap);
        prefixTap = NULL;
    }
}
bool pg_prefix_open(const PGBinding *bindings, size_t count, uint32_t chordMods) {
    pg_prefix_close();
    if (!count || count > sizeof(prefixBindings)/sizeof(*prefixBindings)) return false;
    prefixTap = CGEventTapCreate(kCGSessionEventTap, kCGHeadInsertEventTap, kCGEventTapOptionDefault,
                                 CGEventMaskBit(kCGEventKeyDown), prefixKey, NULL);
    if (!prefixTap) return false;
    prefixSource = CFMachPortCreateRunLoopSource(kCFAllocatorDefault, prefixTap, 0);
    if (!prefixSource) { pg_prefix_close(); return false; }
    memcpy(prefixBindings, bindings, count * sizeof(*bindings));
    prefixCount = count;
    prefixModifiers = chordMods;
    CFRunLoopAddSource(CFRunLoopGetMain(), prefixSource, kCFRunLoopCommonModes);
    CGEventTapEnable(prefixTap, true);
    return true;
}

@interface PGDragBorder : NSView
@end
@implementation PGDragBorder
- (void)drawRect:(NSRect)dirtyRect {
    (void)dirtyRect;
    NSBezierPath *path = [NSBezierPath bezierPathWithRoundedRect:NSInsetRect(self.bounds, 3, 3) xRadius:7 yRadius:7];
    [[NSColor colorWithWhite:0 alpha:0.55] setStroke];
    path.lineWidth = 6;
    [path stroke];
    [NSColor.whiteColor setStroke];
    path.lineWidth = 3;
    [path stroke];
}
@end
void pg_drag_preview(bool visible, PGRect rect) {
    static NSWindow *border;
    if (!visible) { [border orderOut:nil]; return; }
    if (!border) {
        border = [[NSWindow alloc] initWithContentRect:NSMakeRect(0,0,100,100)
            styleMask:NSWindowStyleMaskBorderless backing:NSBackingStoreBuffered defer:NO];
        border.opaque = NO;
        border.backgroundColor = NSColor.clearColor;
        border.hasShadow = NO;
        border.ignoresMouseEvents = YES;
        border.level = NSFloatingWindowLevel;
        border.collectionBehavior = NSWindowCollectionBehaviorCanJoinAllSpaces | NSWindowCollectionBehaviorIgnoresCycle;
        border.contentView = [[PGDragBorder alloc] initWithFrame:NSMakeRect(0,0,100,100)];
    }
    CGFloat top = NSMaxY(NSScreen.screens.firstObject.frame);
    [border setFrame:NSMakeRect(rect.x, top - rect.y - rect.h, rect.w, rect.h) display:YES];
    [border orderFrontRegardless];
}

@interface PGPickerView : NSView
@property (strong) NSMutableArray<NSDictionary *> *marks;
@property NSPoint globalOrigin;
@end
@implementation PGPickerView
- (BOOL)isFlipped { return YES; }
- (void)drawRect:(NSRect)dirty {
    (void)dirty;
    for (NSDictionary *mark in self.marks) {
        NSRect r = [mark[@"frame"] rectValue];
        r.origin.x -= self.globalOrigin.x;
        r.origin.y -= self.globalOrigin.y;
        NSString *text = mark[@"text"];
        if (!text.length) {
            NSBezierPath *shape = [NSBezierPath bezierPathWithRoundedRect:NSInsetRect(r,2,2) xRadius:10 yRadius:10];
            [[NSColor colorWithWhite:0 alpha:0.72] setStroke]; shape.lineWidth = 6; [shape stroke];
            [[NSColor colorWithSRGBRed:0.60 green:0.95 blue:0.86 alpha:1] setStroke]; shape.lineWidth = 3; [shape stroke];
            continue;
        }
        NSDictionary *attrs = @{NSFontAttributeName: [NSFont monospacedSystemFontOfSize:13 weight:NSFontWeightSemibold],
                                NSForegroundColorAttributeName: NSColor.whiteColor};
        NSSize size = [text boundingRectWithSize:NSMakeSize(MAX(1, MIN(r.size.width-16,480)),800)
             options:NSStringDrawingUsesLineFragmentOrigin | NSStringDrawingTruncatesLastVisibleLine attributes:attrs context:nil].size;
        CGFloat width = MIN(MAX(1,r.size.width-8),ceil(size.width)+16);
        CGFloat height = MIN(MAX(1,r.size.height-8),ceil(size.height)+10);
        CGFloat x = [mark[@"right"] boolValue] ? NSMaxX(r)-width-6 : NSMinX(r)+6;
        NSRect chip = NSMakeRect(x,NSMinY(r)+6,width,height);
        [[NSColor colorWithSRGBRed:0.05 green:0.12 blue:0.16 alpha:0.95] setFill];
        [[NSBezierPath bezierPathWithRoundedRect:chip xRadius:6 yRadius:6] fill];
        [text drawWithRect:NSInsetRect(chip,7,4) options:NSStringDrawingUsesLineFragmentOrigin | NSStringDrawingTruncatesLastVisibleLine attributes:attrs context:nil];
    }
}
@end
static NSMutableDictionary<NSNumber *, NSWindow *> *pickerWindows;
void pg_picker_clear(void) {
    for (NSWindow *window in pickerWindows.allValues) [window orderOut:nil];
    pickerWindows = nil;
}
void pg_picker_mark(uint32_t display, PGRect rect, const char *label, bool right) {
    if (!pickerWindows) pickerWindows = [NSMutableDictionary new];
    NSWindow *window = pickerWindows[@(display)];
    if (!window) {
        NSScreen *screen = nil;
        for (NSScreen *s in NSScreen.screens) if (screenID(s) == display) { screen = s; break; }
        if (!screen) return;
        window = [[NSWindow alloc] initWithContentRect:screen.frame styleMask:NSWindowStyleMaskBorderless
                         backing:NSBackingStoreBuffered defer:NO];
        window.opaque = NO;
        window.backgroundColor = NSColor.clearColor;
        window.hasShadow = NO;
        window.ignoresMouseEvents = YES;
        window.level = NSFloatingWindowLevel;
        window.collectionBehavior = NSWindowCollectionBehaviorCanJoinAllSpaces | NSWindowCollectionBehaviorIgnoresCycle;
        PGPickerView *view = [[PGPickerView alloc] initWithFrame:NSMakeRect(0,0,screen.frame.size.width,screen.frame.size.height)];
        view.marks = [NSMutableArray new];
        view.globalOrigin = NSMakePoint(NSMinX(screen.frame), NSMaxY(NSScreen.screens.firstObject.frame)-NSMaxY(screen.frame));
        window.contentView = view;
        pickerWindows[@(display)] = window;
    }
    PGPickerView *view = (PGPickerView *)window.contentView;
    [view.marks addObject:@{@"frame":[NSValue valueWithRect:NSMakeRect(rect.x,rect.y,rect.w,rect.h)],
                           @"text":label ? ([NSString stringWithUTF8String:label] ?: @"") : @"", @"right":@(right)}];
}
void pg_picker_show(void) {
    for (NSWindow *window in pickerWindows.allValues) {
        [window.contentView setNeedsDisplay:YES];
        [window orderFrontRegardless];
    }
}
void pg_name_group_dialog(uint32_t display, uint64_t group, const char *name, const char *key) {
    NSString *initialName = [NSString stringWithUTF8String:name] ?: @"";
    NSString *initialKey = [NSString stringWithUTF8String:key] ?: @"";
    dispatch_async(dispatch_get_main_queue(), ^{
        NSAlert *alert = [NSAlert new];
        alert.messageText = @"Name Group";
        alert.informativeText = @"Choose a name and an optional letter for the keyboard picker.";
        [alert addButtonWithTitle:@"Save"];
        [alert addButtonWithTitle:@"Cancel"];
        NSView *fields = [[NSView alloc] initWithFrame:NSMakeRect(0,0,285,56)];
        NSTextField *title = [[NSTextField alloc] initWithFrame:NSMakeRect(0,32,285,24)];
        title.placeholderString = @"Group name (e.g. Terminals)";
        title.stringValue = initialName;
        NSTextField *shortcut = [[NSTextField alloc] initWithFrame:NSMakeRect(0,0,285,24)];
        shortcut.placeholderString = @"Shortcut letter (automatic if blank)";
        shortcut.stringValue = initialKey;
        [fields addSubview:title]; [fields addSubview:shortcut];
        title.nextKeyView = shortcut;
        alert.accessoryView = fields;
        alert.window.initialFirstResponder = title;
        if ([NSApp respondsToSelector:@selector(activate)]) [NSApp activate];
        else [NSApp activateIgnoringOtherApps:YES];
        if ([alert runModal] == NSAlertFirstButtonReturn) pg_group_named(display,group,title.stringValue.UTF8String,shortcut.stringValue.UTF8String);
    });
}

@interface PGGroupingCard : NSObject
@property (strong) NSPanel *panel;
@property uint64_t token;
- (void)choose:(NSButton *)sender;
@end
@implementation PGGroupingCard
- (void)choose:(NSButton *)sender {
    uint32_t action = (uint32_t)sender.tag;
    uint64_t token = self.token;
    dispatch_async(dispatch_get_main_queue(), ^{ pg_grouping_choice(action,token); });
}
@end
static PGGroupingCard *groupingCard;
void pg_grouping_card_hide(void) {
    [groupingCard.panel orderOut:nil];
    groupingCard = nil;
}
void pg_grouping_card_show(uint64_t token, uint32_t state, const char *text) {
    pg_grouping_card_hide();
    PGGroupingCard *card = [PGGroupingCard new];
    card.token = token;
    NSScreen *screen = NSScreen.mainScreen ?: NSScreen.screens.firstObject;
    if (!screen) return;
    NSRect visible = screen.visibleFrame;
    NSRect frame = NSMakeRect(NSMaxX(visible)-382,NSMaxY(visible)-160,360,136);
    NSPanel *panel = [[NSPanel alloc] initWithContentRect:frame
        styleMask:NSWindowStyleMaskTitled | NSWindowStyleMaskNonactivatingPanel
        backing:NSBackingStoreBuffered defer:NO];
    panel.title = state == 0 ? @"Murmur — Layout Preview" : @"Murmur — Layout History";
    panel.floatingPanel = YES;
    panel.hidesOnDeactivate = NO;
    panel.becomesKeyOnlyIfNeeded = YES;
    panel.level = NSFloatingWindowLevel + 1;
    panel.collectionBehavior = NSWindowCollectionBehaviorMoveToActiveSpace | NSWindowCollectionBehaviorIgnoresCycle;
    NSView *view = [[NSView alloc] initWithFrame:NSMakeRect(0,0,360,136)];
    NSTextField *message = [NSTextField wrappingLabelWithString:[NSString stringWithUTF8String:text] ?: @""];
    message.frame = NSMakeRect(18,54,324,69);
    NSButton *primary = [NSButton buttonWithTitle:(state == 0 ? @"Apply" : @"Undo") target:card action:@selector(choose:)];
    NSButton *dismiss = [NSButton buttonWithTitle:(state == 0 ? @"Cancel" : @"Done") target:card action:@selector(choose:)];
    primary.tag = state == 0 ? 1 : 3;
    dismiss.tag = state == 0 ? 2 : 4;
    primary.keyEquivalent = @"\r";
    dismiss.keyEquivalent = @"\x1b";
    primary.frame = NSMakeRect(250,12,92,31);
    dismiss.frame = NSMakeRect(152,12,92,31);
    [view addSubview:message];
    if (state < 2) [view addSubview:primary];
    else dismiss.frame = primary.frame;
    [view addSubview:dismiss];
    panel.contentView = view;
    card.panel = panel;
    groupingCard = card;
    [panel orderFrontRegardless];
}

@interface PGToastPanel : NSPanel
@end
@implementation PGToastPanel
- (BOOL)canBecomeKeyWindow { return NO; }
- (BOOL)canBecomeMainWindow { return NO; }
@end

// Transient HUD; never activates the app, participates in tiling, or catches clicks.
void pg_space_feedback(const char *text, bool ok) {
    static NSPanel *feedback;
    [feedback orderOut:nil];
    feedback = nil;
    NSScreen *screen = NSScreen.mainScreen ?: NSScreen.screens.firstObject;
    NSString *message = [NSString stringWithUTF8String:text];
    if (!screen || !message.length) return;
    NSRect visible = screen.visibleFrame;
    NSFont *font = [NSFont systemFontOfSize:14 weight:NSFontWeightMedium];
    CGFloat textWidth = ceil([message sizeWithAttributes:@{NSFontAttributeName:font}].width);
    CGFloat width = MIN(MIN(420, NSWidth(visible)-32), textWidth+58);
    if (width <= 58) return;
    NSTextField *label = [NSTextField wrappingLabelWithString:message];
    label.font = font;
    label.textColor = NSColor.labelColor;
    CGFloat labelHeight = ceil([label.cell cellSizeForBounds:NSMakeRect(0,0,width-58,1000)].height);
    CGFloat height = MAX(20,labelHeight) + 24;
    NSRect frame = NSMakeRect(NSMaxX(visible)-width-16,NSMaxY(visible)-height-16,width,height);
    NSPanel *panel = [[PGToastPanel alloc] initWithContentRect:frame
        styleMask:NSWindowStyleMaskBorderless | NSWindowStyleMaskNonactivatingPanel
        backing:NSBackingStoreBuffered defer:NO];
    panel.floatingPanel = YES;
    panel.hidesOnDeactivate = NO;
    panel.ignoresMouseEvents = YES;
    panel.opaque = NO;
    panel.backgroundColor = NSColor.clearColor;
    panel.hasShadow = YES;
    panel.level = NSFloatingWindowLevel + 2;
    panel.collectionBehavior = NSWindowCollectionBehaviorTransient | NSWindowCollectionBehaviorIgnoresCycle;

    NSVisualEffectView *hud = [[NSVisualEffectView alloc] initWithFrame:NSMakeRect(0,0,width,height)];
    hud.material = NSVisualEffectMaterialHUDWindow;
    hud.blendingMode = NSVisualEffectBlendingModeBehindWindow;
    hud.state = NSVisualEffectStateActive;
    hud.wantsLayer = YES;
    hud.layer.cornerRadius = 14;
    hud.layer.masksToBounds = YES;
    panel.contentView = hud;

    NSImage *symbol = [NSImage imageWithSystemSymbolName:(ok ? @"checkmark.circle.fill" : @"exclamationmark.triangle.fill")
        accessibilityDescription:(ok ? @"Success" : @"Error")];
    NSImageView *icon = [[NSImageView alloc] initWithFrame:NSMakeRect(14,(height-20)/2,20,20)];
    icon.image = symbol;
    icon.contentTintColor = ok ? NSColor.systemGreenColor : NSColor.systemOrangeColor;
    label.frame = NSMakeRect(44,(height-labelHeight)/2,width-58,labelHeight);
    [hud addSubview:icon];
    [hud addSubview:label];
    feedback = panel;
    [panel orderFrontRegardless];
    dispatch_after(dispatch_time(DISPATCH_TIME_NOW, (ok ? 3 : 5) * NSEC_PER_SEC), dispatch_get_main_queue(), ^{
        if (feedback == panel) {
            [panel orderOut:nil];
            feedback = nil;
        }
    });
}

// State values mirror Rust's MenuState enum.
void pg_status(const char *text, uint32_t state) {
    static int current = -1;
    menuState = state;
    NSStatusBarButton *button = statusItem.button;
    NSString *message = [NSString stringWithUTF8String:text] ?: @"Murmur";
    statusLine.title = message;
    button.toolTip = message;
    if (current == (int)state) return;
    current = (int)state;
    NSString *symbol = @"bird.fill";
    NSString *label = @"Murmur: Active";
    NSString *fallback = @"M";
    NSImage *image = nil;
    switch (state) {
        case 1: symbol = @"pause.circle.fill"; label = @"Murmur: Paused"; fallback = @"Ⅱ"; break;
        case 2: symbol = @"exclamationmark.triangle"; label = @"Murmur: Accessibility permission needed"; fallback = @"!"; break;
        case 3: symbol = @"keyboard.fill"; label = @"Murmur: Shortcut mode"; fallback = @"…"; break;
        default:
            image = [NSBundle.mainBundle imageForResource:@"MenuBarTemplate"];
            if (image) image.size = NSMakeSize(18, 18);
            break;
    }
    if (!image) {
        image = [NSImage imageWithSystemSymbolName:symbol accessibilityDescription:label];
        NSImageSymbolConfiguration *configuration = [NSImageSymbolConfiguration configurationWithPointSize:15 weight:NSFontWeightSemibold];
        image = [image imageWithSymbolConfiguration:configuration];
    }
    image.template = YES;
    button.title = image ? @"" : fallback;
    button.image = image;
    [button setAccessibilityLabel:label];
}

static NSWindow *guideWindow;
static NSTextView *guideText;
static NSArray<NSDictionary *> *guideSections;
static bool desktopSendsEnabled;

static void guideLine(NSMutableAttributedString *body, NSString *line, NSFont *font,
                      NSColor *color, CGFloat before, CGFloat after, bool row) {
    NSMutableParagraphStyle *style = [NSMutableParagraphStyle new];
    style.paragraphSpacingBefore = before;
    style.paragraphSpacing = after;
    if (row) style.tabStops = @[[[NSTextTab alloc] initWithTextAlignment:NSTextAlignmentRight location:520 options:@{}]];
    [body appendAttributedString:[[NSAttributedString alloc] initWithString:[line stringByAppendingString:@"\n"]
        attributes:@{NSFontAttributeName:font, NSForegroundColorAttributeName:color, NSParagraphStyleAttributeName:style}]];
}
static void renderGuide(void) {
    if (!guideText) return;
    NSMutableAttributedString *body = [NSMutableAttributedString new];
    guideLine(body,@"Murmur",[NSFont systemFontOfSize:34 weight:NSFontWeightBold],NSColor.labelColor,0,3,false);
    guideLine(body,@"A guide to arranging and moving windows",[NSFont systemFontOfSize:15],NSColor.secondaryLabelColor,0,14,false);
    for (NSDictionary *section in guideSections) {
        guideLine(body,section[@"title"],[NSFont systemFontOfSize:19 weight:NSFontWeightSemibold],NSColor.labelColor,18,7,false);
        NSString *note = section[@"note"];
        if (note) guideLine(body,note,[NSFont systemFontOfSize:13],NSColor.secondaryLabelColor,0,10,false);
        for (NSArray<NSString *> *row in section[@"rows"]) {
            NSString *line = [NSString stringWithFormat:@"%@\t%@",row[0],row[1]];
            guideLine(body,line,[NSFont systemFontOfSize:14],NSColor.labelColor,0,7,true);
            [body addAttributes:@{NSFontAttributeName:[NSFont monospacedSystemFontOfSize:13 weight:NSFontWeightMedium],
                                  NSForegroundColorAttributeName:NSColor.controlAccentColor}
                          range:NSMakeRange(body.length - row[1].length - 1,row[1].length)];
        }
    }
    [guideText.textStorage setAttributedString:body];
}
void pg_guide_update(const char *json, bool spaceSend) {
    NSData *data = [[NSString stringWithUTF8String:json] dataUsingEncoding:NSUTF8StringEncoding];
    id sections = data ? [NSJSONSerialization JSONObjectWithData:data options:0 error:NULL] : nil;
    if ([sections isKindOfClass:NSArray.class]) guideSections = sections;
    desktopSendsEnabled = spaceSend;
    renderGuide();
}
static void showGuide(void) {
    if (!guideWindow) {
        NSRect frame = NSMakeRect(0,0,600,MIN(650,NSHeight(NSScreen.mainScreen.visibleFrame)-80));
        if (frame.size.height < 260) frame.size.height = 500;
        guideWindow = [[NSWindow alloc] initWithContentRect:frame
            styleMask:NSWindowStyleMaskTitled | NSWindowStyleMaskClosable
            backing:NSBackingStoreBuffered defer:NO];
        guideWindow.releasedWhenClosed = NO;
        guideWindow.title = @"Murmur Guide & Shortcuts";
        NSScrollView *scroll = [[NSScrollView alloc] initWithFrame:frame];
        scroll.hasVerticalScroller = YES;
        guideText = [[NSTextView alloc] initWithFrame:(NSRect){NSZeroPoint,scroll.contentSize}];
        guideText.editable = NO;
        guideText.selectable = YES;
        guideText.backgroundColor = NSColor.windowBackgroundColor;
        guideText.textContainerInset = NSMakeSize(30,22);
        guideText.maxSize = NSMakeSize(CGFLOAT_MAX,CGFLOAT_MAX);
        guideText.verticallyResizable = YES;
        guideText.autoresizingMask = NSViewWidthSizable;
        guideText.textContainer.containerSize = NSMakeSize(scroll.contentSize.width,CGFLOAT_MAX);
        guideText.textContainer.widthTracksTextView = YES;
        scroll.documentView = guideText;
        guideWindow.contentView = scroll;
        renderGuide();
        [guideWindow center];
    }
    [NSApp activateIgnoringOtherApps:YES];
    [guideWindow makeKeyAndOrderFront:nil];
}

@interface PGDelegate : NSObject <NSApplicationDelegate, NSMenuDelegate>
@property (strong) NSMenu *desktopMenu;
@property (strong) NSAlert *permissionAlert;
@property BOOL offeredPermission;
- (void)menu:(NSMenuItem *)item;
@end
@implementation PGDelegate
- (void)dismissPermission:(id)sender {
    (void)sender;
    [self.permissionAlert.window orderOut:nil];
    self.permissionAlert = nil;
}
- (void)openAccessibilitySettings:(id)sender {
    [self dismissPermission:sender];
    NSURL *url = [NSURL URLWithString:@"x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility"];
    [NSWorkspace.sharedWorkspace openURL:url];
}
- (void)updatePermissionPrompt:(bool)trusted {
    if (trusted) {
        if (self.permissionAlert) [self dismissPermission:nil];
        self.offeredPermission = NO;
        return;
    }
    if (self.offeredPermission || menuState != 2) return;
    self.offeredPermission = YES;
    NSAlert *alert = [NSAlert new];
    alert.messageText = @"Murmur needs Accessibility access";
    alert.informativeText = @"Open System Settings and enable Murmur under Privacy & Security → Accessibility. If Murmur is missing, use + to add the app. Murmur will start arranging windows as soon as access is granted.";
    NSButton *settings = [alert addButtonWithTitle:@"Open Settings"];
    settings.target = self;
    settings.action = @selector(openAccessibilitySettings:);
    NSButton *later = [alert addButtonWithTitle:@"Not Now"];
    later.target = self;
    later.action = @selector(dismissPermission:);
    later.keyEquivalent = @"\x1b";
    self.permissionAlert = alert;
    // Display the alert without entering a modal loop: the IPC and AX timer
    // must keep running while the prompt is on screen.
    [alert layout];
    [alert.window center];
    if ([NSApp respondsToSelector:@selector(activate)]) [NSApp activate];
    else [NSApp activateIgnoringOtherApps:YES];
    [alert.window makeKeyAndOrderFront:nil];
}
- (void)menu:(NSMenuItem *)item {
    switch (item.tag) {
        case 1000: [self openAccessibilitySettings:item]; break;
        case 1001: [NSApp terminate:nil]; break;
        case 1002: showGuide(); break;
        default: pg_action((uint32_t)item.tag); break;
    }
}
- (NSMenuItem *)addCommand:(NSString *)title tag:(NSInteger)tag to:(NSMenu *)menu {
    NSMenuItem *item = [[NSMenuItem alloc] initWithTitle:title action:@selector(menu:) keyEquivalent:@""];
    item.target = self;
    item.tag = tag;
    [menu addItem:item];
    return item;
}
- (void)menuNeedsUpdate:(NSMenu *)menu {
    if (menu == self.desktopMenu) return;
    NSMenu *destinations = self.desktopMenu;
    [destinations removeAllItems];
    uint32_t current = 0;
    uint32_t count = desktopSendsEnabled ? pg_space_desktop_count(&current) : 0;
    if (!desktopSendsEnabled || !current || count < 2) {
        NSString *reason = !desktopSendsEnabled ? @"Enable desktop sending in config" :
            @"Requires two numbered desktops on the main display";
        [destinations addItemWithTitle:reason action:NULL keyEquivalent:@""];
        return;
    }
    for (uint32_t n = 1; n <= count; n++) {
        NSString *title = [NSString stringWithFormat:n == current ? @"Desktop %u (current)" : @"Desktop %u",n];
        if (n == current) [destinations addItemWithTitle:title action:NULL keyEquivalent:@""];
        else [self addCommand:title tag:40+n to:destinations];
    }
}
- (void)applicationWillTerminate:(NSNotification *)note {
    (void)note;
    pg_space_cancel();
}
- (void)applicationDidFinishLaunching:(NSNotification *)note {
    (void)note;
    apps = [NSMutableDictionary new]; windows = [NSMutableDictionary new];
    closedWindows = [NSMutableSet new]; workspaceObservers = [NSMutableArray new];
    EventTypeSpec spec = {kEventClassKeyboard, kEventHotKeyPressed};
    InstallEventHandler(GetApplicationEventTarget(), hotkeyHandler, 1, &spec, NULL, NULL);
    mouseMonitor = [NSEvent addGlobalMonitorForEventsMatchingMask:NSEventMaskLeftMouseDown | NSEventMaskLeftMouseDragged | NSEventMaskLeftMouseUp
        handler:^(NSEvent *event) {
            CGEventRef cg = event.CGEvent;
            if (!cg) return;
            CGPoint p = CGEventGetLocation(cg);
            uint32_t phase = event.type == NSEventTypeLeftMouseDown ? 0 : event.type == NSEventTypeLeftMouseDragged ? 1 : 2;
            pg_mouse(phase, p.x, p.y);
        }];
    statusItem = [NSStatusBar.systemStatusBar statusItemWithLength:NSSquareStatusItemLength];
    NSMenu *menu = [NSMenu new];
    statusLine = [[NSMenuItem alloc] initWithTitle:@"Starting Murmur…" action:NULL keyEquivalent:@""];
    pg_status("Starting Murmur…", 2);
    [menu addItem:statusLine];
    [menu addItem:NSMenuItem.separatorItem];
    [self addCommand:@"Guide & Shortcuts…" tag:1002 to:menu];
    [self addCommand:@"Enter Shortcut Mode" tag:9 to:menu];
    [menu addItem:NSMenuItem.separatorItem];
    NSMenu *layout = [[NSMenu alloc] initWithTitle:@"Groups & Layout"];
    [self addCommand:@"Retile Visible Groups" tag:10 to:layout];
    [self addCommand:@"Toggle Floating" tag:11 to:layout];
    [self addCommand:@"Cycle Group Layout" tag:12 to:layout];
    [self addCommand:@"Toggle Stacked Group" tag:15 to:layout];
    [layout addItem:NSMenuItem.separatorItem];
    [self addCommand:@"Name Focused Group…" tag:34 to:layout];
    [self addCommand:@"Move to New Group" tag:13 to:layout];
    [menu addItemWithTitle:layout.title action:NULL keyEquivalent:@""].submenu = layout;
    [self addCommand:@"Undo Layout Change" tag:35 to:menu];
    [menu addItem:NSMenuItem.separatorItem];
    self.desktopMenu = [[NSMenu alloc] initWithTitle:@"Send Window to Desktop"];
    [menu addItemWithTitle:self.desktopMenu.title action:NULL keyEquivalent:@""].submenu = self.desktopMenu;
    [self addCommand:@"Send Window to Display" tag:14 to:menu];
    [menu addItem:NSMenuItem.separatorItem];
    NSMenu *settings = [[NSMenu alloc] initWithTitle:@"Settings"];
    [self addCommand:@"Open Config" tag:31 to:settings];
    [self addCommand:@"Accessibility Settings" tag:1000 to:settings];
    [menu addItemWithTitle:settings.title action:NULL keyEquivalent:@""].submenu = settings;
    [self addCommand:@"Pause / Resume Murmur" tag:30 to:menu];
    [self addCommand:@"Quit Murmur" tag:1001 to:menu];
    menu.delegate = self;
    statusItem.menu = menu;
    NSNotificationCenter *center = NSWorkspace.sharedWorkspace.notificationCenter;
    for (NSString *name in @[NSWorkspaceDidLaunchApplicationNotification, NSWorkspaceDidTerminateApplicationNotification,
                             NSWorkspaceDidActivateApplicationNotification, NSWorkspaceActiveSpaceDidChangeNotification,
                             NSWorkspaceDidHideApplicationNotification, NSWorkspaceDidUnhideApplicationNotification,
                             NSWorkspaceDidWakeNotification]) {
        [workspaceObservers addObject:[center addObserverForName:name object:nil queue:NSOperationQueue.mainQueue
            usingBlock:^(NSNotification *n) {
                dirty = true;
                if ([n.name isEqualToString:NSWorkspaceActiveSpaceDidChangeNotification]) {
                    spaceSettlesAt = NSProcessInfo.processInfo.systemUptime + 0.45;
                    pg_space_changed();
                }
            }]];
    }
    [NSNotificationCenter.defaultCenter addObserverForName:NSApplicationDidChangeScreenParametersNotification object:nil
        queue:NSOperationQueue.mainQueue usingBlock:^(NSNotification *n) { (void)n; dirty = true; }];
    __weak PGDelegate *delegate = self;
    NSTimer *timer = [NSTimer timerWithTimeInterval:0.10 repeats:YES block:^(NSTimer *t) {
        @autoreleasepool {
            (void)t;
            bool changed = dirty;
            dirty = false;
            bool trusted = AXIsProcessTrusted();
            pg_tick(changed, trusted);
            [delegate updatePermissionPrompt:trusted];
        }
    }];
    [NSRunLoop.mainRunLoop addTimer:timer forMode:NSRunLoopCommonModes];
}
@end

void pg_run(void) {
    @autoreleasepool {
        NSApplication *app = NSApplication.sharedApplication;
        [app setActivationPolicy:NSApplicationActivationPolicyAccessory];
        __attribute__((objc_precise_lifetime)) PGDelegate *delegate = [PGDelegate new];
        app.delegate = delegate;
        [app run];
        (void)delegate;
    }
}
