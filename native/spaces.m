#import <AppKit/AppKit.h>
#import <ApplicationServices/ApplicationServices.h>
#import <dlfcn.h>
#include <stdbool.h>
#include <stdint.h>
#include <math.h>
#include "skylight_symbols.h"

@interface NSObject (PGBridgedSpaceMove)
- (instancetype)initWithWindows:(NSArray *)windows spaceID:(uint64_t)spaceID;
@end

// Private WindowServer queries and direct moves are optional. Older systems
// may fall back to Mission Control hotkeys, without injecting into Dock.
typedef int32_t (*ConnectionFn)(void);
typedef CFArrayRef (*DisplaysFn)(int32_t);
typedef CFArrayRef (*MembershipFn)(int32_t, int32_t, CFArrayRef);
typedef void (*MoveFn)(int32_t, CFArrayRef, uint64_t);
typedef AXError (*AXWindowIDFn)(AXUIElementRef, CGWindowID *);
static ConnectionFn connection;
static DisplaysFn displaySpaces;
static MembershipFn membership;
static MoveFn moveDirect;
static int64_t (*submitBridgedMove)(void *);
static Class bridgedMoveClass;
static AXWindowIDFn windowID;
static const CGEventFlags modifierMask = kCGEventFlagMaskCommand | kCGEventFlagMaskAlternate |
    kCGEventFlagMaskControl | kCGEventFlagMaskShift | kCGEventFlagMaskSecondaryFn;

extern bool pg_space_window(uint64_t id, AXUIElementRef *ax, CGRect *frame);
extern uint64_t pg_drag_source_at(double x, double y);
extern void pg_space_finished(bool ok, const char *message);

static bool loadAPI(void) {
    static bool tried;
    if (!tried) {
        tried = true;
        void *sl = dlopen("/System/Library/PrivateFrameworks/SkyLight.framework/SkyLight", RTLD_LAZY | RTLD_LOCAL);
        if (sl) {
            connection = (ConnectionFn)dlsym(sl, "SLSMainConnectionID");
            displaySpaces = (DisplaysFn)dlsym(sl, "SLSCopyManagedDisplaySpaces");
            membership = (MembershipFn)dlsym(sl, "SLSCopySpacesForWindows");
            moveDirect = (MoveFn)dlsym(sl, "SLSMoveWindowsToManagedSpace");
            Class cls = NSClassFromString(@"SLSBridgedMoveWindowsToManagedSpaceOperation");
            if ([cls instancesRespondToSelector:@selector(initWithWindows:spaceID:)]) {
                bridgedMoveClass = cls;
                submitBridgedMove = pg_image_symbol(
                    "/System/Library/PrivateFrameworks/SkyLight.framework/Versions/A/SkyLight",
                    "__ZL54SLSPerformAsynchronousBridgedWindowManagementOperationP47SLSAsynchronousBridgedWindowManagementOperation");
            }
            windowID = (AXWindowIDFn)dlsym(RTLD_DEFAULT, "_AXUIElementGetWindow");
        }
    }
    return connection && displaySpaces && membership && windowID;
}

