use std::time::Duration;

use smithay::{
    delegate_alpha_modifier, delegate_commit_timing, delegate_content_type, delegate_fifo,
    delegate_single_pixel_buffer,
    desktop::layer_map_for_output,
    input::pointer::CursorImageStatus,
    reexports::wayland_server::{Client, DisplayHandle, Resource, protocol::wl_surface::WlSurface},
    utils::{Clock, Monotonic, Time},
    wayland::{
        alpha_modifier::AlphaModifierState,
        commit_timing::{CommitTimerBarrierStateUserData, CommitTimingManagerState},
        compositor::{SurfaceData, TraversalAction, with_surface_tree_downward},
        content_type::ContentTypeState,
        fifo::{FifoBarrierCachedState, FifoManagerState},
        seat::WaylandFocus,
        single_pixel_buffer::SinglePixelBufferState,
    },
};

use crate::state::{Desktop, client_compositor_state};

pub fn advertise_surface_protocols(display_handle: &DisplayHandle) {
    SinglePixelBufferState::new::<Desktop>(display_handle);
    AlphaModifierState::new::<Desktop>(display_handle);
    ContentTypeState::new::<Desktop>(display_handle);
    FifoManagerState::new::<Desktop>(display_handle);
    CommitTimingManagerState::new::<Desktop>(display_handle);
}

delegate_single_pixel_buffer!(Desktop);
delegate_alpha_modifier!(Desktop);
delegate_content_type!(Desktop);
delegate_fifo!(Desktop);
delegate_commit_timing!(Desktop);

struct ReleasedCommits {
    clients_to_wake: Vec<Client>,
    some_commit_still_waits_for_its_time: bool,
}

fn release_commits_of_surface(
    surface: &WlSurface,
    states: &SurfaceData,
    next_frame_time: Time<Monotonic>,
    released: &mut ReleasedCommits,
) {
    let fifo_barrier = states
        .cached_state
        .get::<FifoBarrierCachedState>()
        .current()
        .barrier
        .take();
    let fifo_commit_was_released = fifo_barrier.is_some();
    if let Some(fifo_barrier) = fifo_barrier {
        fifo_barrier.signal();
    }

    let mut timed_commit_was_released = false;
    if let Some(commit_timer) = states.data_map.get::<CommitTimerBarrierStateUserData>() {
        let mut commit_timer = commit_timer.lock().unwrap();
        timed_commit_was_released = commit_timer.signal_until(next_frame_time);
        released.some_commit_still_waits_for_its_time |= commit_timer.next_deadline().is_some();
    }

    if !fifo_commit_was_released && !timed_commit_was_released {
        return;
    }
    if let Some(client) = surface.client() {
        released.clients_to_wake.push(client);
    }
}

impl Desktop {
    fn every_surface_tree_root(&self) -> Vec<WlSurface> {
        let window_surfaces = self
            .placed_windows()
            .chain(&self.unmanaged_windows)
            .chain(
                self.windows_awaiting_first_buffer
                    .iter()
                    .map(|awaiting| &awaiting.window),
            )
            .filter_map(|window| window.wl_surface().map(|surface| surface.into_owned()));
        let layer_surfaces = self.monitors.iter().flat_map(|monitor| {
            layer_map_for_output(&monitor.output)
                .layers()
                .map(|layer| layer.wl_surface().clone())
                .collect::<Vec<_>>()
        });
        let lock_surfaces = self
            .monitors
            .iter()
            .filter_map(|monitor| self.lock_surface_on(&monitor.output));
        let cursor_surface = match &self.cursor_status {
            CursorImageStatus::Surface(surface) => Some(surface.clone()),
            _ => None,
        };
        window_surfaces
            .chain(layer_surfaces)
            .chain(lock_surfaces)
            .chain(cursor_surface)
            .collect()
    }

    pub fn release_commits_waiting_for_a_frame(&mut self, frame_interval: Duration) {
        let next_frame_time = Clock::<Monotonic>::new().now() + frame_interval;
        let mut released = ReleasedCommits {
            clients_to_wake: Vec::new(),
            some_commit_still_waits_for_its_time: false,
        };
        let popup_surfaces: Vec<WlSurface> = self
            .every_surface_tree_root()
            .iter()
            .flat_map(|root| {
                smithay::desktop::PopupManager::popups_for_surface(root)
                    .map(|(popup, _)| popup.wl_surface().clone())
                    .collect::<Vec<_>>()
            })
            .collect();
        for root in self.every_surface_tree_root().iter().chain(&popup_surfaces) {
            with_surface_tree_downward(
                root,
                (),
                |_, _, _| TraversalAction::DoChildren(()),
                |surface, states, _| {
                    release_commits_of_surface(surface, states, next_frame_time, &mut released)
                },
                |_, _, _| true,
            );
        }
        if released.some_commit_still_waits_for_its_time {
            self.redraw_requested = true;
        }
        let display_handle = self.display_handle.clone();
        for client in released.clients_to_wake {
            client_compositor_state(&client).blocker_cleared(self, &display_handle);
        }
    }
}
