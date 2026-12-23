use std::sync::{Arc, Mutex};

use smithay::{
    reexports::{
        wayland_protocols_wlr::output_management::v1::server::{
            zwlr_output_configuration_head_v1::{self, ZwlrOutputConfigurationHeadV1},
            zwlr_output_configuration_v1::{self, ZwlrOutputConfigurationV1},
            zwlr_output_head_v1::{self, AdaptiveSyncState, ZwlrOutputHeadV1},
            zwlr_output_manager_v1::{self, ZwlrOutputManagerV1},
            zwlr_output_mode_v1::{self, ZwlrOutputModeV1},
        },
        wayland_server::{
            Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource,
            backend::ClientId,
        },
    },
    utils::{Logical, Point, Transform},
};

use crate::{
    monitor_config::{ModeSetting, MonitorConfiguration, MonitorSetting},
    state::{Desktop, client_is_outside_any_sandbox},
};

const MANAGER_VERSION: u32 = 4;
const FIRST_VERSION_WITH_MAKE_AND_MODEL: u32 = 2;
const FIRST_VERSION_WITH_ADAPTIVE_SYNC: u32 = 4;
const MILLIHERTZ_PER_HERTZ: f64 = 1000.0;
const REFRESH_WHEN_THE_CLIENT_HAS_NO_PREFERENCE_HERTZ: f64 = 60.0;
const UNSCALED: f64 = 1.0;
const SMALLEST_SCALE: f64 = 0.5;
const LARGEST_SCALE: f64 = 4.0;
const HEAD_IS_ENABLED: i32 = 1;
const HEAD_IS_DISABLED: i32 = 0;
const DISPLAY_MAKE: &str = "champ-de-mars";

#[derive(Clone, PartialEq)]
pub struct DisplayMode {
    pub width: i32,
    pub height: i32,
    pub refresh_millihertz: i32,
    pub is_preferred: bool,
}

impl DisplayMode {
    fn as_setting(&self) -> ModeSetting {
        ModeSetting {
            width: self.width,
            height: self.height,
            refresh_hertz: f64::from(self.refresh_millihertz) / MILLIHERTZ_PER_HERTZ,
        }
    }
}

#[derive(Clone, PartialEq)]
pub struct DisplayUse {
    pub mode_index: usize,
    pub location: Point<i32, Logical>,
    pub scale: f64,
    pub transform: Transform,
    pub is_primary: bool,
}

#[derive(Clone, PartialEq)]
pub struct KnownDisplay {
    pub name: String,
    pub physical_size_millimeters: (i32, i32),
    pub modes: Vec<DisplayMode>,
    pub in_use: Option<DisplayUse>,
}

#[derive(Default)]
pub struct OutputManagementState {
    managers: Vec<ManagerInstance>,
    serial: u32,
}

struct ManagerInstance {
    manager: ZwlrOutputManagerV1,
    heads: Vec<ZwlrOutputHeadV1>,
    modes: Vec<ZwlrOutputModeV1>,
}

#[derive(Default)]
pub struct HeadChange {
    mode: Option<ModeSetting>,
    location: Option<Point<i32, Logical>>,
    scale: Option<f64>,
    transform: Option<Transform>,
}

struct HeadRequest {
    display_name: String,
    change_when_enabled: Option<Arc<Mutex<HeadChange>>>,
}

pub struct PendingConfiguration {
    serial: u32,
    head_requests: Vec<HeadRequest>,
    was_used: bool,
}

pub fn arrangement_can_be_shown(arrangement: &MonitorConfiguration) -> bool {
    let every_scale_is_usable = arrangement
        .monitors
        .iter()
        .all(|setting| (SMALLEST_SCALE..=LARGEST_SCALE).contains(&setting.scale));
    !arrangement.monitors.is_empty() && every_scale_is_usable
}

impl OutputManagementState {
    pub fn serial(&self) -> u32 {
        self.serial
    }
}

pub fn advertise_output_management(display_handle: &DisplayHandle) {
    display_handle.create_global::<Desktop, ZwlrOutputManagerV1, _>(MANAGER_VERSION, ());
}