static NSDictionary *mainDisplay(void) {
    NSArray *all = CFBridgingRelease(displaySpaces(connection()));
    CFUUIDRef uuid = CGDisplayCreateUUIDFromDisplayID(CGMainDisplayID());
    NSString *identifier = uuid ? CFBridgingRelease(CFUUIDCreateString(NULL, uuid)) : nil;
    if (uuid) CFRelease(uuid);
    for (NSDictionary *row in all) {
        NSString *value = row[@"Display Identifier"];
        if ([value isEqualToString:@"Main"] ||
            (value && identifier && [value caseInsensitiveCompare:identifier] == NSOrderedSame)) return row;
    }
    return all.count == 1 ? all.firstObject : nil;
}
static NSNumber *spaceID(NSDictionary *space) { return space[@"ManagedSpaceID"] ?: space[@"id64"]; }
static NSNumber *currentSpace(void) { return spaceID(mainDisplay()[@"Current Space"]); }
static NSArray<NSNumber *> *numberedDesktops(NSDictionary *display) {
    NSMutableArray<NSNumber *> *desktops = [NSMutableArray new];
    for (NSDictionary *row in display[@"Spaces"]) {
        NSNumber *sid = spaceID(row);
        if ([row[@"type"] intValue] == 0 && sid) [desktops addObject:sid];
    }
    return desktops;
}
uint32_t pg_space_desktop_count(uint32_t *current) {
    *current = 0;
    @try {
        if (!loadAPI()) return 0;
        NSDictionary *display = mainDisplay();
        NSArray *desktops = numberedDesktops(display);
        NSNumber *active = spaceID(display[@"Current Space"]);
        NSUInteger index = active ? [desktops indexOfObject:active] : NSNotFound;
        if (index < 9) *current = (uint32_t)index + 1;
        return (uint32_t)MIN(9, desktops.count);
    } @catch (NSException *error) {
        NSLog(@"Murmur could not list desktops: %@",error.name);
        return 0;
    }
}
static bool inSpace(CGWindowID wid, NSNumber *sid) {
    NSArray *ids = CFBridgingRelease(membership(connection(), 7, (__bridge CFArrayRef)@[@(wid)]));
    return [ids containsObject:sid];
}

typedef struct { CGKeyCode key; CGEventFlags flags; } SpaceKey;
static bool unsignedPreference(id value, uint64_t *result) {
    if ([value isKindOfClass:NSNumber.class]) value = [value stringValue];
    if (![value isKindOfClass:NSString.class]) return false;
    const char *text = [value UTF8String];
    if (!text || !*text) return false;
    uint64_t number = 0;
    for (const char *p=text; *p; p++) {
        if (*p < '0' || *p > '9') return false;
        const unsigned digit = *p - '0';
        if (number > (UINT64_MAX - digit) / 10) return false;
        number = number * 10 + digit;
    }
    *result = number;
    return true;
}
static bool shortcutFor(NSUInteger desktop, SpaceKey *key) {
    NSString *app = @"com.apple.symbolichotkeys";
    CFPreferencesAppSynchronize((__bridge CFStringRef)app);
    NSDictionary *prefs = CFBridgingRelease(CFPreferencesCopyAppValue(CFSTR("AppleSymbolicHotKeys"), (__bridge CFStringRef)app));
    if (![prefs isKindOfClass:NSDictionary.class]) return false;
    NSDictionary *entry = prefs[[NSString stringWithFormat:@"%lu", (unsigned long)(117 + desktop)]];
    if (![entry isKindOfClass:NSDictionary.class] || ![entry[@"enabled"] respondsToSelector:@selector(boolValue)] || ![entry[@"enabled"] boolValue]) return false;
    NSDictionary *settings = entry[@"value"];
    if (![settings isKindOfClass:NSDictionary.class]) return false;
    NSArray *params = settings[@"parameters"];
    uint64_t code, flags;
    if (![params isKindOfClass:NSArray.class] || params.count < 3 ||
        !unsignedPreference(params[1], &code) || code >= 128 || !unsignedPreference(params[2], &flags)) return false;
    *key = (SpaceKey){(CGKeyCode)code, flags & modifierMask};
    return key->flags != 0;
}

