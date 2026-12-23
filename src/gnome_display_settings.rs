use std::{
    io::{BufRead, BufReader, Write},
    process::{ChildStdin, Command, Stdio},
};

use smithay::{
    reexports::calloop::{
        LoopHandle,
        channel::{self, Event as ChannelEvent, Sender},
    },
    utils::{Point, Transform},
};

use crate::{
    logind::end_with_the_compositor,
    monitor_config::{
        ModeSetting, MonitorConfiguration, MonitorSetting, save_gnome_monitor_configuration,
    },
    output_management::{DisplayMode, KnownDisplay, arrangement_can_be_shown},
    state::Desktop,
};

const APPLY_LINE_START: &str = "apply";
const SAVED_ARRANGEMENT_WORD: &str = "persistent";
const DISPLAY_CONFIG_SERVICE: &str = r#"
const Gio = imports.gi.Gio;
const GLib = imports.gi.GLib;
const GioUnix = imports.gi.GioUnix;
const serviceName = 'org.gnome.Mutter.DisplayConfig';
const objectPath = '/org/gnome/Mutter/DisplayConfig';
const description = Gio.DBusNodeInfo.new_for_xml(`<node><interface name="org.gnome.Mutter.DisplayConfig">
  <method name="GetCurrentState">
    <arg name="serial" direction="out" type="u"/>
    <arg name="monitors" direction="out" type="a((ssss)a(siiddada{sv})a{sv})"/>
    <arg name="logical_monitors" direction="out" type="a(iiduba(ssss)a{sv})"/>
    <arg name="properties" direction="out" type="a{sv}"/>
  </method>
  <method name="ApplyMonitorsConfig">
    <arg name="serial" direction="in" type="u"/>
    <arg name="method" direction="in" type="u"/>
    <arg name="logical_monitors" direction="in" type="a(iiduba(ssa{sv}))"/>
    <arg name="properties" direction="in" type="a{sv}"/>
  </method>
  <signal name="MonitorsChanged"/>
  <property name="PowerSaveMode" type="i" access="read"/>
  <property name="PanelOrientationManaged" type="b" access="read"/>
  <property name="ApplyMonitorsConfigAllowed" type="b" access="read"/>
  <property name="NightLightSupported" type="b" access="read"/>
</interface></node>`).interfaces[0];
const unknownMonitorDetail = 'unknown';
const logicalLayoutMode = 1;
const verifyOnlyMethod = 0;
const persistentMethod = 2;
const powerSaveModeOn = 0;
const millihertzPerHertz = 1000;
const scaleStep = 0.25;
const largestOfferedScale = 3;
const smallestLogicalWidth = 800;
const smallestLogicalHeight = 480;
const builtInConnectorPrefixes = ['eDP', 'LVDS', 'DSI'];
const staleStateError = 'org.freedesktop.DBus.Error.AccessDenied';
const invalidArrangementError = 'org.freedesktop.DBus.Error.InvalidArgs';
const standardOutput = new GioUnix.OutputStream({fd: 1, close_fd: false});
const standardInput = new Gio.DataInputStream({base_stream: new GioUnix.InputStream({fd: 0, close_fd: false})});
const loop = new GLib.MainLoop(null, false);
let state = {serial: 0, canApply: false, displays: []};
let busConnection = null;

const specOf = display => [display.name, unknownMonitorDetail, unknownMonitorDetail, unknownMonitorDetail];
const refreshHertzOf = mode => mode.refreshMillihertz / millihertzPerHertz;
const modeIdOf = (mode, modeIndex) => `${mode.width}x${mode.height}@${refreshHertzOf(mode).toFixed(3)}#${modeIndex}`;

function scalesOfferedFor(mode, scaleInUse) {
    const scales = [];
    for (let scale = 1; scale <= largestOfferedScale; scale += scaleStep) {
        const fits = mode.width / scale >= smallestLogicalWidth && mode.height / scale >= smallestLogicalHeight;
        if (scale === 1 || fits) scales.push(scale);
    }
    if (scaleInUse !== null && !scales.includes(scaleInUse)) scales.push(scaleInUse);
    return scales.sort((smaller, larger) => smaller - larger);
}