fn announce_displays(
    display_handle: &DisplayHandle,
    instance: &mut ManagerInstance,
    displays: &[KnownDisplay],
    serial: u32,
) {
    for mode in instance.modes.drain(..) {
        mode.finished();
    }
    for head in instance.heads.drain(..) {
        head.finished();
    }
    let Some(client) = instance.manager.client() else {
        return;
    };
    let version = instance.manager.version();
    for display in displays {
        let Ok(head) = client.create_resource::<ZwlrOutputHeadV1, _, Desktop>(
            display_handle,
            version,
            display.name.clone(),
        ) else {
            continue;
        };
        instance.manager.head(&head);
        head.name(display.name.clone());
        head.description(display.name.clone());
        let (width_millimeters, height_millimeters) = display.physical_size_millimeters;
        head.physical_size(width_millimeters, height_millimeters);
        if version >= FIRST_VERSION_WITH_MAKE_AND_MODEL {
            head.make(DISPLAY_MAKE.to_string());
            head.model(display.name.clone());
        }
        let mut mode_resources = Vec::new();
        for mode in &display.modes {
            let Ok(mode_resource) = client.create_resource::<ZwlrOutputModeV1, _, Desktop>(
                display_handle,
                version,
                mode.clone(),
            ) else {
                continue;
            };
            head.mode(&mode_resource);
            mode_resource.size(mode.width, mode.height);
            mode_resource.refresh(mode.refresh_millihertz);
            if mode.is_preferred {
                mode_resource.preferred();
            }
            mode_resources.push(mode_resource);
        }
        match &display.in_use {
            Some(in_use) => {
                head.enabled(HEAD_IS_ENABLED);
                if let Some(current_mode) = mode_resources.get(in_use.mode_index) {
                    head.current_mode(current_mode);
                }
                head.position(in_use.location.x, in_use.location.y);
                head.transform(in_use.transform.into());
                head.scale(in_use.scale);
            }
            None => head.enabled(HEAD_IS_DISABLED),
        }
        if version >= FIRST_VERSION_WITH_ADAPTIVE_SYNC {
            head.adaptive_sync(AdaptiveSyncState::Disabled);
        }
        instance.heads.push(head);
        instance.modes.extend(mode_resources);
    }
    instance.manager.done(serial);
}

impl Desktop {
    pub fn publish_connected_displays(&mut self, displays: Vec<KnownDisplay>) {
        if self.connected_displays == displays {
            return;
        }
        self.connected_displays = displays;
        self.output_management.serial = self.output_management.serial.wrapping_add(1);
        let serial = self.output_management.serial;
        for instance in &mut self.output_management.managers {
            announce_displays(
                &self.display_handle,
                instance,
                &self.connected_displays,
                serial,
            );
        }
        self.tell_gnome_settings_about_displays();
    }

    fn setting_kept_as_it_is(display: &KnownDisplay) -> Option<MonitorSetting> {
        let in_use = display.in_use.as_ref()?;
        Some(MonitorSetting {
            connector: display.name.clone(),
            is_primary: in_use.is_primary,
            location: in_use.location,
            scale: in_use.scale,
            transform: in_use.transform,
            mode: display
                .modes
                .get(in_use.mode_index)
                .map(DisplayMode::as_setting),
        })
    }

