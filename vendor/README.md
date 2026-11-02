# Vendored crates

## smithay

Smithay 0.7.0 from crates.io, MIT licensed (see `smithay/LICENSE.txt`), with one change in `smithay/src/xwayland/xwm/mod.rs`, and its compiler warnings silenced at the end of `smithay/Cargo.toml`, as they are for crates.io dependencies.

When an X11 app asked for the clipboard again, 0.7.0 refused its previous request even if that request had already been answered. The app took the refusal as the answer to its new request, so pasting into X11 apps what a Wayland app copied failed. Upstream Smithay only refuses a request that is still being read, and the patch does the same.

Remove this copy and the `[patch.crates-io]` entry in `Cargo.toml` once a Smithay release includes the fix.