function describeMode(display, mode, modeIndex) {
    const isCurrent = display.inUse !== null && display.inUse.modeIndex === modeIndex;
    const properties = {'is-preferred': new GLib.Variant('b', mode.preferred)};
    if (isCurrent) properties['is-current'] = new GLib.Variant('b', true);
    const scaleInUse = isCurrent ? display.inUse.scale : null;
    return [modeIdOf(mode, modeIndex), mode.width, mode.height, refreshHertzOf(mode), 1, scalesOfferedFor(mode, scaleInUse), properties];
}

function describeMonitor(display) {
    const isBuiltIn = builtInConnectorPrefixes.some(prefix => display.name.startsWith(prefix));
    return [specOf(display), display.modes.map((mode, modeIndex) => describeMode(display, mode, modeIndex)), {
        'display-name': new GLib.Variant('s', display.name),
        'is-builtin': new GLib.Variant('b', isBuiltIn),
    }];
}

function currentState() {
    const displaysInUse = state.displays.filter(display => display.inUse !== null);
    const logicalMonitors = displaysInUse.map((display, position) => {
        const isPrimary = display.inUse.primary === true || (!displaysInUse.some(candidate => candidate.inUse.primary === true) && position === 0);
        return [display.inUse.x, display.inUse.y, display.inUse.scale, display.inUse.transform, isPrimary, [specOf(display)], {}];
    });
    return new GLib.Variant('(ua((ssss)a(siiddada{sv})a{sv})a(iiduba(ssss)a{sv})a{sv})', [
        state.serial, state.displays.map(describeMonitor), logicalMonitors, {
            'layout-mode': new GLib.Variant('u', logicalLayoutMode),
            'supports-changing-layout-mode': new GLib.Variant('b', false),
            'global-scale-required': new GLib.Variant('b', false),
        },
    ]);
}

function arrangedDisplaysIn(logicalMonitors) {
    const arranged = [];
    for (const [x, y, scale, transform, isPrimary, monitors] of logicalMonitors) {
        for (const [connector, modeId] of monitors) {
            const display = state.displays.find(candidate => candidate.name === connector);
            const mode = display?.modes.find((candidate, modeIndex) => modeIdOf(candidate, modeIndex) === modeId);
            if (mode === undefined) return null;
            arranged.push([connector, x, y, scale, transform, mode.width, mode.height, refreshHertzOf(mode), isPrimary ? 1 : 0].join(','));
        }
    }
    return arranged.length > 0 ? arranged : null;
}

function applyMonitorsConfig(parameters, invocation) {
    const [serial, method, logicalMonitors] = parameters.deep_unpack();
    if (serial !== state.serial) {
        invocation.return_dbus_error(staleStateError, 'The displays changed since this arrangement was made');
        return;
    }
    const arranged = arrangedDisplaysIn(logicalMonitors);
    if (arranged === null) {
        invocation.return_dbus_error(invalidArrangementError, 'The arrangement names a display or mode that is not there');
        return;
    }
    if (method === verifyOnlyMethod) {
        invocation.return_value(null);
        return;
    }
    if (!state.canApply) {
        invocation.return_dbus_error(staleStateError, 'Displays can only be arranged in a login session');
        return;
    }
    const lifetime = method === persistentMethod ? 'persistent' : 'temporary';
    standardOutput.write_all(`apply ${lifetime} ${arranged.join(' ')}\n`, null);
    invocation.return_value(null);
}

function handleCall(connection, caller, path, interfaceName, method, parameters, invocation) {
    if (method === 'GetCurrentState') {
        invocation.return_value(currentState());
        return;
    }
    applyMonitorsConfig(parameters, invocation);
}

function readProperty(connection, caller, path, interfaceName, property) {
    if (property === 'PowerSaveMode') return new GLib.Variant('i', powerSaveModeOn);
    if (property === 'ApplyMonitorsConfigAllowed') return new GLib.Variant('b', state.canApply);
    return new GLib.Variant('b', false);
}

