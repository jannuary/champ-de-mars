# Vendored crates

## smithay

Smithay 0.7.0 from crates.io, MIT licensed (see `smithay/LICENSE.txt`), with changes in `smithay/src/xwayland/xwm/mod.rs`, `smithay/src/wayland/session_lock/` and `smithay/src/wayland/xdg_toplevel_icon.rs`, and its compiler warnings silenced at the end of `smithay/Cargo.toml`, as they are for crates.io dependencies.

The `xwm` change only matters when the compositor runs its own X11 window manager. champ-de-mars delegates X11 to xwayland-satellite and doesn't build Smithay's `xwayland` feature, so that change is unused for now.

When an X11 app asked for the clipboard again, 0.7.0 refused its previous request even if that request had already been answered. The app took the refusal as the answer to its new request, so pasting into X11 apps what a Wayland app copied failed. Upstream Smithay only refuses a request that is still being read, and the patch does the same.

Session lock has two fixes. In 0.7.0 a client whose lock request was refused could still send `unlock_and_destroy`: Smithay reported a protocol error, then unlocked the session anyway. It now stops at the error. The outputs that already have a lock surface were also remembered across locks, so a locker started after another one crashed was killed with `duplicate_output`, and a refused client could do the same to the real locker. They are now remembered per lock.

An app that gave its window an icon made of pixels crashed the compositor when it quit. Its buffers are destroyed before its icons, and 0.7.0 answered that with a protocol error for a client that was already gone, which the Wayland library can't post. The patch skips the error once the client is gone.

Remove this copy and the `[patch.crates-io]` entry in `Cargo.toml` once a Smithay release includes these fixes.
