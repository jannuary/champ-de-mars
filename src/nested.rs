use std::{cell::RefCell, error::Error, rc::Rc, time::Instant};

use smithay::{
    backend::{
        renderer::{damage::OutputDamageTracker, gles::GlesRenderer},
        winit::{self, WinitEvent, WinitGraphicsBackend},
    },
    output::{Mode, Output, PhysicalProperties, Scale as OutputScale, Subpixel},
    reexports::calloop::LoopHandle,
    utils::{Physical, Rectangle, Size, Transform},
};

use crate::{
    frame_stats::FrameStats,
    output_management::{DisplayMode, DisplayUse, KnownDisplay},
    panel::refresh_panel_styles,
    render::{advertise_dmabuf_support, render_monitors_side_by_side, send_frame_callbacks},
    screencopy::{ScreencopyMoment, complete_pending_screencopies},
    screenshot::{freeze_screen_if_requested, save_pending_screenshot},
    state::Desktop,
    workspace_protocol::sync_workspace_protocol,
};

const NESTED_REFRESH_MILLIHERTZ: i32 = 60_000;
const NESTED_FRAME_INTERVAL: std::time::Duration = std::time::Duration::from_micros(16_667);
const OUTPUT_ORIGIN: (i32, i32) = (0, 0);
const FULL_REDRAW_BUFFER_AGE: usize = 0;
const WINDOW_TRANSFORM: Transform = Transform::Flipped180;

pub struct NestedWindow {
    graphics: Rc<RefCell<WinitGraphicsBackend<GlesRenderer>>>,
}

pub fn start(
    loop_handle: &LoopHandle<'static, Desktop>,
    desktop: &mut Desktop,
    monitor_count: usize,
    scale: f64,
) -> Result<NestedWindow, Box<dyn Error>> {
    let (mut winit_backend, winit_events) = winit::init::<GlesRenderer>()?;
    winit_backend.window().set_cursor_visible(false);
    advertise_dmabuf_support(desktop, winit_backend.renderer());

    for monitor_number in 1..=monitor_count {
        let output = Output::new(
            format!("window-{monitor_number}"),
            PhysicalProperties {
                size: (0, 0).into(),
                subpixel: Subpixel::Unknown,
                make: "champ-de-mars".to_string(),
                model: "nested".to_string(),
            },
        );
        output.create_global::<Desktop>(&desktop.display_handle);
        desktop.add_monitor(&output, OUTPUT_ORIGIN);
    }
    let window_size = winit_backend.window_size();
    split_window_between_monitors(desktop, window_size, scale);

    let mut damage_tracker = damage_tracker_for_window(window_size, scale);
    let mut frame_stats = FrameStats::default();
    let graphics = Rc::new(RefCell::new(winit_backend));
    let graphics_in_the_event_loop = graphics.clone();

    loop_handle.insert_source(winit_events, move |event, _, desktop| {
        let mut winit_backend = graphics_in_the_event_loop.borrow_mut();
        match event {
            WinitEvent::Resized { size, .. } => {
                split_window_between_monitors(desktop, size, scale);
                damage_tracker = damage_tracker_for_window(size, scale);
                desktop.arrange_layers();
                desktop.retile_every_monitor();
                desktop.resize_lock_surfaces();
            }
            WinitEvent::Input(input_event) => desktop.process_input_event(input_event),
            WinitEvent::CloseRequested => desktop.stop_requested = true,
            WinitEvent::Focus(_) => {}
            WinitEvent::Redraw => {
                let render_started = Instant::now();
                complete_pending_screencopies(
                    desktop,
                    winit_backend.renderer(),
                    ScreencopyMoment::DisplayShowedNewFrame,
                );
                freeze_screen_if_requested(desktop, winit_backend.renderer());
                save_pending_screenshot(desktop, winit_backend.renderer());
                crate::replay::record_replay_frame(desktop, winit_backend.renderer(), true);
                refresh_panel_styles(desktop, winit_backend.renderer());
                sync_workspace_protocol(desktop);
                desktop.tell_dash_which_apps_run();
                desktop.record_open_apps();
                let window_rectangle = Rectangle::from_size(winit_backend.window_size());
                let render_result = winit_backend
                    .bind()
                    .map_err(Box::<dyn Error>::from)
                    .and_then(|(renderer, mut framebuffer)| {
                        render_monitors_side_by_side(
                            desktop,
                            renderer,
                            &mut framebuffer,
                            FULL_REDRAW_BUFFER_AGE,
                            &mut damage_tracker,
                        )
                        .map(|result| {
                            crate::presentation::take_all_feedback(desktop, &result.states)
                        })
                        .map_err(|render_error| format!("{render_error:?}").into())
                    });
                match render_result {
                    Ok(feedbacks) => match winit_backend.submit(Some(&[window_rectangle])) {
                        Ok(()) => {
                            crate::presentation::finish_nested_feedback(feedbacks);
                            frame_stats.note_render(render_started.elapsed());
                            frame_stats.note_presented("nested", Instant::now(), None);
                        }
                        Err(submit_error) => {
                            tracing::warn!("failed to present frame: {submit_error}")
                        }
                    },
                    Err(render_error) => tracing::warn!("failed to render frame: {render_error}"),
                }
                let outputs: Vec<Output> = desktop
                    .monitors
                    .iter()
                    .map(|monitor| monitor.output.clone())
                    .collect();
                desktop.note_every_output_is_blank();
                for output in &outputs {
                    send_frame_callbacks(desktop, output);
                }
                desktop.release_commits_waiting_for_a_frame(NESTED_FRAME_INTERVAL);
                winit_backend.window().request_redraw();
            }
        }
    })?;

    Ok(NestedWindow { graphics })
}

