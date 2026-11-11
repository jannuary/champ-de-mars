use smithay::{
    backend::drm::DrmDeviceFd,
    delegate_drm_syncobj,
    reexports::{
        drm::Device as DrmDeviceInformation,
        wayland_server::{Resource, protocol::wl_surface::WlSurface},
    },
    wayland::{
        compositor::{
            BufferAssignment, SurfaceAttributes, add_blocker, add_pre_commit_hook, with_states,
        },
        dmabuf::get_dmabuf,
        drm_syncobj::{
            DrmSyncPoint, DrmSyncobjCachedState, DrmSyncobjHandler, DrmSyncobjState,
            supports_syncobj_eventfd,
        },
    },
};

use crate::state::{Desktop, client_compositor_state};

const DRIVER_THAT_NEEDS_EXPLICIT_SYNC: &str = "nvidia";

impl DrmSyncobjHandler for Desktop {
    fn drm_syncobj_state(&mut self) -> Option<&mut DrmSyncobjState> {
        self.explicit_sync_state.as_mut()
    }
}

delegate_drm_syncobj!(Desktop);

fn driver_needs_explicit_sync(drm_device_fd: &DrmDeviceFd) -> bool {
    drm_device_fd.get_driver().is_ok_and(|driver| {
        driver
            .name()
            .to_string_lossy()
            .contains(DRIVER_THAT_NEEDS_EXPLICIT_SYNC)
    })
}

fn point_the_next_buffer_waits_for(surface: &WlSurface) -> Option<DrmSyncPoint> {
    with_states(surface, |states| {
        let commits_a_new_gpu_buffer = matches!(
            states.cached_state.get::<SurfaceAttributes>().pending().buffer.as_ref(),
            Some(BufferAssignment::NewBuffer(buffer)) if get_dmabuf(buffer).is_ok()
        );
        states
            .cached_state
            .get::<DrmSyncobjCachedState>()
            .pending()
            .acquire_point
            .clone()
            .filter(|_| commits_a_new_gpu_buffer)
    })
}

impl Desktop {
    pub fn offer_explicit_sync_if_the_driver_needs_it(&mut self, drm_device_fd: &DrmDeviceFd) {
        if !driver_needs_explicit_sync(drm_device_fd) || !supports_syncobj_eventfd(drm_device_fd) {
            return;
        }
        self.explicit_sync_state = Some(DrmSyncobjState::new::<Desktop>(
            &self.display_handle,
            drm_device_fd.clone(),
        ));
    }

    pub fn hold_commits_until_their_buffers_are_drawn(&self, surface: &WlSurface) {
        if self.explicit_sync_state.is_none() {
            return;
        }
        add_pre_commit_hook::<Desktop, _>(surface, |desktop, _display_handle, surface| {
            let Some(acquire_point) = point_the_next_buffer_waits_for(surface) else {
                return;
            };
            let Ok((blocker, drawn)) = acquire_point.generate_blocker() else {
                return;
            };
            let Some(client) = surface.client() else {
                return;
            };
            let watching = desktop
                .loop_handle
                .insert_source(drawn, move |_, _, desktop| {
                    let display_handle = desktop.display_handle.clone();
                    client_compositor_state(&client).blocker_cleared(desktop, &display_handle);
                    Ok(())
                });
            if watching.is_ok() {
                add_blocker(surface, blocker);
            }
        });
    }
}
