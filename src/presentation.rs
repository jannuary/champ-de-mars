use std::time::Duration;

use smithay::{
    backend::{
        drm::{DrmEventMetadata, DrmEventTime},
        renderer::element::RenderElementStates,
    },
    delegate_presentation,
    desktop::{
        layer_map_for_output,
        utils::{OutputPresentationFeedback, take_presentation_feedback_surface_tree},
    },
    input::pointer::CursorImageStatus,
    output::Output,
    reexports::{
        wayland_protocols::wp::presentation_time::server::wp_presentation_feedback,
        wayland_server::protocol::wl_surface::WlSurface,
    },
    utils::{Clock, Monotonic},
    wayland::{compositor::SurfaceData, presentation::Refresh},
};

use crate::state::Desktop;

delegate_presentation!(Desktop);

pub fn take_feedback(
    desktop: &Desktop,
    output: &Output,
    states: &RenderElementStates,
) -> OutputPresentationFeedback {
    let mut feedback = OutputPresentationFeedback::new(output);
    let shown_on_output = |surface: &WlSurface, _: &SurfaceData| {
        states
            .element_was_presented(surface)
            .then(|| output.clone())
    };
    let flags = |_: &WlSurface, _: &SurfaceData| wp_presentation_feedback::Kind::empty();
    for window in desktop.placed_windows().chain(&desktop.unmanaged_windows) {
        window.take_presentation_feedback(&mut feedback, shown_on_output, flags);
    }
    for layer in layer_map_for_output(output).layers() {
        layer.take_presentation_feedback(&mut feedback, shown_on_output, flags);
    }
    if let Some(surface) = desktop.lock_surface_on(output) {
        take_presentation_feedback_surface_tree(&surface, &mut feedback, shown_on_output, flags);
    }
    if let CursorImageStatus::Surface(surface) = &desktop.cursor_status {
        take_presentation_feedback_surface_tree(surface, &mut feedback, shown_on_output, flags);
    }
    feedback
}

pub fn finish_drm_feedback(
    feedback: &mut OutputPresentationFeedback,
    metadata: Option<DrmEventMetadata>,
    refresh: Duration,
) {
    use wp_presentation_feedback::Kind;
    let (time, sequence, flags) = match metadata {
        Some(metadata) => match metadata.time {
            DrmEventTime::Monotonic(time) => (
                time,
                u64::from(metadata.sequence),
                Kind::Vsync | Kind::HwClock | Kind::HwCompletion,
            ),
            _ => (
                Clock::<Monotonic>::new().now().into(),
                u64::from(metadata.sequence),
                Kind::Vsync | Kind::HwCompletion,
            ),
        },
        None => (Clock::<Monotonic>::new().now().into(), 0, Kind::empty()),
    };
    feedback.presented::<_, Monotonic>(time, Refresh::fixed(refresh), sequence, flags);
}

pub fn take_all_feedback(
    desktop: &Desktop,
    states: &RenderElementStates,
) -> Vec<OutputPresentationFeedback> {
    desktop
        .monitors
        .iter()
        .map(|monitor| take_feedback(desktop, &monitor.output, states))
        .collect()
}

pub fn finish_nested_feedback(mut feedbacks: Vec<OutputPresentationFeedback>) {
    let time = Clock::<Monotonic>::new().now();
    for feedback in &mut feedbacks {
        feedback.presented(
            time,
            Refresh::Unknown,
            0,
            wp_presentation_feedback::Kind::empty(),
        );
    }
}
