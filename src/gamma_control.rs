use std::{fs::File, io::Read, os::fd::OwnedFd};

use smithay::{
    output::Output,
    reexports::{
        wayland_protocols_wlr::gamma_control::v1::server::{
            zwlr_gamma_control_manager_v1::{self, ZwlrGammaControlManagerV1},
            zwlr_gamma_control_v1::{self, ZwlrGammaControlV1},
        },
        wayland_server::{
            Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource,
            backend::ClientId,
        },
    },
};

use crate::state::{Desktop, client_is_outside_any_sandbox};

const MANAGER_VERSION: u32 = 1;
const COLOR_CHANNEL_COUNT: usize = 3;
const BYTES_PER_RAMP_VALUE: usize = 2;
const BRIGHTEST_RAMP_VALUE: usize = u16::MAX as usize;

pub struct GammaRamps {
    pub red: Vec<u16>,
    pub green: Vec<u16>,
    pub blue: Vec<u16>,
}

impl GammaRamps {
    pub fn unchanged_colors(ramp_size: usize) -> Self {
        let last_index = ramp_size.saturating_sub(1).max(1);
        let ramp: Vec<u16> = (0..ramp_size)
            .map(|index| (index * BRIGHTEST_RAMP_VALUE / last_index) as u16)
            .collect();
        Self {
            red: ramp.clone(),
            green: ramp.clone(),
            blue: ramp,
        }
    }

    fn read(table: OwnedFd, ramp_size: usize) -> Option<Self> {
        let mut bytes = vec![0; ramp_size * COLOR_CHANNEL_COUNT * BYTES_PER_RAMP_VALUE];
        File::from(table).read_exact(&mut bytes).ok()?;
        let values: Vec<u16> = bytes
            .as_chunks::<BYTES_PER_RAMP_VALUE>()
            .0
            .iter()
            .map(|value| u16::from_ne_bytes(*value))
            .collect();
        let mut channels = values.chunks_exact(ramp_size).map(<[u16]>::to_vec);
        Some(Self {
            red: channels.next()?,
            green: channels.next()?,
            blue: channels.next()?,
        })
    }
}

pub struct GammaChange {
    pub display_name: String,
    pub ramps: Option<GammaRamps>,
}

pub struct GammaControl {
    output: Option<Output>,
    ramp_size: usize,
}

pub fn advertise_gamma_control(display_handle: &DisplayHandle) {
    display_handle.create_global::<Desktop, ZwlrGammaControlManagerV1, _>(MANAGER_VERSION, ());
}

impl GlobalDispatch<ZwlrGammaControlManagerV1, ()> for Desktop {
    fn bind(
        _desktop: &mut Desktop,
        _display_handle: &DisplayHandle,
        _client: &Client,
        manager: New<ZwlrGammaControlManagerV1>,
        _global_data: &(),
        data_init: &mut DataInit<'_, Desktop>,
    ) {
        data_init.init(manager, ());
    }

    fn can_view(client: Client, _global_data: &()) -> bool {
        client_is_outside_any_sandbox(&client)
    }
}

impl Dispatch<ZwlrGammaControlManagerV1, ()> for Desktop {
    fn request(
        desktop: &mut Desktop,
        _client: &Client,
        _manager: &ZwlrGammaControlManagerV1,
        request: zwlr_gamma_control_manager_v1::Request,
        _data: &(),
        _display_handle: &DisplayHandle,
        data_init: &mut DataInit<'_, Desktop>,
    ) {
        let zwlr_gamma_control_manager_v1::Request::GetGammaControl { id, output } = request else {
            return;
        };
        let output = Output::from_resource(&output);
        let ramp_size = output
            .as_ref()
            .and_then(|output| desktop.gamma_ramp_sizes.get(&output.name()))
            .copied()
            .unwrap_or(0);
        let is_free_to_control = output
            .as_ref()
            .is_some_and(|output| !desktop.outputs_with_gamma_control.contains(output));
        if ramp_size == 0 || !is_free_to_control {
            let control = data_init.init(
                id,
                GammaControl {
                    output: None,
                    ramp_size: 0,
                },
            );
            control.failed();
            return;
        }
        desktop.outputs_with_gamma_control.extend(output.clone());
        let control = data_init.init(id, GammaControl { output, ramp_size });
        control.gamma_size(ramp_size as u32);
    }
}

impl Dispatch<ZwlrGammaControlV1, GammaControl> for Desktop {
    fn request(
        desktop: &mut Desktop,
        _client: &Client,
        control: &ZwlrGammaControlV1,
        request: zwlr_gamma_control_v1::Request,
        data: &GammaControl,
        _display_handle: &DisplayHandle,
        _data_init: &mut DataInit<'_, Desktop>,
    ) {
        let zwlr_gamma_control_v1::Request::SetGamma { fd } = request else {
            return;
        };
        let Some(output) = &data.output else {
            return;
        };
        let Some(ramps) = GammaRamps::read(fd, data.ramp_size) else {
            control.post_error(
                zwlr_gamma_control_v1::Error::InvalidGamma,
                "the gamma table is shorter than three ramps of the announced size",
            );
            return;
        };
        desktop.gamma_changes.push(GammaChange {
            display_name: output.name(),
            ramps: Some(ramps),
        });
        desktop.redraw_requested = true;
    }

    fn destroyed(
        desktop: &mut Desktop,
        _client: ClientId,
        _control: &ZwlrGammaControlV1,
        data: &GammaControl,
    ) {
        let Some(output) = &data.output else {
            return;
        };
        desktop
            .outputs_with_gamma_control
            .retain(|controlled| controlled != output);
        desktop.gamma_changes.push(GammaChange {
            display_name: output.name(),
            ramps: None,
        });
        desktop.redraw_requested = true;
    }
}