function readNextState() {
    standardInput.read_line_async(GLib.PRIORITY_DEFAULT, null, (stream, result) => {
        const [line] = stream.read_line_finish_utf8(result);
        if (line === null) {
            loop.quit();
            return;
        }
        state = JSON.parse(line);
        if (busConnection !== null) busConnection.emit_signal(null, objectPath, description.name, 'MonitorsChanged', null);
        readNextState();
    });
}

readNextState();
Gio.bus_own_name(
    Gio.BusType.SESSION, serviceName, Gio.BusNameOwnerFlags.DO_NOT_QUEUE,
    connection => {
        busConnection = connection;
        connection.register_object(objectPath, description, handleCall, readProperty, null);
    },
    null,
    () => loop.quit());
loop.run();
"#;

pub struct GnomeDisplaySettings {
    state_writer: ChildStdin,
}

struct ArrangementRequest {
    arrangement: MonitorConfiguration,
    should_be_saved: bool,
}

fn mutter_number_of(transform: Transform) -> u32 {
    match transform {
        Transform::Normal => 0,
        Transform::_90 => 1,
        Transform::_180 => 2,
        Transform::_270 => 3,
        Transform::Flipped => 4,
        Transform::Flipped90 => 5,
        Transform::Flipped180 => 6,
        Transform::Flipped270 => 7,
    }
}

fn transform_of_mutter_number(number: u32) -> Option<Transform> {
    [
        Transform::Normal,
        Transform::_90,
        Transform::_180,
        Transform::_270,
        Transform::Flipped,
        Transform::Flipped90,
        Transform::Flipped180,
        Transform::Flipped270,
    ]
    .into_iter()
    .find(|transform| mutter_number_of(*transform) == number)
}

fn mode_as_json(mode: &DisplayMode) -> String {
    format!(
        r#"{{"width":{},"height":{},"refreshMillihertz":{},"preferred":{}}}"#,
        mode.width, mode.height, mode.refresh_millihertz, mode.is_preferred
    )
}

fn display_as_json(display: &KnownDisplay) -> String {
    let modes: Vec<String> = display.modes.iter().map(mode_as_json).collect();
    let in_use = match &display.in_use {
        None => "null".to_string(),
        Some(in_use) => format!(
            r#"{{"modeIndex":{},"x":{},"y":{},"scale":{},"transform":{},"primary":{}}}"#,
            in_use.mode_index,
            in_use.location.x,
            in_use.location.y,
            in_use.scale,
            mutter_number_of(in_use.transform),
            in_use.is_primary
        ),
    };
    format!(
        r#"{{"name":"{}","modes":[{}],"inUse":{}}}"#,
        display.name,
        modes.join(","),
        in_use
    )
}

fn arranged_display_from(fields: &str) -> Option<MonitorSetting> {
    let fields: Vec<&str> = fields.split(',').collect();
    let (connector, x, y, scale, transform, width, height, refresh_hertz, is_primary) =
        match fields.as_slice() {
            [
                connector,
                x,
                y,
                scale,
                transform,
                width,
                height,
                refresh_hertz,
            ] => (
                *connector,
                *x,
                *y,
                *scale,
                *transform,
                *width,
                *height,
                *refresh_hertz,
                false,
            ),
            [
                connector,
                x,
                y,
                scale,
                transform,
                width,
                height,
                refresh_hertz,
                is_primary,
            ] => (
                *connector,
                *x,
                *y,
                *scale,
                *transform,
                *width,
                *height,
                *refresh_hertz,
                *is_primary == "1",
            ),
            _ => return None,
        };
    Some(MonitorSetting {
        connector: connector.to_string(),
        is_primary,
        location: Point::from((x.parse().ok()?, y.parse().ok()?)),
        scale: scale.parse().ok()?,
        transform: transform_of_mutter_number(transform.parse().ok()?)?,
        mode: Some(ModeSetting {
            width: width.parse().ok()?,
            height: height.parse().ok()?,
            refresh_hertz: refresh_hertz.parse().ok()?,
        }),
    })
}