    fn arrangement_asked_for(
        &self,
        pending: &PendingConfiguration,
    ) -> Option<MonitorConfiguration> {
        let mut arrangement = MonitorConfiguration::default();
        for display in &self.connected_displays {
            let kept = Self::setting_kept_as_it_is(display);
            let request = pending
                .head_requests
                .iter()
                .find(|request| request.display_name == display.name);
            let setting = match request {
                None => kept,
                Some(HeadRequest {
                    change_when_enabled: None,
                    ..
                }) => None,
                Some(HeadRequest {
                    change_when_enabled: Some(change),
                    ..
                }) => {
                    let change = change.lock().unwrap();
                    let preferred_mode = display
                        .modes
                        .iter()
                        .find(|mode| mode.is_preferred)
                        .or(display.modes.first())
                        .map(DisplayMode::as_setting);
                    let kept = kept.as_ref();
                    Some(MonitorSetting {
                        connector: display.name.clone(),
                        is_primary: false,
                        location: change
                            .location
                            .or(kept.map(|kept| kept.location))
                            .unwrap_or_default(),
                        scale: change
                            .scale
                            .or(kept.map(|kept| kept.scale))
                            .unwrap_or(UNSCALED),
                        transform: change
                            .transform
                            .or(kept.map(|kept| kept.transform))
                            .unwrap_or(Transform::Normal),
                        mode: change
                            .mode
                            .clone()
                            .or(kept.and_then(|kept| kept.mode.clone()))
                            .or(preferred_mode),
                    })
                }
            };
            match setting {
                Some(setting) => arrangement.monitors.push(setting),
                None => arrangement.disabled.push(display.name.clone()),
            }
        }
        let saved_primary = self.display_arrangement.as_ref().and_then(|current| {
            current
                .monitors
                .iter()
                .find(|monitor| monitor.is_primary)
                .map(|monitor| monitor.connector.clone())
        });
        let saved_primary = saved_primary.or_else(|| {
            let names: Vec<String> = self
                .connected_displays
                .iter()
                .map(|display| display.name.clone())
                .collect();
            let name_refs: Vec<&str> = names.iter().map(String::as_str).collect();
            crate::monitor_config::configuration_for(
                &crate::monitor_config::read_gnome_monitor_configurations(),
                &name_refs,
            )
            .and_then(|configuration| {
                configuration
                    .monitors
                    .iter()
                    .find(|monitor| monitor.is_primary)
                    .map(|monitor| monitor.connector.clone())
            })
        });
        if let Some(primary) = saved_primary {
            if let Some(monitor) = arrangement
                .monitors
                .iter_mut()
                .find(|monitor| monitor.connector == primary)
            {
                monitor.is_primary = true;
            }
        }
        if !arrangement
            .monitors
            .iter()
            .any(|monitor| monitor.is_primary)
        {
            if let Some(monitor) = arrangement.monitors.first_mut() {
                monitor.is_primary = true;
            }
        }
        arrangement_can_be_shown(&arrangement).then_some(arrangement)
    }
}

impl GlobalDispatch<ZwlrOutputManagerV1, ()> for Desktop {
    fn bind(
        desktop: &mut Desktop,
        display_handle: &DisplayHandle,
        _client: &Client,
        manager: New<ZwlrOutputManagerV1>,
        _global_data: &(),
        data_init: &mut DataInit<'_, Desktop>,
    ) {
        let mut instance = ManagerInstance {
            manager: data_init.init(manager, ()),
            heads: Vec::new(),
            modes: Vec::new(),
        };
        announce_displays(
            display_handle,
            &mut instance,
            &desktop.connected_displays,
            desktop.output_management.serial,
        );
        desktop.output_management.managers.push(instance);
    }

    fn can_view(client: Client, _global_data: &()) -> bool {
        client_is_outside_any_sandbox(&client)
    }
}

impl Dispatch<ZwlrOutputManagerV1, ()> for Desktop {
    fn request(
        desktop: &mut Desktop,
        _client: &Client,
        manager: &ZwlrOutputManagerV1,
        request: zwlr_output_manager_v1::Request,
        _data: &(),
        _display_handle: &DisplayHandle,
        data_init: &mut DataInit<'_, Desktop>,
    ) {
        match request {
            zwlr_output_manager_v1::Request::CreateConfiguration { id, serial } => {
                data_init.init(
                    id,
                    Mutex::new(PendingConfiguration {
                        serial,
                        head_requests: Vec::new(),
                        was_used: false,
                    }),
                );
            }
            zwlr_output_manager_v1::Request::Stop => {
                desktop
                    .output_management
                    .managers
                    .retain(|instance| instance.manager != *manager);
                manager.finished();
            }
            _ => {}
        }
    }

    fn destroyed(
        desktop: &mut Desktop,
        _client: ClientId,
        manager: &ZwlrOutputManagerV1,
        _data: &(),
    ) {
        desktop
            .output_management
            .managers
            .retain(|instance| instance.manager != *manager);
    }
}

impl Dispatch<ZwlrOutputHeadV1, String> for Desktop {
    fn request(
        _desktop: &mut Desktop,
        _client: &Client,
        _head: &ZwlrOutputHeadV1,
        _request: zwlr_output_head_v1::Request,
        _display_name: &String,
        _display_handle: &DisplayHandle,
        _data_init: &mut DataInit<'_, Desktop>,
    ) {
    }
}

impl Dispatch<ZwlrOutputModeV1, DisplayMode> for Desktop {
    fn request(
        _desktop: &mut Desktop,
        _client: &Client,
        _mode: &ZwlrOutputModeV1,
        _request: zwlr_output_mode_v1::Request,
        _data: &DisplayMode,
        _display_handle: &DisplayHandle,
        _data_init: &mut DataInit<'_, Desktop>,
    ) {
    }
}

