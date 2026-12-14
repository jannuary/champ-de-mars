use std::sync::{Arc, Weak};

use smithay::{
    backend::drm::DrmDeviceFd,
    delegate_drm_syncobj,
    reexports::{
        calloop::RegistrationToken,
        drm::Device as DrmDeviceInformation,
        wayland_server::{Client, Resource, Weak as WeakResource, protocol::wl_surface::WlSurface},
    },
    wayland::{
        compositor::{
            Blocker, BlockerState, BufferAssignment, SurfaceAttributes, add_blocker,
            add_pre_commit_hook, with_states,
        },
        dmabuf::get_dmabuf,
        drm_syncobj::{
            DrmSyncPoint, DrmSyncPointBlocker, DrmSyncobjCachedState, DrmSyncobjHandler,
            DrmSyncobjState, supports_syncobj_eventfd,
        },
    },
};

use crate::state::{Desktop, client_compositor_state};

const DRIVER_THAT_NEEDS_EXPLICIT_SYNC: &str = "nvidia";

// Each active wait uses one process file descriptor. Bound the total even if
// a peer opens several Wayland connections.
const MAX_ACQUIRE_WAITS_PER_CLIENT: usize = 64;
const MAX_ACQUIRE_WAITS: usize = 256;

pub(crate) struct AcquireWait {
    token: RegistrationToken,
    client: Client,
    surface: WeakResource<WlSurface>,
    blocker: Weak<DrmSyncPointBlocker>,
}

struct AcquireBlocker {
    surface: WeakResource<WlSurface>,
    blocker: Arc<DrmSyncPointBlocker>,
}

impl Blocker for AcquireBlocker {
    fn state(&self) -> BlockerState {
        // Smithay skips dead surfaces when applying a transaction. Do not let
        // a dead subsurface's fence stall the transaction's surviving surfaces.
        if !self.surface.is_alive() {
            BlockerState::Released
        } else {
            self.blocker.state()
        }
    }
}

struct RejectedAcquire;

impl Blocker for RejectedAcquire {
    fn state(&self) -> BlockerState {
        BlockerState::Cancelled
    }
}

fn reject_acquire(surface: &WlSurface, message: &str) {
    // Smithay continues processing this commit after the pre-commit hook returns.
    // Prevent it from applying the buffer while the fatal error is being handled.
    add_blocker(surface, RejectedAcquire);
    // wl_display.no_memory is a global error; the server bindings omit wl_display.
    surface.post_error(
        wayland_client::protocol::wl_display::Error::NoMemory,
        message,
    );
}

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
            let Some(client) = surface.client() else {
                return;
            };
            let waits = &desktop.acquire_waits;
            if waits.len() >= MAX_ACQUIRE_WAITS
                || waits.iter().filter(|wait| wait.client == client).count()
                    >= MAX_ACQUIRE_WAITS_PER_CLIENT
            {
                reject_acquire(surface, "too many outstanding DRM acquire waits");
                return;
            }

            let Ok((blocker, drawn)) = acquire_point.generate_blocker() else {
                reject_acquire(surface, "could not create a DRM acquire wait");
                return;
            };
            let blocker = Arc::new(blocker);
            let weak_blocker = Arc::downgrade(&blocker);
            let completed = weak_blocker.clone();
            let waiting_client = client.clone();
            let Ok(token) = desktop
                .loop_handle
                .insert_source(drawn, move |_, _, desktop| {
                    // DrmSyncPointSource removes itself after invoking this callback.
                    desktop
                        .acquire_waits
                        .retain(|wait| !wait.blocker.ptr_eq(&completed));
                    let display_handle = desktop.display_handle.clone();
                    client_compositor_state(&waiting_client)
                        .blocker_cleared(desktop, &display_handle);
                    Ok(())
                })
            else {
                reject_acquire(surface, "could not register a DRM acquire wait");
                return;
            };

            let surface_ref = surface.downgrade();
            desktop.acquire_waits.push(AcquireWait {
                token,
                client,
                surface: surface_ref.clone(),
                blocker: weak_blocker,
            });
            add_blocker(
                surface,
                AcquireBlocker {
                    surface: surface_ref,
                    blocker,
                },
            );
        });
    }

    pub(crate) fn reap_acquire_waits(&mut self) {
        if self.acquire_waits.is_empty() {
            return;
        }
        let display_handle = self.display_handle.clone();
        loop {
            let mut clients_to_wake = Vec::new();
            self.acquire_waits.retain(|wait| {
                let surface_alive = wait.surface.is_alive();
                if surface_alive && wait.blocker.strong_count() != 0 {
                    return true;
                }
                self.loop_handle.remove(wait.token);
                if !surface_alive && !clients_to_wake.contains(&wait.client) {
                    clients_to_wake.push(wait.client.clone());
                }
                false
            });
            if clients_to_wake.is_empty() {
                break;
            }
            // Waking the queue can discard other blockers, so reap again afterward.
            for client in clients_to_wake {
                client_compositor_state(&client).blocker_cleared(self, &display_handle);
            }
        }
    }
}
