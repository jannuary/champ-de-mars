# Champ de Mars

A simple Wayland compositor built on [Smithay](https://github.com/Smithay/smithay). Windows tile themselves into a mosaic, as in [MosaicWM](https://github.com/CleoMenezesJr/MosaicWM), and every monitor has its own workspaces.

## Run it

Build it with `cargo build --release`, then pick a mode. Without a flag it uses a window when started inside another desktop, and a session otherwise.

In a window, inside your current desktop:

```sh
target/release/champ-de-mars --window -- gnome-calculator
```

Anything after `--` is started once the compositor is ready. Add `--monitors 2` after `--window` to split the window into two monitors side by side, and `--scale 1.5` to show everything at that scale, as on a HiDPI display.

As a session, from the login screen:

```sh
sudo install -Dm755 target/release/champ-de-mars /usr/local/bin/champ-de-mars
sudo install -Dm644 champ-de-mars.desktop /usr/share/wayland-sessions/champ-de-mars.desktop
sudo install -Dm644 champ-de-mars-session.target /usr/lib/systemd/user/champ-de-mars-session.target
install -Dm644 panel/app.champdemars.capture.desktop ~/.local/share/applications/app.champdemars.capture.desktop
```

Then log out and pick **Champ de Mars** on the login screen. The session starts empty, so press Super+Return to open a terminal.

Starting it with `--session` from a text console fails if that console's virtual terminal is run by `kmscon`, the Fedora 45 default, because `kmscon` keeps hold of the display.

## Keys

`Mod` is Super in a session and Alt in a window, so that the desktop around the window doesn't take the keys first. GNOME does take Ctrl+Alt+arrows for itself, so the swap keys only reach a nested window if you've unbound them there.

Custom shortcuts come from GNOME's Settings, under Keyboard, View and Customize Shortcuts, Custom Shortcuts. Those using Super, with or without Shift, plus one key work here, with Super meaning `Mod`. The keys in the table win if a shortcut uses the same one. They're read once at startup.

| Key | Action |
| --- | --- |
| Mod+Return | Open a terminal (`$TERMINAL`, or Ptyxis) |
| Your own | Run a command, from GNOME's custom shortcuts (see below) |
| Mod+N | Focus the next window on the monitor under the pointer |
| Mod+Q | Close the focused window |
| Mod+Page Up, Mod+Page Down | Switch workspace on the monitor under the pointer |
| Mod+scroll | Switch workspace on the monitor under the pointer |
| Mod+left drag | Move the window under the pointer, from anywhere inside it |
| Mod+right drag | Resize the window under the pointer from its nearest corner or edge, or move the divider of a tiled window |
| Mod+Home, Mod+End | Switch to the first or last workspace on the monitor under the pointer |
| Mod+Shift+Page Up, Mod+Shift+Page Down | Move the focused window one workspace over and follow it |
| Mod+Shift+Home, Mod+Shift+End | Move the focused window to the first or last workspace and follow it |
| Mod+Shift+Left, Mod+Shift+Right | Move the focused window to the next monitor |
| Mod+Left, Mod+Right | Tile the focused window to that half of the monitor, or to a quarter if a window is already there, or back to the mosaic if it's on that side already |
| Mod+Up, Mod+Down | Maximize the focused window on a workspace of its own, or restore it. In a quarter, move it to the other quarter on its side |
| Super+Alt+arrows | Swap the focused window with its neighbour (Ctrl+Alt+arrows in a window) |
| Mod+Shift+S | Freeze the screen and open the capture controls. Choose Screenshot to select a region and copy it to the clipboard, or Record to select a region and record it. Stop recording by clicking the yellow indicator in the top panel |
| Mod+Shift+Space | Switch to the next keyboard layout |
| Mod+L | Lock the screen (see below) |
| Mod+O, or a quick Super tap | Open or close the overview, where every workspace shows as a scaled copy of its layout. Pushing the pointer into a monitor's top-left corner or against its bottom edge does the same |
| Mod+A | Open or close the app grid. Escape goes back from it to the overview |
| Mod+Shift+E | Quit |
| Mod+Escape | Take the shortcuts back from a focused app that has inhibited them, such as a virtual machine. Focusing it again inhibits them again |
| Ctrl+Alt+F1 to F12 | Switch virtual terminal (session only) |
| Volume, mute, microphone mute, play, pause, stop, next and previous keys | Change the volume in 5% steps up to 100%, and control the media player. Brightness keys step the brightness by 5% when `brightnessctl` is installed. They use `wpctl` and `playerctl` |

The keyboard layout comes from `/etc/X11/xorg.conf.d/00-keyboard.conf`, the file `localectl` writes. `XKB_DEFAULT_LAYOUT` and the other `XKB_DEFAULT_*` variables override it.

## Workspaces

Workspaces work like GNOME's dynamic ones, except each monitor has its own list. There's always an empty workspace at the end, and an empty workspace is removed once you leave it. New windows open on the monitor under the pointer.

While dragging a window, scroll (with or without Mod) or press Mod+Page Up, Mod+Page Down, Mod+Home or Mod+End to take it to another workspace.

## Mosaic

Opening a window packs it into a centred mosaic at its natural size. When the windows no longer fit they shrink together, down to their minimum sizes, and grow back when there's room again.

When even that isn't enough, the window you used longest ago becomes a miniature: a live thumbnail, at most 256 pixels on its longest side, that keeps its place in the mosaic, with the app's icon in its centre. More windows become miniatures, oldest first, until everything fits, but the one you used last always stays a full window. Click a miniature, or focus it with Mod+N, to bring it back; the window you used longest ago then takes its turn as a miniature. Miniatures grow back into windows on their own once there's room again. A window that still can't fit, even with the others as miniatures, overflows to the next workspace, and you follow it.

- Drag a window by its header bar, or anywhere with Mod held, to preview its place in the mosaic as the other windows move and resize into their new layout. Drop it to keep that layout, or drag it to the left or right screen edge to tile it to that half.
- Dialogs, such as file pickers, float over the window that opened them instead of joining the mosaic. Drag or resize them freely. Clicking a modal dialog's parent leaves the keyboard on the dialog.
- Resize a window by its edges or with Mod+right drag. The whole mosaic moves and resizes continuously while you drag, including the window being resized. Releasing the button keeps the layout already on screen. Dragging past a window's minimum size stretches a rubber band instead: the contents stretch to fill it, and the further you drag, the more it resists. On release the window springs back.
- Resizing a tiled window moves the divider next to it, and whatever shares the divider follows as you drag. The divider stops when a neighbour reaches its minimum size, and goes back to the middle once nothing is tiled there.
- Once a side holds a window, dropping on the top or bottom third of that edge splits the side into quarters. The window already there takes the other quarter. Dropping in the middle third takes the whole half and sends the windows there back to the mosaic.
- A quarter is split evenly unless a window needs more height, in which case the split moves to give it room. If both windows need more than the side has, the split doesn't happen.
- When one of two quarters leaves, the other grows back to the whole half.
- Maximizing or going fullscreen moves a window to a workspace of its own, and restoring it brings it back to where it was: the mosaic, its half or its quarter.
- Windows have 12 px rounded corners in a squircle shape, the curve x⁴ + y⁴ = r⁴, except while maximized or fullscreen. Miniatures get the same corners scaled down with them.
- A new window scales out of nothing with a gentle spring and fades in over 150 ms, and the whole animation finishes in under 400 ms.
- A closing window shrinks into its place and fades out right away, with no bounce. Once it's gone, the remaining windows glide into the gap.
- A window dropped back into the mosaic springs into its slot with a bounce that grows with how far it was dragged.
- Swapping two windows, and the windows that move aside while you drag one, spring into place with a small bounce.

## GNOME integration

The session is meant to stand in for GNOME. It identifies itself as GNOME and activates `graphical-session.target`, so the desktop portal runs with its GNOME backends and apps follow your GNOME settings, such as the font, window buttons and dark style.

The wallpaper is your GNOME one, zoomed to fill the display. The cursor theme and size come from `XCURSOR_THEME` and `XCURSOR_SIZE`, or else GNOME's settings, and apps started by the compositor get the same values. All of these are read once at startup, so changing them takes effect the next time the compositor starts.

Keyboard, mouse and touchpad settings follow GNOME's and change straight away when you change them in Settings:

| Schema | Keys |
| --- | --- |
| `org.gnome.desktop.peripherals.keyboard` | `repeat`, `delay`, `repeat-interval` |
| `org.gnome.desktop.peripherals.mouse` | `natural-scroll`, `speed`, `accel-profile`, `left-handed`, `middle-click-emulation` |
| `org.gnome.desktop.peripherals.touchpad` | `send-events`, `tap-to-click`, `tap-and-drag`, `natural-scroll`, `two-finger-scrolling-enabled`, `edge-scrolling-enabled`, `disable-while-typing`, `speed`, `click-method`, `left-handed` |

Mouse and touchpad settings apply only in a session; nested in a window, the host compositor handles them. Trackpoints get the mouse settings.

Application activation uses `xdg-activation`. A client needs a real keyboard press or click delivered to it on this seat to authorize another app. Tokens expire after five seconds, work once, and stop working when you move keyboard focus or the session locks. A launcher that closes itself after starting an app still gets that app focused. An optional target app ID must match. Activation may arrive before the target window maps; it is checked again when that window becomes visible. Compositor launches receive `XDG_ACTIVATION_TOKEN` and `DESKTOP_STARTUP_ID`; X11 startup IDs are supported too. New windows from unrelated apps stay in the background without authorization, including when they need another workspace. External window-management actions also require recent input delivered to the requesting client.

## Panels and launchers

### The top panel

Layer surfaces whose namespace starts with `champ-de-mars-panel` are panel pieces. They sit above windows and reserve no space, so windows can run under them. `panel/main.js` (GJS with the Astal libraries) makes one piece on the left and one on the right of each monitor, showing the clock, and on the right the Wi-Fi or wired icon, the battery and the clock.

- Windowed: each piece has no background of its own. Its icons and text are white or black, chosen from the brightness of the backdrop under it, sampled about twice a second.
- Maximized: the monitor gets a full-width black bar 32 pixels high, the pieces are white on it, and the maximized window starts below it.

Workspaces are published with the `ext-workspace` protocol. `champ-de-mars-workspaces` (built with the compositor) reads them and prints one line per monitor, and `champ-de-mars-workspaces activate OUTPUT INDEX` switches to a workspace. The left piece shows a dot per workspace of its monitor. The right piece shows the keyboard layout, Bluetooth, network, speaker, battery, notification count and clock. Scroll over it to change the volume. Hover over or click it to open quick settings and notifications; move away or click outside to close them. Wired and Wi-Fi controls appear for available devices and offer connection menus. The menu also includes volume, Bluetooth, power profile, appearance and media controls; brightness appears when `brightnessctl` is installed.

The Astal libraries need to be built into `~/.local` (or set `ASTAL_PREFIX`). The menu uses `wpctl`, `nmcli`, `bluetoothctl`, `rfkill` and `playerctl` for its controls. Album artwork comes from the media player, or from local audio files when `ffmpeg` is available. The panel provides the desktop notification service when no other notification daemon owns it; notifications are kept until dismissed or the panel exits. Start the panel with `panel/run.sh`.

Panels, docks, wallpaper tools, launchers and notification popups that use the wlr layer-shell protocol work, such as Waybar, swaybg, fuzzel and mako. A panel's reserved space is taken off the monitor, so the mosaic, halves, quarters and maximized windows stay clear of it, while fullscreen windows still cover the whole monitor and hide the panels on the top layer. A launcher that asks for the keyboard gets it while it's open, and focus goes back to the window when it closes. Start additional panels and launchers from a terminal, or have systemd start them with `graphical-session.target`.

## Lock screen

Mod+L, `loginctl lock-session`, going idle and suspending all lock the session with `swaylock`, which needs to be installed. It asks for your login password and reads `~/.config/swaylock/config`. Any other locker using the `ext-session-lock` protocol works if you start it yourself. If `swaylock` can't be started, the session doesn't lock and the log says so, because nothing could unlock it.

While locked:

- Every monitor shows only the locker, on black. Windows, panels and notifications aren't drawn, and clients aren't told they're locked until a blank frame is on every display.
- Only the locker gets input. Shortcuts do nothing except Mod+Shift+Space, so you can switch to the layout your password is in, Ctrl+Alt+F1 to F12, and the volume and media keys.
- `grim` and other screen capture clients get a failure.
- If the locker crashes, the session stays locked and a new locker starts within a couple of seconds. Only the client holding the lock can unlock. If no locker can run at all, switch to a text console and log in there to end the session.

Idle follows GNOME's settings and picks up changes straight away:

| Setting | Effect |
| --- | --- |
| `org.gnome.desktop.session idle-delay` | Seconds without input before the screen goes black and, in a session, the displays power off, also while locked. 0 means never. |
| `org.gnome.desktop.screensaver lock-enabled` | Whether going idle or suspending locks. |
| `org.gnome.desktop.screensaver lock-delay` | Seconds between the screen going black and locking. Input in between cancels the lock. |
| `org.gnome.desktop.lockdown disable-lock-screen` | Stops all locking. |
| `org.gnome.settings-daemon.plugins.power sleep-inactive-ac-type`, `sleep-inactive-ac-timeout` | On mains power, `suspend` or `hibernate` after that many seconds without input. Other types do nothing. Session only. |
| `org.gnome.settings-daemon.plugins.power sleep-inactive-battery-type`, `sleep-inactive-battery-timeout` | The same while a battery is discharging. |

An app that uses the Wayland `idle-inhibit` protocol, such as a video player, keeps the session awake while its window is on a shown workspace. So does an app that asks `org.freedesktop.ScreenSaver` to inhibit over D-Bus, until it asks to stop or quits; that needs `gjs`. Suspending waits for the screen to go black, using a logind delay inhibitor.

## Sandboxed apps

Flatpak connects apps through the `security-context` protocol. Apps connected that way can't see screen capture, layer shell, session lock, workspaces, display arrangement, foreign window management, window lists, `input-method`, `virtual-keyboard`, `virtual-pointer`, `ext-data-control` or `security-context` itself, so a sandboxed app can't read the screen, draw over everything, take the lock, read or inject keystrokes, move the pointer or watch the clipboard.

## X11 apps

X11 apps run through Xwayland, which starts with the compositor, so `Xwayland` needs to be installed (on Fedora it's `xorg-x11-server-Xwayland`). Apps started by the compositor get `DISPLAY` set, and a session also passes it to apps that systemd and D-Bus start. Without Xwayland the compositor still runs Wayland apps and logs that X11 apps won't.

X11 windows join the mosaic, tiling and workspaces like any other. Menus, tooltips and other popups stay where the app puts them. Copy and paste work both ways between X11 and Wayland apps. That relies on a patched copy of Smithay in `vendor/`; [vendor/README.md](vendor/README.md) says why.

## Crashes and logs

The compositor writes its log to `~/.local/state/champ-de-mars/session.log`, or `window.log` when it runs in a window, as well as to standard error. The log of the run before is kept next to it as `session.previous.log`. Set `RUST_LOG=debug` for more detail.

If the compositor crashes, the log gets the reason, with a backtrace when it was a panic, and the compositor starts again in the same login session. A compositor that freezes is treated the same: when it hasn't responded for 10 seconds it is aborted, which leaves a core dump for `coredumpctl`, and started again. Apps lose their windows when the compositor goes, so it then reopens the apps that were open; unsaved work in them is lost unless the app restores it itself. The apps come back on the current workspace rather than where they were, once each, and only if their app ID names a `.desktop` file. A compositor that crashes within 30 seconds of starting isn't started again, so a crash at startup returns to the login screen.

To run the compositor without the process that restarts it, for a debugger that would otherwise look like a freeze, pass `--open-apps-file` with a path for its list of open apps.

## Limitations

- A session only uses displays on the primary GPU. Displays can be plugged in and out while it runs; windows on an unplugged display move to another one. They're arranged as GNOME saved them in `~/.config/monitors.xml`, with the mode, position, scale and rotation from there, matched by connector name. Without a saved arrangement for those displays, they go left to right in connector-name order at their preferred modes and scale 1. GNOME's Settings can change the arrangement while this session runs, and keeping the change saves it to `monitors.xml`. Its primary display choice and Night Light switch do nothing. An arrangement chosen with a `wlr-output-management` tool isn't saved: it lasts until the compositor exits or a display is plugged in or out.
- Touchscreens, drawing tablets, night light, direct scanout, the hardware cursor plane, variable refresh rate, explicit sync and headset leasing were written without hardware to try them on. The session test's virtual display has no gamma table, no variable refresh and no accelerated clients, so it only shows that the rest of the session still works with them in place.
- Retiling is instant except when swapping mosaic windows, opening or closing one, or dropping one back, when the other windows glide.
- From MosaicWM, there are no per-workspace toggles yet.
- Only a click brings a miniature back, not resting the pointer on it. Miniatures don't shrink below 256 pixels to make more room.
- Windows can't be minimized, on purpose.
- X11 windows get no title bar from the compositor, so an app that expects the window manager to draw one has none, and can only be moved and resized with Mod and the mouse, or the keyboard.
- Screenshots and recordings use wlr-screencopy and shared memory. Recordings require `wf-recorder` and `ffmpeg`, and are saved in `Videos/Screencasts` without audio. Hardware H.264 encoding is used when VA-API supports it, with OpenH264 as a software fallback.
- On a scaled display, X11 apps are drawn at scale 1 and stretched, so they look blurry.
- Apps can hold off idling with `idle-inhibit` or by asking `org.freedesktop.ScreenSaver` over D-Bus, as Chromium and Electron apps do. Requests to `org.gnome.SessionManager` aren't heard.
- An input method's candidate popup can't be clicked, and it isn't moved to stay on screen, so near the bottom of a monitor it can run off the edge. Pick candidates with the keyboard.
- In a window, the desktop around it only reports where the pointer is, not how far it moved, so a locked pointer reports that movement but can't keep the desktop's own cursor still.
- Wallpapers in JPEG, PNG or WebP are decoded directly. Other formats, such as the JPEG XL default on Fedora, are decoded through glycin, which needs `gjs`. GNOME's `.xml` slideshows leave a plain background.
- The wallpaper is always zoomed, whatever GNOME's picture options say.

## Checklist

What a desktop Wayland compositor is usually expected to do, and how far this one is.

### Core protocols

- [x] `wl_compositor`, subsurfaces, `wl_shm` and `linux-dmabuf`
- [x] `xdg-shell` windows and popups
- [x] `xdg-output`
- [x] `viewporter` and `fractional-scale`
- [x] `cursor-shape`
- [x] `wlr-foreign-toplevel-management`, for docks to list, activate and close windows
- [x] `xdg-foreign`, so portal dialogs attach to their app, and `xdg-dialog` for modal dialogs
- [x] `xdg-decoration`. There are no server-side title bars, so apps that ask for one are told to draw their own
- [x] `xdg-activation`, with single-use user-input tokens and focus-stealing prevention
- [x] `wp_presentation` (`presentation-time`), with monotonic feedback from DRM page flips and conservative submission feedback in a nested window
- [x] `single-pixel-buffer`, `alpha-modifier`, `content-type`
- [x] `linux-drm-syncobj` explicit sync, offered only on the NVIDIA driver, which needs it
- [x] `fifo` and `commit-timing`. Commits held by them are let through once per frame, also for windows that aren't shown
- [x] Variable refresh rate, switched on while a display shows a fullscreen window and the display supports it
- [ ] `tearing-control`. Smithay 0.7 can't flip a display without waiting for its refresh
- [x] `xdg-toplevel-icon`, shown in the overview, and `xdg-system-bell`, which plays the theme's bell sound with `canberra-gtk-play`

### Displays

- [x] Several displays, and plugging them in and out while running
- [x] Arrangement, mode, scale and rotation from GNOME's `monitors.xml`
- [x] Fractional scaling with sharp text and cursors
- [x] Damage tracking, so only changed parts are redrawn
- [x] Changing the arrangement while running, through `wlr-output-management`: mode, position, scale, rotation and turning displays off, with tools such as `wlr-randr`, `kanshi` and `wdisplays`
- [x] Changing the arrangement in GNOME's Settings, saved to `monitors.xml` when the change is kept
- [x] Night light, through `wlr-gamma-control` in a session, for tools such as `wlsunset` and `gammastep`. GNOME's own night light setting isn't followed
- [x] Powering displays off when idle, in a session, and back on with the first key press or pointer movement
- [x] Direct scanout of fullscreen windows, and the cursor on its own hardware plane
- [ ] Displays on a second GPU. The renderer is tied to one GPU throughout
- [ ] HDR and `color-management`. Smithay 0.7 has neither the protocol nor a colour pipeline
- [x] `drm-lease`, for VR headsets. A headset isn't used as a display; it's offered to VR apps while it's plugged in

### Input

- [x] Keyboard, mouse and touchpad scrolling
- [x] Keyboard layout from the system settings, with Mod+Shift+Space to switch
- [x] Key repeat from GNOME's settings
- [x] Volume, media and brightness keys, and volume control by scrolling the panel
- [x] Mouse and touchpad settings from GNOME's settings: tap to click, natural scrolling, pointer speed and more
- [x] Touchpad gestures. A three-finger swipe left or right slides to the next or previous workspace, up opens the overview and then the app grid, and down goes back the same way. The workspaces, the overview and the grid move with the fingers by how far they travel, however fast; on lifting them, a quick flick goes one step on in its direction, otherwise the nearest step wins. Other swipes, pinches and holds go to apps through `pointer-gestures`
- [x] Touchscreens, mapped to the built-in panel, or the first display without one
- [x] Drawing tablets, through `tablet`, with pressure, tilt, distance, rotation, slider and wheel. The tablet maps to the same display as a touchscreen
- [x] `pointer-constraints` and `relative-pointer`, so games and 3D tools can lock or confine the pointer. A constraint only takes effect while the app has the keyboard and the pointer is over it, and ends when focus moves, the overview opens or the session locks
- [x] `keyboard-shortcuts-inhibit`, for virtual machines and remote desktops. While a focused app has inhibited the shortcuts, only Ctrl+Alt+F1 to F12, the media keys and Mod+Escape still work. Mod+Escape gives the shortcuts back until focus moves
- [x] `text-input` and `input-method`, for typing Chinese, Japanese, Korean and emoji pickers, with the candidate popup drawn under the text cursor
- [x] `virtual-keyboard`, which input methods such as fcitx5 use to pass keys through
- [x] `virtual-pointer`, for remote control and automation tools outside a sandbox

### Clipboard

- [x] Copy and paste, including between X11 and Wayland apps
- [x] Drag and drop between Wayland apps
- Middle-click paste (`primary-selection`) is left out on purpose, so pressing the middle button never pastes by accident.
- [x] Clipboard managers (`ext-data-control`), for apps outside a sandbox

### Windows and shell

- [x] Mosaic tiling, halves, quarters, maximized and fullscreen
- [x] Live mosaic rearrangement while moving and resizing windows
- [x] Workspaces, published with `ext-workspace`
- [x] Overview, with hot corners and quick Super taps; holding and releasing Super leaves it unchanged
- [x] An app grid, opened from the library tile at the end of the dash or with Mod+A. The workspaces shrink into a strip at the top and the apps fill paged rows below, swiped or scrolled through, in the order and folders GNOME keeps in `org.gnome.shell app-picker-layout` and `org.gnome.desktop.app-folders`, with apps missing from that layout added at the end by name. Clicking an app starts it or goes to its window; clicking a folder opens its apps over the grid. There's no search yet, and the grid can't be rearranged
- [x] Closing windows from the overview with the button that shows on the top right corner of the window under the pointer
- [x] Dragging windows between workspaces in the overview: picking one up zooms the workspaces out until they all fit in a row, the one under the pointer is highlighted, and dropping the window there moves it, including onto the empty workspace at the end. A workspace holding a maximized or fullscreen window refuses it, and the window goes back
- [x] A dash along the bottom of the overview, with GNOME's favourite apps (`org.gnome.shell favorite-apps`) followed by the other running apps. Clicking a running app goes to its window; clicking any other starts it. It's part of the panel, so it needs `gjs` and Astal. Favourites can't be rearranged or pinned from it
- [x] Open, close and swap animations
- [x] `wlr-layer-shell` panels, launchers and notifications
- [x] X11 apps through Xwayland
- Minimizing windows is left out on purpose.
- [x] Window listing and activation for external docks and switchers through `wlr-foreign-toplevel-management`
- [x] `ext-foreign-toplevel-list`, for apps outside a sandbox

### Session

- [x] Running as a logind session on the DRM backend, with VT switching
- [x] Nested in a window for testing
- [x] Lock screen with `ext-session-lock`
- [x] Idle blanking and locking from GNOME's settings, and `idle-inhibit`
- [x] `security-context`, so Flatpak apps can't capture the screen or take the lock
- [x] `ext-idle-notify`, for `swayidle` and similar tools. Apps that inhibit idle hold it back
- [x] Following GNOME's automatic suspend settings, in a session
- [x] A log file, and starting again after a crash with the apps that were open
- [ ] Putting reopened apps back on the workspaces they were on

### Screen capture

- [x] Screenshots and recordings through `wlr-screencopy`
- [x] `ext-image-copy-capture`, for whole displays and single windows, into shared memory. The cursor can be painted into a display's frames but not captured on its own
- [x] Screen sharing through the desktop portal, for browsers and video calls

## Test

`tests/nested_e2e.py` is the quick one. It runs `--window --monitors 2` inside a private headless GNOME Shell, with its own D-Bus, home and runtime directory so it leaves your desktop alone, and uses real apps to go through workspaces, dragging, resizing, screenshots and locking on both monitors. It needs Pillow, `grim`, `wf-recorder`, `ffmpeg`, `swaylock`, `gnome-calculator` and `gnome-text-editor`.

```sh
cargo build --release
python3 tests/nested_e2e.py
```

Use `python3 tests/nested_e2e.py --live-layout` to check moving and resizing while the mouse button stays held, and that releasing it keeps the layout already shown.

`python3 tests/nested_e2e.py --activation` checks real-client activation, forged and missing serials, token replay, expiry, focus changes, activation before mapping, and a real text-editor launch.

`python3 tests/nested_e2e.py --surface-protocols` checks single-pixel buffers, alpha multipliers, fifo barriers and timed commits with a real shared-memory window.

`python3 tests/nested_e2e.py --window-protocols` checks the window list, the system bell, capturing a single window with `grim -T` and an app-drawn window icon in the overview.

`python3 tests/nested_e2e.py --virtual-pointer` clicks a window with a virtual pointer.

`python3 tests/nested_e2e.py --crash-recovery` aborts the compositor and checks that it comes back with the apps that were open and that the log tells why.

`python3 tests/nested_e2e.py --popup-grab` kills an app while its menu is open, moves the pointer and checks that the compositor still works.

`python3 tests/nested_e2e.py --app-grid` opens the app grid from the dash's library tile, opens a folder, goes back with Escape, opens the grid again with Mod+A and starts an app from it.

`python3 tests/nested_e2e.py --overview-windows` checks that each window in the overview shows its own app's icon, closes a window with the close button that shows on hover, and drags the other one onto the empty workspace.

`python3 tests/nested_e2e.py --hidpi` runs at scale 2 and checks that overview icons sit in the middle of their thumbnails, that the frozen screen behind the capture controls is drawn at its real size, and that a saved screenshot holds the whole selected region.

`python3 tests/nested_e2e.py --dash` opens the overview, goes to a running app's workspace from the dash and starts a favourite from it.

Presentation feedback can be exercised with `python3 tests/nested_e2e.py --presentation`. It displays a real shared-memory Wayland window, checks the feedback timestamp and flags, and checks that an undisplayed surface receives a discard event.

Screenshots and logs end up in `target/nested-e2e`. It unlocks by sending `swaylock` the signal it has for that. To go through your real password too, including one failed attempt, set `CHAMP_DE_MARS_E2E_PASSWORD_FILE` to a file holding it.

`tests/session_e2e.py` is slower and covers the DRM session backend. It boots the installed OS read-only in an offline QEMU VM, starts the compositor in a real logind session, and uses real apps with injected keyboard and mouse input. It swipes with three fingers on a virtual touchpad made with uinput (`tests/virtual_touchpad.py`, which needs python-evdev), both quick swipes and fingers resting partway. It aborts the compositor and checks that the session comes back with its apps. It also changes the display's scale and mode with `tests/output_arrangement_client.py`, sets the scale back the way GNOME's Settings does with `tests/gnome_display_settings_client.js`, and ends by leaving the session idle until the display powers off, waking it with a key, and waiting for the automatic suspend request. It needs QEMU with KVM, a kernel readable in `/boot`, `gnome-calculator`, `gnome-text-editor` and python-evdev.

```sh
cargo build --release
python3 tests/session_e2e.py
```

Screenshots and the guest log end up in `target/e2e`.

## Acknowledgments

The mosaic follows the design of [MosaicWM](https://github.com/CleoMenezesJr/MosaicWM) by Cleo Menezes Jr., which is GPL-2.0-or-later.

## License

GNU General Public License v3.0 or later. See [LICENSE](LICENSE).
