use std::error::Error;

use smithay::{
    backend::{
        renderer::{damage::OutputDamageTracker, gles::GlesRenderer},
        winit::{self, WinitEvent},
    },
    output::{Mode, Output, PhysicalProperties, Subpixel},
    reexports::calloop::EventLoop,
    utils::{Rectangle, Transform},
};

use crate::{
    render::{advertise_dmabuf_support, render_desktop, send_frame_callbacks},
    state::{AfterDispatch, Desktop},
};

const NESTED_REFRESH_MILLIHERTZ: i32 = 60_000;
const OUTPUT_ORIGIN: (i32, i32) = (0, 0);
const FULL_REDRAW_BUFFER_AGE: usize = 0;

pub fn start(
    event_loop: &EventLoop<'static, Desktop>,
    desktop: &mut Desktop,
) -> Result<AfterDispatch, Box<dyn Error>> {
    let (mut winit_backend, winit_events) = winit::init::<GlesRenderer>()?;
    winit_backend.window().set_cursor_visible(false);
    advertise_dmabuf_support(desktop, winit_backend.renderer());

    let output_mode = Mode {
        size: winit_backend.window_size(),
        refresh: NESTED_REFRESH_MILLIHERTZ,
    };
    let output = Output::new(
        "window".to_string(),
        PhysicalProperties {
            size: (0, 0).into(),
            subpixel: Subpixel::Unknown,
            make: "champ-de-mars".to_string(),
            model: "nested".to_string(),
        },
    );
    output.create_global::<Desktop>(&desktop.display_handle);
    output.change_current_state(
        Some(output_mode),
        Some(Transform::Flipped180),
        None,
        Some(OUTPUT_ORIGIN.into()),
    );
    output.set_preferred(output_mode);
    desktop.space.map_output(&output, OUTPUT_ORIGIN);

    let mut damage_tracker = OutputDamageTracker::from_output(&output);

    event_loop
        .handle()
        .insert_source(winit_events, move |event, _, desktop| match event {
            WinitEvent::Resized { size, .. } => {
                let resized_mode = Mode {
                    size,
                    refresh: NESTED_REFRESH_MILLIHERTZ,
                };
                output.change_current_state(Some(resized_mode), None, None, None);
                output.set_preferred(resized_mode);
                desktop.space.map_output(&output, OUTPUT_ORIGIN);
                desktop.reconfigure_windows_for_output_size();
            }
            WinitEvent::Input(input_event) => desktop.process_input_event(input_event),
            WinitEvent::CloseRequested => desktop.loop_signal.stop(),
            WinitEvent::Focus(_) => {}
            WinitEvent::Redraw => {
                let window_rectangle = Rectangle::from_size(winit_backend.window_size());
                let render_result = winit_backend
                    .bind()
                    .map_err(Box::<dyn Error>::from)
                    .and_then(|(renderer, mut framebuffer)| {
                        render_desktop(
                            desktop,
                            &output,
                            renderer,
                            &mut framebuffer,
                            FULL_REDRAW_BUFFER_AGE,
                            &mut damage_tracker,
                        )
                        .map(|_| ())
                        .map_err(|render_error| format!("{render_error:?}").into())
                    });
                if let Err(render_error) = render_result {
                    tracing::warn!("failed to render frame: {render_error}");
                }
                if let Err(submit_error) = winit_backend.submit(Some(&[window_rectangle])) {
                    tracing::warn!("failed to present frame: {submit_error}");
                }
                send_frame_callbacks(desktop, &output);
                winit_backend.window().request_redraw();
            }
        })?;

    Ok(Box::new(|_desktop| {}))
}
