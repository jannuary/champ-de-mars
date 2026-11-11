use smithay::{
    delegate_foreign_toplevel_list,
    desktop::Window,
    wayland::foreign_toplevel_list::{
        ForeignToplevelHandle, ForeignToplevelListHandler, ForeignToplevelListState,
    },
};

use crate::{foreign_toplevel::listed_windows, state::Desktop};

pub struct ListedWindow {
    window: Window,
    handle: ForeignToplevelHandle,
}

impl ForeignToplevelListHandler for Desktop {
    fn foreign_toplevel_list_state(&mut self) -> &mut ForeignToplevelListState {
        &mut self.foreign_toplevel_list_state
    }
}

delegate_foreign_toplevel_list!(Desktop);

impl Desktop {
    pub fn window_listed_as(
        &self,
        resource: &smithay::reexports::wayland_protocols::ext::foreign_toplevel_list::v1::server::ext_foreign_toplevel_handle_v1::ExtForeignToplevelHandleV1,
    ) -> Option<Window> {
        let handle = ForeignToplevelHandle::from_resource(resource)?;
        self.listed_windows
            .iter()
            .find(|listed| listed.handle.identifier() == handle.identifier())
            .map(|listed| listed.window.clone())
    }
}

fn tell_about_changed_names(handle: &ForeignToplevelHandle, title: &str, application_id: &str) {
    let title_changed = handle.title() != title;
    let application_id_changed = handle.app_id() != application_id;
    if title_changed {
        handle.send_title(title);
    }
    if application_id_changed {
        handle.send_app_id(application_id);
    }
    if title_changed || application_id_changed {
        handle.send_done();
    }
}

pub fn sync_foreign_toplevel_list(desktop: &mut Desktop) {
    let open_windows = listed_windows(desktop);
    let (still_open, closed): (Vec<_>, Vec<_>) = std::mem::take(&mut desktop.listed_windows)
        .into_iter()
        .partition(|listed| {
            open_windows
                .iter()
                .any(|(window, _, _)| *window == listed.window)
        });
    desktop.listed_windows = still_open;
    for listed in closed {
        desktop
            .foreign_toplevel_list_state
            .remove_toplevel(&listed.handle);
    }

    for (window, title, application_id) in open_windows {
        let already_listed = desktop
            .listed_windows
            .iter()
            .find(|listed| listed.window == window);
        if let Some(listed) = already_listed {
            tell_about_changed_names(&listed.handle, &title, &application_id);
            continue;
        }
        let handle = desktop
            .foreign_toplevel_list_state
            .new_toplevel::<Desktop>(title, application_id);
        desktop.listed_windows.push(ListedWindow { window, handle });
    }
}