impl NestedWindow {
    pub fn restart(&mut self, desktop: &mut Desktop) -> Result<(), Box<dyn Error>> {
        desktop.forget_what_the_last_backend_made();
        self.graphics.borrow_mut().rebuild_renderer()?;
        Ok(())
    }
}

fn damage_tracker_for_window(window_size: Size<i32, Physical>, scale: f64) -> OutputDamageTracker {
    OutputDamageTracker::new(window_size, scale, WINDOW_TRANSFORM)
}

fn split_window_between_monitors(
    desktop: &mut Desktop,
    window_size: Size<i32, Physical>,
    scale: f64,
) {
    let monitor_width = window_size.w / desktop.monitors.len() as i32;
    let outputs: Vec<Output> = desktop
        .monitors
        .iter()
        .map(|monitor| monitor.output.clone())
        .collect();

    let mut known_displays = Vec::new();
    for (monitor_position, output) in outputs.iter().enumerate() {
        let mode = Mode {
            size: (monitor_width, window_size.h).into(),
            refresh: NESTED_REFRESH_MILLIHERTZ,
        };
        let physical_x = monitor_position as i32 * monitor_width;
        let location = ((physical_x as f64 / scale).round() as i32, OUTPUT_ORIGIN.1);
        output.change_current_state(
            Some(mode),
            Some(Transform::Normal),
            Some(OutputScale::Fractional(scale)),
            Some(location.into()),
        );
        output.set_preferred(mode);
        desktop.space.map_output(output, location);
        known_displays.push(KnownDisplay {
            name: output.name(),
            physical_size_millimeters: (0, 0),
            modes: vec![DisplayMode {
                width: mode.size.w,
                height: mode.size.h,
                refresh_millihertz: mode.refresh,
                is_preferred: true,
            }],
            in_use: Some(DisplayUse {
                mode_index: 0,
                location: location.into(),
                scale,
                transform: Transform::Normal,
                is_primary: monitor_position == 0,
            }),
        });
    }
    desktop.publish_connected_displays(known_displays);
}