static bool titlePoint(uint64_t id, AXUIElementRef window, CGRect frame, CGPoint *point) {
    AXUIElementRef system = AXUIElementCreateSystemWide();
    AXUIElementSetMessagingTimeout(system, 0.1);
    bool found = false;
    pid_t owner = 0;
    if (AXUIElementGetPid(window, &owner) != kAXErrorSuccess || !owner) {
        CFRelease(system);
        return false;
    }
    // Tabbed and unified title bars often leave their drag area at one end
    // or in a narrow strip above the tabs, not in the middle of the window.
    const double fractions[] = {0.50, 0.90, 0.65, 0.38, 0.78, 0.20, 0.96};
    const double offsets[] = {12, 5, 18, 24};
    const double deadline = NSProcessInfo.processInfo.systemUptime + 0.45;
    for (size_t j = 0; j < sizeof(offsets)/sizeof(*offsets) && !found; j++)
    for (size_t i = 0; i < sizeof(fractions)/sizeof(*fractions) && !found; i++) {
        CGPoint p = CGPointMake(CGRectGetMinX(frame) + frame.size.width * fractions[i], CGRectGetMinY(frame) + offsets[j]);
        if (NSProcessInfo.processInfo.systemUptime >= deadline) break;
        if (!CGRectContainsPoint(frame,p)) continue;
        AXUIElementRef hit = NULL;
        if (AXUIElementCopyElementAtPosition(system, p.x, p.y, &hit) != kAXErrorSuccess || !hit) continue;
        AXUIElementSetMessagingTimeout(hit, 0.10);
        CFTypeRef role = NULL, parent = NULL;
        pid_t pid = 0;
        AXUIElementGetPid(hit, &pid);
        AXUIElementCopyAttributeValue(hit, kAXRoleAttribute, &role);
        AXUIElementCopyAttributeValue(hit, kAXWindowAttribute, &parent);
        bool passive = role && (CFEqual(role,CFSTR("AXTitleBar")) || CFEqual(role,kAXStaticTextRole) ||
            CFEqual(role,kAXGroupRole) || CFEqual(role,CFSTR("AXLayoutArea")) || CFEqual(role,CFSTR("AXUnknown")) ||
            CFEqual(role,kAXToolbarRole));
        found = pid == owner && (CFEqual(hit,window) || (passive && (!parent || CFEqual(parent,window)))) &&
            pg_drag_source_at(p.x,p.y) == id;
        if (role) CFRelease(role);
        if (parent) CFRelease(parent);
        CFRelease(hit);
        if (found) *point = p;
    }
    CFRelease(system);
    return found;
}

@interface PGSpaceTransfer : NSObject
@property uint64_t id;
@property CGWindowID wid;
@property (strong) NSNumber *origin;
@property (strong) NSNumber *target;
@property SpaceKey originKey;
@property SpaceKey targetKey;
@property CGPoint originPointer;
@property CGPoint dragPoint;
@property CGPoint anchor;
@property CGFloat originalX;
@property CGFloat originalServerX;
@property bool serverXKnown;
@property NSUInteger dragSteps;
@property bool buttonDown;
@property bool pointerSaved;
@property bool moved;
@property bool bridged;
@property unsigned phase;
@property double deadline;
@end
@implementation PGSpaceTransfer
@end
static PGSpaceTransfer *transfer;

