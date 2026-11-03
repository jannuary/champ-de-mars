# Champ de Mars

A simple Wayland compositor built on [Smithay](https://github.com/Smithay/smithay). Windows tile themselves into a mosaic, as in [MosaicWM](https://github.com/CleoMenezesJr/MosaicWM), and every monitor has its own workspaces.

## Run it

Build it with `cargo build --release`, then pick a mode. Without a flag it uses a window when started inside another desktop, and a session otherwise.

In a window, inside your current desktop:

```sh
target/release/champ-de-mars --window -- gnome-calculator
```

Anything after `--` is started once the compositor is ready. Add `--monitors 2` after `--window` to split the window into two monitors side by side.

As a session, from the login screen:

```sh
sudo install -Dm755 target/release/champ-de-mars /usr/local/bin/champ-de-mars
sudo install -Dm644 champ-de-mars.desktop /usr/share/wayland-sessions/champ-de-mars.desktop
sudo install -Dm644 champ-de-mars-session.target /usr/lib/systemd/user/champ-de-mars-session.target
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
| Mod+Shift+S | Select a region with the left mouse button, save it to `~/Pictures/Screenshots` and copy it to the clipboard; Escape cancels |
| Mod+Shift+Space | Switch to the next keyboard layout |
| Mod+Shift+E | Quit |
| Ctrl+Alt+F1 to F12 | Switch virtual terminal (session only) |

The keyboard layout comes from `/etc/X11/xorg.conf.d/00-keyboard.conf`, the file `localectl` writes. `XKB_DEFAULT_LAYOUT` and the other `XKB_DEFAULT_*` variables override it.

## Workspaces

Workspaces work like GNOME's dynamic ones, except each monitor has its own list. There's always an empty workspace at the end, and an empty workspace is removed once you leave it. New windows open on the monitor under the pointer.

While dragging a window, scroll (with or without Mod) or press Mod+Page Up, Mod+Page Down, Mod+Home or Mod+End to take it to another workspace.

## Mosaic

Opening a window packs it into a centred mosaic at its natural size. When the windows no longer fit they shrink together, down to their minimum sizes, and grow back when there's room again.

When even that isn't enough, the window you used longest ago becomes a miniature: a live thumbnail, at most 256 pixels on its longest side, that keeps its place in the mosaic. More windows become miniatures, oldest first, until everything fits, but the one you used last always stays a full window. Click a miniature, or focus it with Mod+N, to bring it back; the window you used longest ago then takes its turn as a miniature. Miniatures grow back into windows on their own once there's room again. A window that still can't fit, even with the others as miniatures, overflows to the next workspace, and you follow it.

- Drag a window by its header bar, or anywhere with Mod held, to preview its place in the mosaic as the other windows move aside. Drop it to swap places, or drag it to the left or right screen edge to tile it to that half.
- Dialogs, such as file pickers, float over the window that opened them instead of joining the mosaic. Drag or resize them freely. Clicking a modal dialog's parent leaves the keyboard on the dialog.
- Resize a window by its edges or with Mod+right drag. It keeps the new size in the mosaic, which rearranges itself as you resize.
- Resizing a tiled window moves the divider next to it, and whatever shares the divider follows as you drag. The divider stops when a neighbour reaches its minimum size, and goes back to the middle once nothing is tiled there.
- Once a side holds a window, dropping on the top or bottom third of that edge splits the side into quarters. The window already there takes the other quarter. Dropping in the middle third takes the whole half and sends the windows there back to the mosaic.
- A quarter is split evenly unless a window needs more height, in which case the split moves to give it room. If both windows need more than the side has, the split doesn't happen.
- When one of two quarters leaves, the other grows back to the whole half.
- Maximizing or going fullscreen moves a window to a workspace of its own, and restoring it brings it back.
- Windows have 12 px rounded corners in a squircle shape, the curve x⁴ + y⁴ = r⁴, except while maximized or fullscreen. Miniatures get the same corners scaled down with them.

## GNOME integration

The session is meant to stand in for GNOME. It identifies itself as GNOME and activates `graphical-session.target`, so the desktop portal runs with its GNOME backends and apps follow your GNOME settings, such as the font, window buttons and dark style.

The wallpaper is your GNOME one, zoomed to fill the display. The cursor theme and size come from `XCURSOR_THEME` and `XCURSOR_SIZE`, or else GNOME's settings, and apps started by the compositor get the same values. All of these are read once at startup, so changing them takes effect the next time the compositor starts.

## Panels and launchers

### The top panel

Layer surfaces whose namespace starts with `champ-de-mars-panel` are panel pieces. They sit above windows and reserve no space, so windows can run under them. `panel/main.js` (GJS with the Astal libraries) makes one piece on the left and one on the right of each monitor, showing the clock, and on the right the Wi-Fi or wired icon, the battery and the clock.

- Windowed: each piece has no background of its own. Its icons and text are white or black, chosen from the brightness of the backdrop under it, sampled about twice a second.
- Maximized: the monitor gets a full-width black bar 32 pixels high, the pieces are white on it, and the maximized window starts below it.

Workspaces are published with the `ext-workspace` protocol. `champ-de-mars-workspaces` (built with the compositor) reads them and prints one line per monitor, and `champ-de-mars-workspaces activate OUTPUT INDEX` switches to a workspace. The left piece shows a dot per workspace of its monitor. The right piece shows the keyboard layout, Bluetooth, network, speaker, battery, notification count and clock. Click it to open quick settings and notifications. The menu includes volume, network, Bluetooth, power profile, appearance and media controls; brightness appears when `brightnessctl` is installed.

The Astal libraries need to be built into `~/.local` (or set `ASTAL_PREFIX`). The menu uses `wpctl`, `nmcli`, `bluetoothctl`, `rfkill` and `playerctl` for its controls. Album artwork comes from the media player, or from local audio files when `ffmpeg` is available. The panel provides the desktop notification service when no other notification daemon owns it; notifications are kept until dismissed or the panel exits. Start the panel with `panel/run.sh`.

Panels, docks, wallpaper tools, launchers and notification popups that use the wlr layer-shell protocol work, such as Waybar, swaybg, fuzzel and mako. A panel's reserved space is taken off the monitor, so the mosaic, halves, quarters and maximized windows stay clear of it, while fullscreen windows still cover the whole monitor and hide the panels on the top layer. A launcher or lock screen that asks for the keyboard gets it while it's open, and focus goes back to the window when it closes. Nothing starts them for you yet; start them from a terminal, or have systemd start them with `graphical-session.target`.

## X11 apps

X11 apps run through Xwayland, which starts with the compositor, so `Xwayland` needs to be installed (on Fedora it's `xorg-x11-server-Xwayland`). Apps started by the compositor get `DISPLAY` set, and a session also passes it to apps that systemd and D-Bus start. Without Xwayland the compositor still runs Wayland apps and logs that X11 apps won't.

X11 windows join the mosaic, tiling and workspaces like any other. Menus, tooltips and other popups stay where the app puts them. Copy and paste work both ways between X11 and Wayland apps. That relies on a patched copy of Smithay in `vendor/`; [vendor/README.md](vendor/README.md) says why.

## Limitations

- A session uses every display connected at startup on the primary GPU, at its preferred mode, left to right in connector-name order. GNOME's monitor arrangement is not read, and displays plugged in later are ignored.
- Retiling is instant except when swapping mosaic windows, and there is no workspace overview.
- From MosaicWM, there are no per-workspace toggles yet.
- Miniatures have no app icon, and only a click brings one back, not resting the pointer on it. They don't shrink below 256 pixels to make more room.
- A quarter that was maximized comes back to the mosaic, not to its quarter.
- Windows can't be minimized.
- X11 windows get no title bar from the compositor, so an app that expects the window manager to draw one has none, and can only be moved and resized with Mod and the mouse, or the keyboard.
- Screenshots work through wlr-screencopy, so `grim` does, but only into shared memory. GNOME's screenshot and screencast portals need Mutter's private interfaces, which aren't here.
- Output scale is always 1.
- Wallpapers can be JPEG, PNG or WebP. Other formats, such as the JPEG XL default on Fedora, and GNOME's `.xml` slideshows leave a plain background.
- The wallpaper is always zoomed, whatever GNOME's picture options say.

## Test

`tests/nested_e2e.py` is the quick one. It runs `--window --monitors 2` inside a private headless GNOME Shell, with its own D-Bus, home and runtime directory so it leaves your desktop alone, and uses real apps to go through workspaces, dragging, resizing and screenshots on both monitors. It needs Pillow, `grim`, `gnome-calculator` and `gnome-text-editor`.

```sh
cargo build --release
python3 tests/nested_e2e.py
```

Screenshots and logs end up in `target/nested-e2e`.

`tests/session_e2e.py` is slower and covers the DRM session backend. It boots the installed OS read-only in an offline QEMU VM, starts the compositor in a real logind session, and uses real apps with injected keyboard and mouse input. It needs QEMU with KVM, a kernel readable in `/boot`, `gnome-calculator` and `gnome-text-editor`.

```sh
cargo build --release
python3 tests/session_e2e.py
```

Screenshots and the guest log end up in `target/e2e`.

## Acknowledgments

The mosaic follows the design of [MosaicWM](https://github.com/CleoMenezesJr/MosaicWM) by Cleo Menezes Jr., which is GPL-2.0-or-later.

## License

GNU General Public License v3.0 or later. See [LICENSE](LICENSE).