fn arrangement_request_from(line: &str) -> Option<ArrangementRequest> {
    let mut words = line.split_whitespace();
    if words.next()? != APPLY_LINE_START {
        return None;
    }
    let should_be_saved = words.next()? == SAVED_ARRANGEMENT_WORD;
    let monitors: Option<Vec<MonitorSetting>> = words.map(arranged_display_from).collect();
    Some(ArrangementRequest {
        arrangement: MonitorConfiguration {
            monitors: monitors?,
            disabled: Vec::new(),
        },
        should_be_saved,
    })
}

impl Desktop {
    pub fn tell_gnome_settings_about_displays(&mut self) {
        let Some(settings) = self.gnome_display_settings.as_mut() else {
            return;
        };
        let displays: Vec<String> = self
            .connected_displays
            .iter()
            .map(display_as_json)
            .collect();
        let state = format!(
            r#"{{"serial":{},"canApply":{},"displays":[{}]}}"#,
            self.output_management.serial(),
            self.session.is_some(),
            displays.join(",")
        );
        if writeln!(settings.state_writer, "{state}").is_err() {
            self.gnome_display_settings = None;
        }
    }

    fn arrange_displays_as_gnome_settings_asked(&mut self, request: ArrangementRequest) {
        if self.session.is_none() {
            return;
        }
        let mut arrangement = request.arrangement;
        arrangement.disabled = self
            .connected_displays
            .iter()
            .map(|display| display.name.clone())
            .filter(|name| arrangement.setting_for(name).is_none())
            .collect();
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
        if !arrangement
            .monitors
            .iter()
            .any(|monitor| monitor.is_primary)
        {
            if let Some(primary) = saved_primary {
                if let Some(monitor) = arrangement
                    .monitors
                    .iter_mut()
                    .find(|monitor| monitor.connector == primary)
                {
                    monitor.is_primary = true;
                }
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
        if !arrangement_can_be_shown(&arrangement) {
            return;
        }
        if request.should_be_saved {
            save_gnome_monitor_configuration(&arrangement);
        }
        self.display_arrangement = Some(arrangement);
        self.display_arrangement_changed = true;
    }
}

fn send_arrangements_asked_for(
    service_output: impl std::io::Read,
    request_sender: Sender<ArrangementRequest>,
) {
    for line in BufReader::new(service_output).lines().map_while(Result::ok) {
        if let Some(request) = arrangement_request_from(&line) {
            let _ = request_sender.send(request);
        }
    }
}

pub fn serve_gnome_display_settings(
    loop_handle: &LoopHandle<'static, Desktop>,
    desktop: &mut Desktop,
) {
    let (request_sender, request_receiver) = channel::channel();
    let inserted = loop_handle.insert_source(request_receiver, |event, _, desktop| {
        if let ChannelEvent::Msg(request) = event {
            desktop.arrange_displays_as_gnome_settings_asked(request);
        }
    });
    if let Err(insert_error) = inserted {
        tracing::warn!("GNOME's Settings can't arrange displays: {insert_error}");
        return;
    }
    let mut service_command = Command::new("gjs");
    service_command
        .args(["-c", DISPLAY_CONFIG_SERVICE])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    end_with_the_compositor(&mut service_command);
    let mut service = match service_command.spawn() {
        Ok(service) => service,
        Err(spawn_error) => {
            tracing::warn!("GNOME's Settings can't arrange displays: {spawn_error}");
            return;
        }
    };
    let (Some(state_writer), Some(service_output)) = (service.stdin.take(), service.stdout.take())
    else {
        return;
    };
    desktop.gnome_display_settings = Some(GnomeDisplaySettings { state_writer });
    desktop.tell_gnome_settings_about_displays();
    std::thread::spawn(move || {
        send_arrangements_asked_for(service_output, request_sender);
        let _ = service.wait();
    });
}
