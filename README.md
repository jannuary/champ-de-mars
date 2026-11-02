# Champ de Mars

A simple Wayland compositor built on [Smithay](https://github.com/Smithay/smithay). Every window is maximized.

## Run it

Build it with `cargo build --release`, then pick a mode. Without a flag it uses a window when started inside another desktop, and a session otherwise.

In a window, inside your current desktop:

```sh
target/release/champ-de-mars --window -- gnome-calculator
```

Anything after `--` is started once the compositor is ready.

As a session, from the login screen:

```sh
sudo install -Dm755 target/release/champ-de-mars /usr/local/bin/champ-de-mars
sudo install -Dm644 champ-de-mars.desktop /usr/share/wayland-sessions/champ-de-mars.desktop
sudo install -Dm644 champ-de-mars-session.target /usr/lib/systemd/user/champ-de-mars-session.target
```

Then log out and pick **Champ de Mars** on the login screen. The session starts empty, so press Super+Return to open a terminal.

Starting it with `--session` from a text console fails if that console's virtual terminal is run by `kmscon`, the Fedora 45 default, because `kmscon` keeps hold of the display.

## Keys

`Mod` is Super in a session and Alt in a window, so that the desktop around the window doesn't take the keys first.

| Key | Action |
| --- | --- |
| Mod+Return | Open a terminal (`$TERMINAL`, or Ptyxis) |
| Mod+N | Bring the next window to the top |
| Mod+Q | Close the top window |
| Mod+Shift+E | Quit |
| Ctrl+Alt+F1 to F12 | Switch virtual terminal (session only) |

The keyboard layout comes from `/etc/X11/xorg.conf.d/00-keyboard.conf`, the file `localectl` writes. `XKB_DEFAULT_LAYOUT` and the other `XKB_DEFAULT_*` variables override it.

## GNOME integration

The session is meant to stand in for GNOME. It identifies itself as GNOME and activates `graphical-session.target`, so the desktop portal runs with its GNOME backends and apps follow your GNOME settings, such as the font, window buttons and dark style.

The wallpaper is your GNOME one, zoomed to fill the display. It's read once at startup, so changing it takes effect the next time the compositor starts.

## Limitations

- A session uses one display: the first connected one on the primary GPU. Displays plugged in later are ignored.
- There is no XWayland, so X11-only apps don't run.
- Output scale is always 1.
- Wallpapers can be JPEG, PNG or WebP. Other formats, such as the JPEG XL default on Fedora, and GNOME's `.xml` slideshows leave a plain background.
- The wallpaper is always zoomed, whatever GNOME's picture options say.

## Test

`tests/session_e2e.py` boots the installed OS read-only in an offline QEMU VM, starts the compositor in a real logind session, and uses real apps with injected keyboard and mouse input. It needs QEMU with KVM, a kernel readable in `/boot`, `gnome-calculator` and `gnome-text-editor`.

```sh
cargo build --release
python3 tests/session_e2e.py
```

Screenshots and the guest log end up in `target/e2e`.