static double now(void) { return NSProcessInfo.processInfo.systemUptime; }
static bool mouseEvent(CGEventType type, CGPoint at, int deltaX) {
    CGEventRef e = CGEventCreateMouseEvent(NULL, type, at, kCGMouseButtonLeft);
    if (!e) return false;
    CGEventSetFlags(e, 0);
    CGEventSetIntegerValueField(e, kCGMouseEventClickState, 1);
    CGEventSetIntegerValueField(e, kCGMouseEventDeltaX, deltaX);
    CGEventPost(kCGHIDEventTap, e);
    CFRelease(e);
    return true;
}
static bool pressShortcut(SpaceKey key) {
    CGEventRef down = CGEventCreateKeyboardEvent(NULL,key.key,true);
    CGEventRef up = CGEventCreateKeyboardEvent(NULL,key.key,false);
    if (down && up) {
        CGEventSetFlags(down,key.flags);
        CGEventSetFlags(up,key.flags);
        CGEventPost(kCGHIDEventTap,down);
        CGEventPost(kCGHIDEventTap,up);
    }
    bool ok = down && up;
    if (down) CFRelease(down);
    if (up) CFRelease(up);
    return ok;
}
static void releaseDrag(PGSpaceTransfer *t) {
    if (t.buttonDown) {
        mouseEvent(kCGEventLeftMouseUp,t.dragPoint,0);
        t.buttonDown = false;
    }
}
static void finish(bool ok, NSString *message) {
    if (!transfer) return;
    releaseDrag(transfer);
    if (transfer.pointerSaved) CGWarpMouseCursorPosition(transfer.originPointer);
    transfer = nil;
    pg_space_finished(ok,message.UTF8String);
}
static bool windowServerX(CGWindowID wid, CGFloat *x) {
    NSArray *rows=CFBridgingRelease(CGWindowListCopyWindowInfo(kCGWindowListOptionIncludingWindow,wid));
    for (NSDictionary *row in rows) {
        if ([row[(__bridge NSString *)kCGWindowNumber] unsignedIntValue]!=wid) continue;
        NSDictionary *bounds=row[(__bridge NSString *)kCGWindowBounds];
        CGRect frame;
        if (bounds && CGRectMakeWithDictionaryRepresentation((__bridge CFDictionaryRef)bounds,&frame)) { *x=frame.origin.x; return true; }
    }
    return false;
}
static bool stillOnScreen(CGWindowID wid) {
    NSArray *rows = CFBridgingRelease(CGWindowListCopyWindowInfo(kCGWindowListOptionIncludingWindow,wid));
    for (NSDictionary *row in rows) {
        if ([row[(__bridge NSString *)kCGWindowNumber] unsignedIntValue] == wid) {
            return [row[(__bridge NSString *)kCGWindowIsOnscreen] boolValue];
        }
    }
    return false;
}
static bool movedOnScreen(PGSpaceTransfer *t) {
    CGFloat x;
    if (t.serverXKnown && windowServerX(t.wid,&x) && fabs(x-t.originalServerX)>=2.) return true;
    AXUIElementRef ax=NULL;
    CGRect frame;
    return pg_space_window(t.id,&ax,&frame) && fabs(frame.origin.x-t.originalX)>=2.;
}
static void step(void);
static void later(double seconds) {
    PGSpaceTransfer *scheduled = transfer;
    dispatch_after(dispatch_time(DISPATCH_TIME_NOW,(int64_t)(seconds * NSEC_PER_SEC)),dispatch_get_main_queue(),^{
        if (!scheduled || transfer != scheduled) return;
        @try { step(); }
        @catch (NSException *error) {
            NSLog(@"Murmur desktop send failed: %@: %@",error.name,error.reason);
            if (transfer) {
                releaseDrag(transfer);
                @try { if ([currentSpace() isEqual:transfer.target]) pressShortcut(transfer.originKey); }
                @catch (NSException *ignored) { (void)ignored; }
            }
            finish(false,@"macOS rejected the desktop send; see Murmur’s log for details");
        }
    });
}