impl Dispatch<ZwlrOutputConfigurationV1, Mutex<PendingConfiguration>> for Desktop {
    fn request(
        desktop: &mut Desktop,
        _client: &Client,
        configuration: &ZwlrOutputConfigurationV1,
        request: zwlr_output_configuration_v1::Request,
        pending: &Mutex<PendingConfiguration>,
        _display_handle: &DisplayHandle,
        data_init: &mut DataInit<'_, Desktop>,
    ) {
        let mut pending = pending.lock().unwrap();
        let is_a_change =
            !matches!(request, zwlr_output_configuration_v1::Request::Destroy) && pending.was_used;
        if is_a_change {
            configuration.post_error(
                zwlr_output_configuration_v1::Error::AlreadyUsed,
                "this configuration has already been applied or tested",
            );
            return;
        }
        match request {
            zwlr_output_configuration_v1::Request::EnableHead { id, head } => {
                let change = Arc::new(Mutex::new(HeadChange::default()));
                data_init.init(id, change.clone());
                if let Some(display_name) = head.data::<String>() {
                    pending.head_requests.push(HeadRequest {
                        display_name: display_name.clone(),
                        change_when_enabled: Some(change),
                    });
                }
            }
            zwlr_output_configuration_v1::Request::DisableHead { head } => {
                if let Some(display_name) = head.data::<String>() {
                    pending.head_requests.push(HeadRequest {
                        display_name: display_name.clone(),
                        change_when_enabled: None,
                    });
                }
            }
            zwlr_output_configuration_v1::Request::Test => {
                pending.was_used = true;
                let is_current = pending.serial == desktop.output_management.serial;
                match (is_current, desktop.arrangement_asked_for(&pending)) {
                    (false, _) => configuration.cancelled(),
                    (true, Some(_)) => configuration.succeeded(),
                    (true, None) => configuration.failed(),
                }
            }
            zwlr_output_configuration_v1::Request::Apply => {
                pending.was_used = true;
                if pending.serial != desktop.output_management.serial {
                    configuration.cancelled();
                    return;
                }
                let can_be_arranged = desktop.session.is_some();
                let Some(arrangement) = desktop
                    .arrangement_asked_for(&pending)
                    .filter(|_| can_be_arranged)
                else {
                    configuration.failed();
                    return;
                };
                desktop.display_arrangement = Some(arrangement);
                desktop.display_arrangement_changed = true;
                configuration.succeeded();
            }
            _ => {}
        }
    }
}

impl Dispatch<ZwlrOutputConfigurationHeadV1, Arc<Mutex<HeadChange>>> for Desktop {
    fn request(
        _desktop: &mut Desktop,
        _client: &Client,
        _configuration_head: &ZwlrOutputConfigurationHeadV1,
        request: zwlr_output_configuration_head_v1::Request,
        change: &Arc<Mutex<HeadChange>>,
        _display_handle: &DisplayHandle,
        _data_init: &mut DataInit<'_, Desktop>,
    ) {
        let mut change = change.lock().unwrap();
        match request {
            zwlr_output_configuration_head_v1::Request::SetMode { mode } => {
                change.mode = mode.data::<DisplayMode>().map(DisplayMode::as_setting);
            }
            zwlr_output_configuration_head_v1::Request::SetCustomMode {
                width,
                height,
                refresh,
            } => {
                let refresh_hertz = match refresh {
                    0 => REFRESH_WHEN_THE_CLIENT_HAS_NO_PREFERENCE_HERTZ,
                    refresh_millihertz => f64::from(refresh_millihertz) / MILLIHERTZ_PER_HERTZ,
                };
                change.mode = Some(ModeSetting {
                    width,
                    height,
                    refresh_hertz,
                });
            }
            zwlr_output_configuration_head_v1::Request::SetPosition { x, y } => {
                change.location = Some(Point::from((x, y)));
            }
            zwlr_output_configuration_head_v1::Request::SetTransform { transform } => {
                change.transform = transform.into_result().ok().map(Transform::from);
            }
            zwlr_output_configuration_head_v1::Request::SetScale { scale } => {
                change.scale = Some(scale);
            }
            _ => {}
        }
    }
}
