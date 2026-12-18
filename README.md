# Champ de Mars

A Wayland compositor built on [Smithay](https://github.com/Smithay/smithay). Windows tile into a mosaic, as in [MosaicWM](https://github.com/CleoMenezesJr/MosaicWM), and each monitor has its own workspaces.

## Run it

Build with `cargo build --release`. Instant Replay links FFmpeg, so the build needs its development files and `clang` (on Fedora: `libavcodec-free-devel`, `libavformat-free-devel`, `libswscale-free-devel` and `clang`). Without a flag it runs in a window inside another desktop, and as a session otherwise.

X11 apps need [`xwayland-satellite`](https://github.com/Supreeeme/xwayland-satellite) 0.8 or newer on `PATH`, which runs `Xwayland` itself (`xorg-x11-server-Xwayland` on Fedora). Without it only Wayland apps run, and the log says so.

In a window:

```sh
target/release/champ-de-mars --window -- gnome-calculator
```

Commands after `--` start once the compositor is ready. `--monitors 2` splits the window into two side-by-side monitors; `--scale 1.5` renders at that scale, as on a HiDPI display.

As a session:

```sh
sudo install -Dm755 target/release/champ-de-mars /usr/local/bin/champ-de-mars
sudo install -Dm644 champ-de-mars.desktop /usr/share/wayland-sessions/champ-de-mars.desktop
sudo install -Dm644 champ-de-mars-session.target /usr/lib/systemd/user/champ-de-mars-session.target
install -Dm644 panel/app.champdemars.capture.desktop ~/.local/share/applications/app.champdemars.capture.desktop
```

Log out and pick **Champ de Mars** on the login screen. The session starts empty; open a terminal or launcher with one of the custom shortcuts described under [Keys](#keys).

`--session` fails from a text console run by `kmscon` (the Fedora 45 default), because `kmscon` holds the display.

## Keys

`Mod` is Super in a session and Alt in a window, so the surrounding desktop doesn't take the keys. GNOME keeps Ctrl+Alt+arrows, so the swap keys only reach a nested window if you unbind them there.

GNOME's custom shortcuts (Settings › Keyboard › View and Customize Shortcuts › Custom Shortcuts) work if they're Super, optionally with Shift, plus one key; Super means `Mod`. The keys below win on conflict. Shortcuts are read at startup.

| Key | Action |
| --- | --- |
| Your own | Run a command from GNOME's custom shortcuts |
| Mod+N | Focus the next window on the monitor under the pointer |
| Alt+Tab, Super+Tab | Hold, and Tab through windows on the focused window's workspace: they spring down small like in the overview, the last four by recent use on their own and the rest grouped by app. Shift+Tab goes back, Down opens the group under the outline and Up closes it, arrows and scroll do the same. Releasing the modifier springs back to the outlined window, Escape cancels. One tap switches to the previous window. In a window Super is Alt, so both spellings are the same key there |
| Mod+Q | Close the focused window |
| Mod+Page Up/Down, Mod+scroll | Switch workspace on the monitor under the pointer |
| Mod+Home/End | Switch to its first or last workspace |
| Mod+left drag | Move the window under the pointer |
| Mod+right drag | Resize it from the nearest corner or edge, or move a tiled window's divider |
| Mod+Shift+Page Up/Down | Move the focused window one workspace over and follow it |
| Mod+Shift+Home/End | Move it to the first or last workspace and follow it |
| Mod+Shift+Left/Right | Move it to the next monitor |
| Mod+Left/Right | Tile it to that half, or a quarter if the half is taken, or back to the mosaic if it's already there |
| Mod+Up/Down | Maximize it on its own workspace, or restore it. In a quarter, move to the other quarter |
| Super+Alt+arrows | Swap it with its neighbour (Ctrl+Alt+arrows in a window) |
| Mod+Shift+S | Freeze the screen and open the [capture toolbar](#screenshots-and-recordings) |
| Mod+Shift+B | Turn [Instant Replay](#instant-replay) on or off |
| Mod+Shift+R | Save the last minute of Instant Replay as a clip |
| Mod+Shift+Space | Next keyboard layout |
| Mod+L | Lock the screen |
| Mod+O, a quick Super tap | Toggle the overview. So does pushing the pointer into a top-left corner, or slamming it quickly against a bottom edge |
| Mod+A | Toggle the app grid. Escape closes an open folder, then goes back to the overview |
| Mod+Shift+E | Quit |
| Mod+Escape | Take shortcuts back from an app inhibiting them, such as a VM, until it's focused again |
| Ctrl+Alt+F1–F12 | Switch virtual terminal (session only) |
| Media keys | Volume in 5% steps up to 100% (`wpctl`), player control (`playerctl`), brightness in 5% steps (`brightnessctl`, if installed) |

The keyboard layout comes from `/etc/X11/xorg.conf.d/00-keyboard.conf` (written by `localectl`), overridden by `XKB_DEFAULT_*`.

## Workspaces

Like GNOME's dynamic workspaces, but per monitor: there's always an empty one at the end, and empty ones are removed when you leave them. New windows open on the monitor under the pointer.

While dragging a window, scroll or press Mod+Page Up/Down/Home/End to carry it to another workspace.

## Mosaic

New windows pack into a centred mosaic at their natural size. When they don't fit, they shrink together to their minimum sizes, and grow back when there's room.

Past that, the least recently used window becomes a miniature: a live thumbnail of at most 256 px with the app icon in its centre, keeping its place. More follow, oldest first, but the last-used window always stays full. Click a miniature or focus it with Mod+N to restore it, and the next-oldest takes its turn. Miniatures restore themselves when there's room. A window that still can't fit overflows to the next workspace, and you follow it.

- Drag a window by its header bar, or anywhere with Mod, to preview its place while the others rearrange live. Drop to keep the layout, or drag to a side edge to tile it to that half.
- Dialogs float over their parent instead of joining the mosaic. Clicking a modal dialog's parent keeps the keyboard on the dialog.
- Resizing by edges or Mod+right drag rearranges the whole mosaic live. Dragging past a minimum size stretches a resisting rubber band that springs back on release.
- Resizing a tiled window moves its divider, and windows sharing it follow. The divider stops at a neighbour's minimum size, and recentres once that side is empty.
- With a side occupied, dropping on the top or bottom third of its edge splits it into quarters; the middle third takes the whole half and returns its windows to the mosaic.
- Quarters split evenly unless a window needs more height. If both need more than the side has, the split doesn't happen. When one quarter leaves, the other takes the half.
- Maximizing or fullscreen moves a window to its own workspace; restoring returns it to its mosaic slot, half or quarter.
- Windows have 12 px squircle corners (x⁴ + y⁴ = r⁴), except maximized or fullscreen.
- Opening scales a window in with a gentle spring and a 150 ms fade, under 400 ms in all. Closing shrinks it to four fifths and fades it out over 150 ms, easing out, while the rest glide into the gap. Dropped, swapped and displaced windows spring into place, dropped ones bouncing more the further they were dragged.

## GNOME integration

The session stands in for GNOME: it identifies as GNOME and activates `graphical-session.target`, so the portal uses its GNOME backends and apps follow your GNOME font, window buttons and dark style. It answers Mutter's service channel so the GNOME portal backend can open its dialogs on this compositor, and prefers wlroots' backend for screen sharing, which the GNOME backend can only do through Mutter itself.

The wallpaper is your GNOME one, always zoomed. JPEG, PNG and WebP are decoded directly; other formats, such as Fedora's JPEG XL default, go through glycin and need `gjs`. `.xml` slideshows give a plain background. Changing the picture in GNOME Settings, or switching between light and dark style, crossfades to the new one over 500 ms. The cursor theme and size come from `XCURSOR_THEME`/`XCURSOR_SIZE` or GNOME, and are passed to launched apps. These are read at startup.

These follow GNOME live:

| Schema | Keys |
| --- | --- |
| `org.gnome.desktop.background` | `picture-uri`, `picture-uri-dark` |
| `org.gnome.desktop.interface` | `color-scheme`, which picks the dark wallpaper |
| `org.gnome.desktop.peripherals.keyboard` | `repeat`, `delay`, `repeat-interval` |
| `org.gnome.desktop.peripherals.mouse` | `natural-scroll`, `speed`, `accel-profile`, `left-handed`, `middle-click-emulation` |
| `org.gnome.desktop.peripherals.touchpad` | `send-events`, `tap-to-click`, `tap-and-drag`, `natural-scroll`, `two-finger-scrolling-enabled`, `edge-scrolling-enabled`, `disable-while-typing`, `speed`, `click-method`, `left-handed` |

Mouse and touchpad settings apply only in a session; trackpoints use the mouse ones.

### Activation

`xdg-activation` tokens need a real key press or click delivered to the requesting client. They're single-use, expire after 5 seconds, and die on focus change or lock. An optional target app ID must match. Activation is rechecked if the window maps later, and still works after the launcher closes. Compositor launches get `XDG_ACTIVATION_TOKEN` and `DESKTOP_STARTUP_ID`; X11 apps activate through the token, which satellite forwards, not X11 startup IDs. Unauthorized windows open in the background, even on another workspace. External window-management requests need recent input too.

## Panels and launchers

### Top panel

Layer surfaces with a namespace starting `champ-de-mars-panel` sit above windows without reserving space. `panel/main.js` (GJS with Astal) draws a left and right piece per monitor:

- Over windows, the pieces have no background and pick white or black text from the backdrop brightness, sampled about twice a second.
- With a maximized window, the monitor gets a 32 px black bar and the window starts below it.

The left piece shows a dot per workspace in a single button, as in GNOME: the active workspace's dot stretches into a pill (wider the fewer workspaces there are), clicking a dot switches to it, scrolling over the dots switches too, and clicking the rest of the button toggles the overview. The dots are read through `ext-workspace` via `champ-de-mars-workspaces`, which prints one line per monitor and switches with `champ-de-mars-workspaces activate OUTPUT INDEX`. The right piece shows keyboard layout, Bluetooth, network with a VPN icon while a tunnel is up, speaker, battery, notification count and clock; scroll it for volume, hover or click it for quick settings and notifications. Quick settings follow GNOME Shell's layout, widgets and dark style, in GNOME's accent colour: a top row with battery, a screenshot button that opens the [capture toolbar](#screenshots-and-recordings), Settings, lock and a power menu (Suspend, Restart, Power Off, Log Out), then volume, brightness with `brightnessctl`, and toggles for wired, Wi-Fi, Bluetooth, power mode, Night Light, Dark Style, Airplane Mode and [Instant Replay](#instant-replay). The arrow on a toggle opens its menu below it and dims the rest. Media and notifications follow. Every notification is shown while they all fit on screen; otherwise one is shown with a button for the rest, which shrinks the settings to a row of icons and lets the list fill the screen until they fit again.

Build Astal into `~/.local` (or set `ASTAL_PREFIX`) and start the panel with `panel/run.sh`. It uses `wpctl`, `nmcli`, `bluetoothctl`, `rfkill` and `playerctl`, and `ffmpeg` for album art from local files. It serves desktop notifications if no other daemon does, keeping them until dismissed. When a monitor is added or removed, the dash and app grid are rebuilt for the new set, and the panel exits so that its systemd unit (`panel/champ-de-mars-panel.service`) starts it again on every monitor; that restart forgets kept notifications.

### Other clients

wlr-layer-shell clients such as Waybar, swaybg, fuzzel and mako work. Reserved space is kept clear of tiled and maximized windows; fullscreen covers top-layer panels. Launchers get the keyboard while open and return it on close. Start them from a terminal or with `graphical-session.target`.

## Lock screen

Mod+L, `loginctl lock-session`, idling and suspending lock with `swaylock` (reading your login password and `~/.config/swaylock/config`). Any other `ext-session-lock` locker works if you start it. Without `swaylock`, the session doesn't lock and logs why, since nothing could unlock it.

While locked:

- Monitors show only the locker on black, and clients aren't told they're locked until every display shows a blank frame.
- Only the locker gets input. Only Mod+Shift+Space, Ctrl+Alt+F1–F12 and media keys work.
- Screen capture fails.
- A crashed locker is restarted within a couple of seconds with the session still locked. If none can run, log in on a text console to end the session.

Idle follows GNOME live:

| Setting | Effect |
| --- | --- |
| `org.gnome.desktop.session idle-delay` | Seconds idle before blanking and, in a session, powering displays off. 0 is never |
| `org.gnome.desktop.screensaver lock-enabled` | Whether idling or suspending locks |
| `org.gnome.desktop.screensaver lock-delay` | Seconds between blanking and locking; input cancels |
| `org.gnome.desktop.lockdown disable-lock-screen` | Disables locking |
| `org.gnome.settings-daemon.plugins.power sleep-inactive-ac-type`, `-timeout` | `suspend` or `hibernate` after that long idle on mains. Session only |
| `org.gnome.settings-daemon.plugins.power sleep-inactive-battery-type`, `-timeout` | The same on battery |

`idle-inhibit` holds off idle while the app's window is on a shown workspace, as does `org.freedesktop.ScreenSaver` inhibition over D-Bus (needs `gjs`). `org.gnome.SessionManager` requests are ignored. Suspend waits for the screen to blank via a logind delay inhibitor.

## Screenshots and recordings

Mod+Shift+S, the screenshot button in quick settings, or a `screenshot` line written to the [requests pipe](#instant-replay) freezes the screen and opens a toolbar at the bottom (needs `gjs` and Astal, like the panel).

| Control | Effect |
| --- | --- |
| Selection, Screen, Window (S, C, W) | What is captured: the dashed area, the display the toolbar is on, or the window you click, which gets a blue frame. Drag anywhere to draw a new area, drag inside it to move it, or drag a corner to resize it. The area is kept for next time |
| Round button (Return or Space) | Takes the screenshot, or starts the recording when it is red |
| Camera and video buttons (V) | Switch between screenshot and recording |
| The three small icons | Show how the settings stand; click them to open the settings |
| Close button (Escape) | Leaves without capturing |

The settings:

| Setting | Effect |
| --- | --- |
| Show Pointer | Screenshots include the pointer, and the frozen screen shows where it was. Recordings always include it |
| Audio Output, Microphone | Recordings get desktop audio, the microphone, or both, each as its own track. [Instant Replay](#instant-replay) has its own, in quick settings |
| Save to Disk | Screenshots go to `Pictures/Screenshots`. When off, they are only copied to the clipboard |
| Video Format | Recordings are MP4 (H.264 and AAC) or WEBM (VP9 and Opus) |

A screenshot is always copied to the clipboard (`wl-copy`). Its thumbnail then shows in the bottom-right corner for a few seconds: click it to open the picture, or Open Folder to show it in the file manager.

Recordings need `wf-recorder`, `ffmpeg` and, for sound, `pw-record`; they go to `Videos/Screencasts`. Stop one with the yellow indicator in the panel.

The toolbar's own choices are kept in `~/.config/champ-de-mars/capture.json`.

## Instant Replay

Mod+Shift+B or the Instant Replay toggle in quick settings starts keeping the last minute of one display, with desktop audio, in memory. Mod+Shift+R writes it to `Videos/Replays` as an MP4 (H.264 video, AAC audio) and keeps buffering. Nothing touches the disk until then. Notifications say when it turns on or off and where a clip went. Lines written to the requests pipe `$XDG_RUNTIME_DIR/champ-de-mars-$WAYLAND_DISPLAY.requests` work too: `replay on` or `replay off`, `replay-length` and a number of seconds, and `audio` or `microphone` followed by `on` or `off`. `champ-de-mars-$WAYLAND_DISPLAY.replay-buffer` beside it says how they stand, one `setting value` line each, starting with `replay on` or `replay off`.

- It records GNOME's primary display, and starts again, empty, if that display changes size or goes away.
- Once on, it comes back on with the next session until you turn it off. If recording fails, it turns itself off and the log says why.
- A clip starts on a keyframe, and there is one every 2 seconds, so a clip can be up to 2 seconds longer than the buffer.
- An unchanged screen is recorded once a second. A locked or blanked screen is recorded as black.
- The video encoder is the first of `h264_vaapi`, `h264_nvenc`, `libx264` and `libopenh264` that opens, at a constant bitrate. The log names the one in use. `h264_vaapi` takes each frame as a dmabuf and converts it on the GPU; the others read frames back to the CPU.
- Audio comes from `pw-record` (`pipewire-utils`): desktop audio as the first track and, if enabled, the microphone as the second. Most players play only the first.
- An executable `~/.config/champ-de-mars/replay-saved` is run with each saved clip's path.
- The arrow on its toggle opens its settings: Desktop Audio, Microphone, and whether to keep 30 seconds, 1 minute or 5 minutes. Changing one while Instant Replay is on empties it.

These are read when the buffer starts. The settings chosen in quick settings win over them:

| Variable | Effect |
| --- | --- |
| `CHAMP_DE_MARS_REPLAY_SECONDS` | Length kept. 60 by default |
| `CHAMP_DE_MARS_REPLAY_FPS` | Most frames recorded per second. 60 by default |
| `CHAMP_DE_MARS_REPLAY_KBITS` | Video bitrate in kbit/s. By default it follows the display size and frame rate: about 8000 for 1920×1080 at 60, between 4000 and 40000 |
| `CHAMP_DE_MARS_REPLAY_ENCODER` | Use only this encoder, one of the four above |
| `CHAMP_DE_MARS_REPLAY_AUDIO=0` | Leave desktop audio out |
| `CHAMP_DE_MARS_REPLAY_MICROPHONE=1` | Record the microphone too. Off by default |
| `CHAMP_DE_MARS_VAAPI_DEVICE` | Render node for VA-API, such as `/dev/dri/renderD129` |

Memory use is the bitrate times the length: about 60 MB for a minute at 8000 kbit/s.

## Sandboxed apps

Apps connected through `security-context`, as Flatpak does, can't see screen capture, layer shell, session lock, workspaces, display arrangement, foreign toplevel management, window lists, `input-method`, `virtual-keyboard`, `virtual-pointer`, `ext-data-control` or `security-context`. X11 apps aren't connected through `security-context`: they talk to `xwayland-satellite`, which isn't sandboxed, so those restrictions don't apply to them.

## X11 apps

The compositor opens an X11 socket at startup and runs `xwayland-satellite` against it. Launched apps get `DISPLAY`, and a session passes it to systemd and D-Bus too. Without satellite only Wayland apps run, and the log says so. Set `CHAMP_DE_MARS_XWAYLAND_SATELLITE` to use a satellite binary outside `PATH`.

X11 windows tile like any other, and their menus open as normal popups. Satellite draws a title bar for each one, handles their clipboard both ways and picks their scale from Xsettings, so they stay sharp on scaled displays.

## Crashes and logs

The log goes to stderr and `~/.local/state/champ-de-mars/session.log` (`window.log` in a window), with the previous run's kept as `session.previous.log`. `RUST_LOG=debug` adds detail.

A panic is logged with a backtrace and the compositor rebuilds its backend in place, keeping the apps that were open; so does `SIGABRT` sent from outside. If panics or aborts keep coming, or an abort comes from inside the compositor, it ends and is started again. After a crash, or a freeze of 10 seconds after which the supervisor sends `SIGABRT` once more to end it with a core dump for `coredumpctl`, the compositor restarts in the same login session and reopens the apps that were open, if their app ID names a `.desktop` file. They come back on the current workspace, and unsaved work is lost unless the app restores it. A crash within 30 seconds of starting returns to the login screen instead.

To rebuild the display backend, renderer, input and settings without closing anything, send `SIGUSR1` with `pkill -USR1 -x champ-de-mars`, or `SIGABRT` sent from outside with `pkill -ABRT -x champ-de-mars`. The compositor keeps its process and Wayland clients, so apps keep their windows and unsaved work; the process that otherwise starts the compositor after a crash ignores both signals. If the rebuild fails, the compositor aborts and comes back as it does after a crash, reopening the apps that were open.

To run without the restarting process, for a debugger, pass `--open-apps-file` with a path for the list of open apps.

## Limitations

- Only displays on the primary GPU are used. Hotplug works, moving windows off unplugged displays. Arrangement, mode, scale and rotation come from GNOME's `~/.config/monitors.xml` by connector name, otherwise displays go left to right in connector order at preferred mode and scale 1. GNOME's primary display and Night Light settings do nothing. `wlr-output-management` changes aren't saved and last until exit or hotplug.
- Touchscreens, tablets, gamma control, direct scanout, the hardware cursor plane, VRR, explicit sync and DRM leasing weren't tried on hardware. The session test only shows the rest still works with them in place.
- No per-workspace toggles from MosaicWM yet.
- The Alt+Tab switcher only lists windows on the focused window's workspace, not other workspaces or monitors.
- Miniatures restore on click only, not hover, and don't shrink below 256 px.
- X11 windows get a title bar drawn by xwayland-satellite, which doesn't match GNOME's, and satellite picks the smallest monitor's scale when monitors differ. Apps that place windows at screen coordinates, such as Steam's notifications, won't land where they expect. If satellite exits, the compositor keeps running but X11 apps won't start until the session is restarted.
- MP4 recordings use VA-API H.264 when available, otherwise OpenH264. A recording's sound and picture are lined up by when they arrive, so they can be a fraction of a second apart.
- The capture toolbar's Screen mode captures the display the toolbar is on, not one you pick. Window mode highlights windows where they are instead of laying them out as thumbnails, and captures what the screen shows there, including anything overlapping the window. There is no Edit button, as there is no editor.
- With `h264_vaapi` Instant Replay renders each frame into a dmabuf and converts it on the GPU, with no readback. `h264_nvenc` and the software encoders still read every frame back and convert it on the CPU. The VA-API path has run on an AMD RX 460. VA-API uses the render node in `CHAMP_DE_MARS_VAAPI_DEVICE`, `/dev/dri/renderD128` by default, for both the buffers and the encoder. Clips aren't re-encoded to a constant frame rate or a size limit.
- Input method candidate popups can't be clicked and aren't kept on screen.
- In a window, a locked pointer reports motion but can't hold the host's cursor still, since the host only reports positions.

## Checklist

### Core protocols

- [x] `wl_compositor`, subsurfaces, `wl_shm`, `linux-dmabuf`
- [x] `xdg-shell`, `xdg-output`
- [x] `viewporter`, `fractional-scale`, `cursor-shape`
- [x] `wlr-foreign-toplevel-management`, for docks
- [x] `xdg-foreign` for portal dialogs, `xdg-dialog` for modal ones
- [x] `xdg-decoration`, always telling apps to draw their own
- [x] `xdg-activation`, with single-use input tokens and focus-stealing prevention
- [x] `presentation-time`, from DRM page flips, or conservatively in a window
- [x] `single-pixel-buffer`, `alpha-modifier`, `content-type`
- [x] `linux-drm-syncobj`, offered only on NVIDIA
- [x] `fifo` and `commit-timing`, released once per frame even for hidden windows
- [x] VRR while a capable display shows a fullscreen window
- [ ] `tearing-control`: Smithay 0.7 can't flip without waiting for vblank
- [x] `xdg-toplevel-icon` (shown in the overview), `xdg-system-bell` (via `canberra-gtk-play`)

### Displays

- [x] Several displays, with hotplug
- [x] Arrangement from `monitors.xml`, and from GNOME's Settings, saved when kept
- [x] Fractional scaling with sharp text and cursors
- [x] Damage tracking
- [x] `wlr-output-management`, for `wlr-randr`, `kanshi` and `wdisplays`
- [x] `wlr-gamma-control` in a session, for `wlsunset` and `gammastep`
- [x] Powering displays off when idle, and on with input
- [x] Direct scanout of fullscreen windows, hardware cursor plane
- [ ] A second GPU: the renderer is tied to one
- [ ] HDR and `color-management`: Smithay 0.7 has neither
- [x] `drm-lease`, offering headsets to VR apps instead of using them as displays

### Input

- [x] Keyboard, mouse, touchpad, with GNOME's settings
- [x] System keyboard layout, Mod+Shift+Space to switch
- [x] Media and brightness keys, panel scroll for volume
- [x] Three-finger swipes: left/right for workspaces, up for the overview then the app grid, down back. They track finger travel; on lift a flick goes one step, otherwise the nearest step wins. Other gestures go to apps through `pointer-gestures`
- [x] Touchscreens, mapped to the built-in panel or the first display without one
- [x] `tablet`, with pressure, tilt, distance, rotation, slider and wheel, mapped like touchscreens
- [x] `pointer-constraints` and `relative-pointer`, active only while the app has keyboard and pointer, ending on focus change, overview or lock
- [x] `keyboard-shortcuts-inhibit`, leaving only VT switching, media keys and Mod+Escape
- [x] `text-input` and `input-method`, with the candidate popup under the cursor
- [x] `virtual-keyboard` (for fcitx5 and similar), `virtual-pointer`

### Clipboard

- [x] Copy and paste, including across X11 and Wayland
- [x] Drag and drop between Wayland apps
- [x] `ext-data-control`, for clipboard managers
- Middle-click paste (`primary-selection`) is left out on purpose, to avoid accidental pastes.

### Windows and shell

- [x] Mosaic, halves, quarters, maximized and fullscreen, rearranged live while moving and resizing
- [x] Workspaces over `ext-workspace`
- [x] Overview, with hot corners and quick Super taps; holding and releasing Super does nothing
- [x] Alt+Tab/Super+Tab switcher that scales the real windows down with the overview spring instead of drawing a second overlay: the last four windows by recent use are exposed on their own, the rest are grouped by app behind their most recent window and open with Down
- [x] App grid, from the dash's library tile or Mod+A. Workspaces shrink to a top strip over pages laid out as in GNOME Shell: its grid shapes, icon sizes, spacing, page dots and arrows, and folder dialogs. Scroll, swipe, or click a dot or arrow to turn pages. Apps are ordered and foldered as in `org.gnome.shell app-picker-layout` and `org.gnome.desktop.app-folders`, with unlisted apps appended by name and favourites left to the dash. No search or rearranging yet
- [x] Closing windows in the overview with a hover button
- [x] Dragging windows between workspaces in the overview, which zoom out into one row and highlight the target. Workspaces with a maximized or fullscreen window refuse drops
- [x] A dash with `org.gnome.shell favorite-apps` and other running apps, part of the panel (needs `gjs` and Astal). It can't be rearranged
- [x] Open, close and swap animations
- [x] `wlr-layer-shell`
- [x] Xwayland, through `xwayland-satellite`
- [x] `ext-foreign-toplevel-list`
- Minimizing is left out on purpose.

### Session

- [x] logind session on DRM, with VT switching
- [x] Nested in a window
- [x] `ext-session-lock`
- [x] Idle blanking, locking and suspend from GNOME's settings, `idle-inhibit`
- [x] `security-context`
- [x] `ext-idle-notify`, for `swayidle`, held back by inhibitors
- [x] Log file, and restart after a crash with the apps that were open
- [x] Rebuilding the backend in place with `SIGUSR1`, keeping the apps
- [ ] Reopening apps on their old workspaces

### Screen capture

- [x] `wlr-screencopy`
- [x] `ext-image-copy-capture` for displays and single windows into shared memory. The cursor can be painted in, but not captured alone
- [x] Screen sharing through the portal
- [x] Instant Replay of the last minute, saved as MP4 on a key press
- [x] Instant Replay without reading frames back from the GPU, with VA-API
- [ ] The same for NVENC
- [x] Capture toolbar with area, display and window modes, for screenshots and recordings with sound
- [x] Instant Replay settings in quick settings
- [x] Instant Replay toggle in quick settings

## Test

`tests/nested_e2e.py` runs `--window --monitors 2` inside a private headless GNOME Shell, with its own D-Bus, home and runtime directory, and drives real apps through workspaces, dragging, resizing, screenshots and locking. It needs Pillow, `grim`, `wf-recorder`, `ffmpeg`, `swaylock`, `gnome-calculator` and `gnome-text-editor`.

```sh
cargo build --release
python3 tests/nested_e2e.py
```

| Flag | Checks |
| --- | --- |
| `--live-layout` | Moving and resizing with the button held, and that release keeps the shown layout |
| `--activation` | Real activation, forged and missing serials, token replay, expiry, focus changes, activation before mapping, a real launch |
| `--surface-protocols` | Single-pixel buffers, alpha multipliers, fifo barriers and timed commits |
| `--window-protocols` | Window list, system bell, `grim -T` window capture, app icons in the overview |
| `--virtual-pointer` | Clicking a window with a virtual pointer |
| `--pointer-jiggle` | Shaking the pointer enlarges the cursor and it shrinks back afterwards |
| `--crash-recovery` | Restart with the open apps, and the logged reason |
| `--popup-grab` | Killing an app with its menu open leaves the compositor working |
| `--replay-toggle` | The quick settings toggle turning Instant Replay on, following the shortcut turning it off, and its menu turning the microphone on |
| `--quick-settings` | Notifications beside the full settings while they fit, the collapse once they don't and the return when they fit again, a toggle menu dimming the rest, the screenshot button closing quick settings before the screen freezes |
| `--app-grid` | Opening the grid from the dash and Mod+A, turning pages by scrolling, a folder, Escape, launching |
| `--overview-windows` | Per-window icons, the close button, dragging to the empty workspace |
| `--alt-tab` | Alt+Tab scaling windows down with the overview spring, the outline following Tab, releasing to switch, Escape cancelling, and windows past the fourth grouped by app |
| `--hidpi` | At scale 2: centred overview icons, a correctly sized frozen screen, full screenshot regions |
| `--dash` | Going to a running app and launching a favourite from the dash |
| `--wallpaper` | Changing the GNOME picture live, without a restart, fading through other colours |
| `--presentation` | Feedback timestamps and flags, and discard for undisplayed surfaces |

Output goes to `target/nested-e2e`. It unlocks by signalling `swaylock`; set `CHAMP_DE_MARS_E2E_PASSWORD_FILE` to a file with your password to test real unlocking, including one failed attempt.

`tests/session_e2e.py` boots the installed OS read-only in an offline QEMU VM and runs a real logind session with real apps and injected input. It swipes a uinput touchpad (`tests/virtual_touchpad.py`), quickly and with resting fingers, aborts the compositor and checks recovery, changes scale and mode with `tests/output_arrangement_client.py`, restores scale as GNOME's Settings does with `tests/gnome_display_settings_client.js`, then idles until the display powers off, wakes it with a key, and waits for the suspend request. It needs QEMU with KVM, a readable kernel in `/boot`, `gnome-calculator`, `gnome-text-editor` and python-evdev.

```sh
cargo build --release
python3 tests/session_e2e.py
```

Output goes to `target/e2e`.

## Acknowledgments

Instant Replay follows the design of [GPU Screen Recorder](https://git.dec05eba.com/gpu-screen-recorder/about/) by dec05eba (GPL-3.0-only): encode once, keep the packets in memory, write them out on demand. No code was copied.

The mosaic follows the design of [MosaicWM](https://github.com/CleoMenezesJr/MosaicWM) by Cleo Menezes Jr. (GPL-2.0-or-later).

## License

GPL-3.0-or-later. See [LICENSE](LICENSE).