static void step(void) {
    PGSpaceTransfer *t = transfer;
    if (!t) return;
    NSNumber *current = currentSpace();
    if (!current || !AXIsProcessTrusted()) { finish(false,@"Lost access while sending window to desktop"); return; }
    switch (t.phase) {
        case 0: // Direct move, without changing the current Space, if permitted.
            if (inSpace(t.wid,t.target) && !inSpace(t.wid,t.origin)) {
                // The tiler reads the on-screen list, which can lag membership.
                // If the user switched Spaces, let the Space-change watcher settle it.
                if ([current isEqual:t.origin] && now() < t.deadline && stillOnScreen(t.wid)) {
                    later(0.025);
                    return;
                }
                finish(true,@"Sent window to desktop without switching");
                return;
            }
            if (now() < t.deadline) { later(t.bridged ? 0.025 : 0.08); return; }
            if (t.bridged) { finish(false,@"macOS did not confirm the direct desktop move"); return; }
            if (!CGPreflightPostEventAccess() && !CGRequestPostEventAccess()) { finish(false,@"macOS refused the direct move; allow Murmur to post input events in Accessibility and retry"); return; }
            t.phase = 1; t.deadline = now() + 1.5;
            break;
        case 1: { // Start only after the user's shortcut modifiers are released.
            if (![current isEqual:t.origin]) { finish(false,@"Desktop changed before the send could start"); return; }
            if (now() >= t.deadline) { finish(false,@"Release the mouse and modifier keys before sending a window"); return; }
            if ((CGEventSourceFlagsState(kCGEventSourceStateCombinedSessionState) & modifierMask) || NSEvent.pressedMouseButtons) break;
            AXUIElementRef ax = NULL;
            CGRect frame;
            CGPoint title;
            if (!pg_space_window(t.id,&ax,&frame) || !titlePoint(t.id,ax,frame,&title)) {
                finish(false,@"Couldn’t find a safe title-bar drag point. Bring the window to the front or move it in Mission Control."); return;
            }
            CGEventRef pointer = CGEventCreate(NULL);
            if (!pointer) { finish(false,@"Could not read pointer position"); return; }
            t.originPointer = CGEventGetLocation(pointer);
            CFRelease(pointer);
            t.dragPoint = title;
            t.anchor = title;
            t.originalX = frame.origin.x;
            CGFloat serverX = 0;
            t.serverXKnown = windowServerX(t.wid,&serverX);
            t.originalServerX = serverX;
            t.pointerSaved = CGWarpMouseCursorPosition(title) == kCGErrorSuccess;
            t.buttonDown = mouseEvent(kCGEventLeftMouseDown,title,0);
            t.pointerSaved = t.pointerSaved || t.buttonDown;
            if (!t.buttonDown) { finish(false,@"Could not start a title-bar drag"); return; }
            t.phase = 2;
            break;
        }
        case 2: {
            CGPoint at = t.dragPoint;
            at.x += 9;
            t.dragPoint = at;
            t.dragSteps = 1;
            if (!mouseEvent(kCGEventLeftMouseDragged,at,9)) { finish(false,@"Could not drag the window"); return; }
            t.phase = 7; t.deadline = now() + 0.85;
            break;
        }
        case 7: {
            if (![current isEqual:t.origin]) { finish(false,@"Desktop changed before the send could start"); return; }
            if (movedOnScreen(t)) {
                if (!pressShortcut(t.targetKey)) { finish(false,@"Could not send the Mission Control shortcut"); return; }
                t.phase = 3; t.deadline = now() + 3.;
            } else if (now() >= t.deadline) { finish(false,@"Could not verify a title-bar drag; no desktop was switched"); return; }
            else if (t.dragSteps < 5) {
                t.dragSteps++;
                CGPoint at=CGPointMake(t.anchor.x + 9*t.dragSteps,t.anchor.y);
                if (!mouseEvent(kCGEventLeftMouseDragged,at,9)) { finish(false,@"Could not drag the window"); return; }
                t.dragPoint=at;
            }
            break;
        }
        case 3:
            if ([current isEqual:t.target]) { t.phase = 4; later(0.34); return; }
            if (![current isEqual:t.origin] || now() >= t.deadline) {
                finish(false,@"The Mission Control shortcut did not reach the requested desktop"); return;
            }
            break;
        case 4:
            releaseDrag(t);
            if (![current isEqual:t.target]) { finish(false,@"Desktop changed during the transfer"); return; }
            t.phase = 5; t.deadline = now() + 1.2;
            break;
        case 5:
            t.moved = inSpace(t.wid,t.target) && !inSpace(t.wid,t.origin);
            if (!t.moved && now() < t.deadline) break;
            if (![current isEqual:t.target] || !pressShortcut(t.originKey)) {
                finish(false,@"Could not restore the original desktop"); return;
            }
            t.phase = 6; t.deadline = now() + 3.;
            break;
        case 6:
            if ([current isEqual:t.origin]) {
                finish(t.moved,t.moved ? @"Sent window and returned to the original desktop" : @"Returned to the original desktop, but macOS did not move the window");
                return;
            }
            if (now() >= t.deadline) { finish(false,@"The original desktop did not reopen automatically"); return; }
            break;
    }
    later(0.08);
}

