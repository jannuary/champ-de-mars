use std::{
    fs::File,
    os::{fd::OwnedFd, unix::fs::FileExt},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::Relaxed},
        mpsc::{self, TryRecvError},
    },
    thread,
    time::{Duration, Instant},
};

use smithay::{
    output::Output,
    reexports::{
        calloop::timer::{TimeoutAction, Timer},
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
const MAX_PENDING_READS: usize = 8;
const READ_TIMEOUT: Duration = Duration::from_secs(1);
const RESULT_POLL_INTERVAL: Duration = Duration::from_millis(5);

static PENDING_READS: AtomicUsize = AtomicUsize::new(0);

// Keep a slot until both the worker and its event source are gone. A timed out
// file operation may still be in the kernel and must still count against the limit.
struct ReadSlot;

impl ReadSlot {
    fn acquire() -> Option<Arc<Self>> {
        PENDING_READS
            .fetch_update(Relaxed, Relaxed, |count| {
                (count < MAX_PENDING_READS).then_some(count + 1)
            })
            .ok()?;
        Some(Arc::new(Self))
    }
}

impl Drop for ReadSlot {
    fn drop(&mut self) {
        PENDING_READS.fetch_sub(1, Relaxed);
    }
}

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
        let len = ramp_size.checked_mul(COLOR_CHANNEL_COUNT * BYTES_PER_RAMP_VALUE)?;
        let table = File::from(table);
        let metadata = table.metadata().ok()?;
        if ramp_size == 0 || !metadata.is_file() || metadata.len() != len as u64 {
            return None;
        }
        let mut bytes = vec![0; len];
        table.read_exact_at(&mut bytes, 0).ok()?;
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

#[derive(Default)]
pub struct GammaControl {
    output: Option<Output>,
    ramp_size: usize,
    released: AtomicBool,
    next_read: AtomicU64,
    last_applied_read: AtomicU64,
}

impl GammaControl {
    fn release(&self, desktop: &mut Desktop) {
        let Some(output) = &self.output else {
            return;
        };
        if self.released.swap(true, Relaxed) {
            return;
        }
        desktop
            .outputs_with_gamma_control
            .retain(|controlled| controlled != output);
        desktop.gamma_changes.push(GammaChange {
            display_name: output.name(),
            ramps: None,
        });
        desktop.redraw_requested = true;
    }

    fn fail(&self, desktop: &mut Desktop, control: &ZwlrGammaControlV1) {
        self.release(desktop);
        control.failed();
    }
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
            let control = data_init.init(id, GammaControl::default());
            control.failed();
            return;
        }
        desktop.outputs_with_gamma_control.extend(output.clone());
        let control = data_init.init(
            id,
            GammaControl {
                output,
                ramp_size,
                ..GammaControl::default()
            },
        );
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
        if data.output.is_none() || data.released.load(Relaxed) {
            return;
        }
        let Some(slot) = ReadSlot::acquire() else {
            data.fail(desktop, control);
            return;
        };
        let read_id = data.next_read.fetch_add(1, Relaxed) + 1;
        let ramp_size = data.ramp_size;
        let deadline = Instant::now() + READ_TIMEOUT;
        let (sender, receiver) = mpsc::channel();
        let worker_slot = slot.clone();
        // Even metadata or a read on a regular file can wait on a filesystem.
        if thread::Builder::new()
            .name("gamma-table".into())
            .spawn(move || {
                let _slot = worker_slot;
                let _ = sender.send(GammaRamps::read(fd, ramp_size));
            })
            .is_err()
        {
            data.fail(desktop, control);
            return;
        }

        let resource = control.clone();
        let registration = desktop.loop_handle.insert_source(
            Timer::from_duration(RESULT_POLL_INTERVAL),
            move |_, _, desktop| {
                let _slot = &slot;
                let Some(data) = resource.data::<GammaControl>() else {
                    return TimeoutAction::Drop;
                };
                let Some(output) = &data.output else {
                    return TimeoutAction::Drop;
                };
                if !resource.is_alive() || data.released.load(Relaxed) {
                    return TimeoutAction::Drop;
                }
                if Instant::now() >= deadline {
                    data.fail(desktop, &resource);
                    return TimeoutAction::Drop;
                }
                match receiver.try_recv() {
                    Ok(Some(ramps)) => {
                        // A slower earlier request must not replace an applied newer one.
                        if read_id > data.last_applied_read.load(Relaxed) {
                            data.last_applied_read.store(read_id, Relaxed);
                            desktop.gamma_changes.push(GammaChange {
                                display_name: output.name(),
                                ramps: Some(ramps),
                            });
                            desktop.redraw_requested = true;
                        }
                    }
                    Ok(None) => resource.post_error(
                        zwlr_gamma_control_v1::Error::InvalidGamma,
                        "the gamma table must be a readable regular file containing three ramps of the announced size",
                    ),
                    Err(TryRecvError::Empty) => {
                        return TimeoutAction::ToInstant(
                            (Instant::now() + RESULT_POLL_INTERVAL).min(deadline),
                        );
                    }
                    Err(TryRecvError::Disconnected) => data.fail(desktop, &resource),
                }
                TimeoutAction::Drop
            },
        );
        if registration.is_err() {
            data.fail(desktop, control);
        }
    }

    fn destroyed(
        desktop: &mut Desktop,
        _client: ClientId,
        _control: &ZwlrGammaControlV1,
        data: &GammaControl,
    ) {
        data.release(desktop);
    }
}

#[cfg(test)]
mod tests {
    use std::io::{Seek, Write};

    use smithay::reexports::rustix::fs::{MemfdFlags, memfd_create};

    use super::*;

    fn table(values: &[u16]) -> File {
        let mut file = File::from(memfd_create("gamma-test", MemfdFlags::CLOEXEC).unwrap());
        for value in values {
            file.write_all(&value.to_ne_bytes()).unwrap();
        }
        file
    }

    #[test]
    fn reads_three_ramps_without_moving_the_shared_file_offset() {
        let mut file = table(&[1, 2, 3, 4, 5, 6]);
        let ramps = GammaRamps::read(file.try_clone().unwrap().into(), 2).unwrap();
        assert_eq!(ramps.red, [1, 2]);
        assert_eq!(ramps.green, [3, 4]);
        assert_eq!(ramps.blue, [5, 6]);
        assert_eq!(file.stream_position().unwrap(), 12);
    }

    #[test]
    fn rejects_nonregular_descriptors_and_wrong_table_sizes() {
        assert!(GammaRamps::read(File::open("/dev/zero").unwrap().into(), 2).is_none());
        assert!(GammaRamps::read(table(&[0; 5]).into(), 2).is_none());
        assert!(GammaRamps::read(table(&[0; 7]).into(), 2).is_none());
    }
}
