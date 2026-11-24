#import <AppKit/AppKit.h>
#import <ApplicationServices/ApplicationServices.h>
#import <Carbon/Carbon.h>
#include <stdint.h>
#include <stdbool.h>
#include <math.h>
#include <string.h>

typedef struct { double x, y, w, h; } PGRect;
typedef struct { uint32_t id, key, mods; } PGBinding;
extern void pg_tick(bool dirty, bool trusted);
extern void pg_action(uint32_t id);
extern void pg_mouse(uint32_t phase, double x, double y);
extern void pg_screen(uint32_t screen, PGRect rect, const char *name);
extern void pg_closed(uint64_t id);
extern void pg_window(uint64_t id, uint32_t screen, PGRect rect, const char *bundle,
                      const char *title, bool visible, bool focused, bool eligible);

static bool dirty = true;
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
@property NSUInteger missed;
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
static NSNumber *windowID(PGApp *app, pid_t pid, AXUIElementRef ax) {
    for (NSNumber *key in windows) {
        PGWindow *w = windows[key];
        if (w.pid == pid && CFEqual(w.ax, ax)) { w.missed = 0; return key; }
    }
    PGWindow *w = [PGWindow new];
    w.pid = pid;
    w.ax = (AXUIElementRef)CFRetain(ax);
    NSNumber *key = @(nextWindow++);
    windows[key] = w;
    watchWindow(app, ax, true);
    return key;
}

@interface PGSample : NSObject
@property (strong) NSNumber *key;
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

    // This public API lists windows composited on the active Spaces. It has no AX IDs,
    // so correlate by PID/frame. Do not guess when identical windows straddle Spaces.
    NSArray<NSDictionary *> *cg = CFBridgingRelease(CGWindowListCopyWindowInfo(
        kCGWindowListOptionOnScreenOnly | kCGWindowListExcludeDesktopElements, kCGNullWindowID));
    NSMutableDictionary<NSNumber *, NSMutableArray<NSValue *> *> *visible = [NSMutableDictionary new];
    for (NSDictionary *row in cg) {
        if ([row[(__bridge NSString *)kCGWindowLayer] intValue] != 0) continue;
        NSNumber *pid = row[(__bridge NSString *)kCGWindowOwnerPID];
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
        if (pid <= 0 || pid == NSProcessInfo.processInfo.processIdentifier || runningApp.activationPolicy != NSApplicationActivationPolicyRegular) continue;
        NSNumber *pidKey = @(pid);
        [running addObject:pidKey];
        PGApp *app = observeApp(pid);
        id elements = axGet(app.ax, kAXWindowsAttribute);
        if (![elements isKindOfClass:NSArray.class]) continue;
        for (PGWindow *w in windows.allValues) if (w.pid == pid) w.missed++;
        id focused = pid == front ? axGet(app.ax, kAXFocusedWindowAttribute) : nil;
        NSMutableArray<PGSample *> *samples = [NSMutableArray new];
        for (id object in elements) {
            AXUIElementRef ax = (__bridge AXUIElementRef)object;
            if (CFGetTypeID(ax) != AXUIElementGetTypeID()) continue;
            NSString *sub = axString(ax, kAXSubroleAttribute);
            if (![sub isEqualToString:(__bridge NSString *)kAXStandardWindowSubrole]) continue;
            PGSample *s = [PGSample new];
            s.key = windowID(app, pid, ax);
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
                NSUInteger matches = 0, competing = 0;
                for (NSValue *rect in visible[pidKey]) if (sameFrame(s.frame, NSRectToCGRect(rect.rectValue))) matches++;
                if (matches) {
                    for (PGSample *other in samples) if (other.onScreenCandidate && sameFrame(s.frame, other.frame)) competing++;
                    onScreen = matches >= competing || s.focused;
                }
            }
            uint32_t screen = onScreen ? pickScreen(screens, top, s.frame) : 0;
            pg_window(s.key.unsignedLongLongValue, screen, convert(s.frame),
                      runningApp.bundleIdentifier.UTF8String ?: "", s.title.UTF8String ?: "", screen != 0, s.focused, s.eligible);
        }
    }
    for (NSNumber *key in windows.allKeys) {
        PGWindow *w = windows[key];
        if (![running containsObject:@(w.pid)]) [closedWindows addObject:key];
        if ([closedWindows containsObject:key] || w.missed >= 8) {
            watchWindow(apps[@(w.pid)], w.ax, false);
            [windows removeObjectForKey:key];
        }
    }
    for (NSNumber *id in closedWindows) pg_closed(id.unsignedLongLongValue);
    [closedWindows removeAllObjects];
    for (NSNumber *pid in apps.allKeys) if (![running containsObject:pid]) [apps removeObjectForKey:pid];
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
static PGBinding prefixBindings[32];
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

@interface PGDelegate : NSObject <NSApplicationDelegate>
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
        default: pg_action((uint32_t)item.tag); break;
    }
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
    NSArray *labels = @[@"Retile Visible Groups", @"Toggle Floating", @"Cycle Group Layout", @"Toggle Stacked Group", @"Move to New Group", @"Send Window to Display", @"Pause / Resume Murmur", @"Enter Shortcut Mode", @"Open Config", @"Accessibility Settings", @"Quit Murmur"];
    const int ids[] = {10,11,12,15,13,14,30,9,31,1000,1001};
    for (NSUInteger i = 0; i < labels.count; i++) {
        NSMenuItem *item = [[NSMenuItem alloc] initWithTitle:labels[i] action:@selector(menu:) keyEquivalent:@""];
        item.target = self; item.tag = ids[i]; [menu addItem:item];
    }
    statusItem.menu = menu;
    NSNotificationCenter *center = NSWorkspace.sharedWorkspace.notificationCenter;
    for (NSString *name in @[NSWorkspaceDidLaunchApplicationNotification, NSWorkspaceDidTerminateApplicationNotification,
                             NSWorkspaceDidActivateApplicationNotification, NSWorkspaceActiveSpaceDidChangeNotification,
                             NSWorkspaceDidHideApplicationNotification, NSWorkspaceDidUnhideApplicationNotification,
                             NSWorkspaceDidWakeNotification]) {
        [workspaceObservers addObject:[center addObserverForName:name object:nil queue:NSOperationQueue.mainQueue
            usingBlock:^(NSNotification *n) { (void)n; dirty = true; }]];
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