void pg_space_cancel(void) {
    if (!transfer) return;
    releaseDrag(transfer);
    if ((transfer.phase >= 3 && transfer.phase <= 6) && [currentSpace() isEqual:transfer.target]) pressShortcut(transfer.originKey);
    finish(false,@"Desktop send was cancelled");
}

// Return an immediate error, or NULL when a verified attempt has been queued.
static const char *start(uint64_t window, uint32_t desktop, uint32_t display) {
    if (transfer) return "Another desktop send is in progress";
    if (!loadAPI()) return "Native desktop detection is not available on this macOS build";
    if (display != CGMainDisplayID()) return "Experimental desktop sending requires the window to be on the main display";
    NSDictionary *displayRow = mainDisplay();
    NSArray<NSNumber *> *desktops = numberedDesktops(displayRow);
    if (!desktop || desktop > 9 || desktop > desktops.count) return "That desktop does not exist on the main display (supported range: 1–9)";
    NSNumber *origin = spaceID(displayRow[@"Current Space"]);
    NSUInteger originIndex = origin ? [desktops indexOfObject:origin] : NSNotFound;
    if (originIndex == NSNotFound || originIndex >= 9) return "The current Space must be a numbered desktop (1–9)";
    NSNumber *target = desktops[desktop-1];
    if ([origin isEqual:target]) return "The window is already on that desktop";
    AXUIElementRef ax = NULL;
    CGWindowID wid = 0;
    CGRect frame;
    if (!pg_space_window(window,&ax,&frame) || windowID(ax,&wid) != kAXErrorSuccess || !wid || !inSpace(wid,origin)) {
        return "Could not verify the window is on the current main-display desktop";
    }
    if (inSpace(wid,target)) return "The window is already assigned to that desktop";
    PGSpaceTransfer *t = [PGSpaceTransfer new];
    t.id = window; t.wid = wid; t.origin = origin; t.target = target;
    if (submitBridgedMove) {
        id operation = [[bridgedMoveClass alloc] initWithWindows:@[@((int32_t)wid)] spaceID:target.unsignedLongLongValue];
        if (!operation) return "Could not create the direct desktop move";
        // Submission is asynchronous. Window membership, not the return value,
        // tells us whether WindowServer actually performed the move.
        submitBridgedMove((__bridge void *)operation);
        t.bridged = true;
        t.deadline = now() + 1.0;
        transfer = t;
        later(0.025);
        return NULL;
    }
    SpaceKey originKey, targetKey;
    if (!shortcutFor(originIndex+1,&originKey) || !shortcutFor(desktop,&targetKey)) return "Enable Switch to Desktop shortcuts for both desktops in System Settings → Keyboard → Keyboard Shortcuts → Mission Control";
    t.originKey = originKey; t.targetKey = targetKey;
    t.deadline = now() + 0.25;
    transfer = t;
    if (moveDirect) {
        @try { moveDirect(connection(),(__bridge CFArrayRef)@[@(wid)],target.unsignedLongLongValue); }
        @catch (NSException *error) { NSLog(@"Murmur direct desktop move rejected: %@: %@",error.name,error.reason); }
    }
    later(0.08);
    return NULL;
}

const char *pg_space_start(uint64_t id, uint32_t desktop, uint32_t display) {
    @try { return start(id,desktop,display); }
    @catch (NSException *error) {
        NSLog(@"Murmur desktop preflight failed: %@: %@",error.name,error.reason);
        return "macOS rejected the desktop preflight; see Murmur’s log for details";
    }
}
