// "Send system keys" on macOS (system_keys/macos.rs): while the stream holds the keyboard, the
// Mac's own shortcuts go to the PC instead of acting on this Mac.
// Compiled with `-fobjc-arc -Wall -Werror -mmacosx-version-min=13.0`.
//
// The menu bar's Command shortcuts (Quit on Command+Q, Close on Command+W, Hide, Minimize) are
// this app's own: SDL puts a key in its queue in -[SDL3Application sendEvent:] before calling
// [super sendEvent:], and a local event monitor runs inside [super sendEvent:], ahead of the
// menu's key equivalents. A monitor that returns nil keeps the press from the menu after the
// stream has it.
//
// The others (Command+Tab, Command+Space, Mission Control, Spaces, the screenshot keys, input
// sources) are WindowServer's global hot keys, which never reach an app while they are on.
// CGSSetGlobalHotKeyOperatingMode turns them off for the whole login session, not one window (SDL's
// Cocoa keyboard grab makes the same call, but only when built with SDL_MAC_NO_SANDBOX), and
// WindowServer turns them back on when this process ends. The call is private, so it is looked up
// at run time; without it they stay on.

#import <AppKit/AppKit.h>
#include <dispatch/dispatch.h>
#include <dlfcn.h>
#include <stdbool.h>
#include <stdint.h>

typedef bool (*nj_menu_keys_held_fn)(void);
static id nj_menu_key_monitor;

// Installs the monitor once, on the main thread: a key press with Command held never reaches the
// menu bar while `held` says the stream holds the keyboard.
void nj_macos_install_menu_key_monitor(nj_menu_keys_held_fn held) {
    if (nj_menu_key_monitor || !held) {
        return;
    }
    nj_menu_key_monitor = [NSEvent addLocalMonitorForEventsMatchingMask:NSEventMaskKeyDown
                                                                handler:^NSEvent *(NSEvent *event) {
        if ((event.modifierFlags & NSEventModifierFlagCommand) != 0 && held()) {
            return nil;
        }
        return event;
    }];
}

typedef int32_t (*nj_cgs_connection_fn)(void);
typedef int32_t (*nj_cgs_set_mode_fn)(int32_t connection, int32_t mode);

// Turns WindowServer's global hot keys on or off for the session, from any thread. Returns 0 when
// done, -1 when this macOS lacks the calls, otherwise WindowServer's CGError.
int32_t nj_macos_set_global_hotkeys(bool on) {
    static nj_cgs_connection_fn connection;
    static nj_cgs_set_mode_fn set_mode;
    static dispatch_once_t once;
    dispatch_once(&once, ^{
        connection = (nj_cgs_connection_fn)dlsym(RTLD_DEFAULT, "_CGSDefaultConnection");
        set_mode = (nj_cgs_set_mode_fn)dlsym(RTLD_DEFAULT, "CGSSetGlobalHotKeyOperatingMode");
    });
    if (!connection || !set_mode) {
        return -1;
    }
    // CGSGlobalHotKeyEnable is 0, CGSGlobalHotKeyDisable 1.
    return set_mode(connection(), on ? 0 : 1);
}
