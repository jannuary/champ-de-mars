use std::{
    io::{BufRead, BufReader},
    process::{Command, Stdio},
};

use smithay::reexports::calloop::{
    LoopHandle,
    channel::{self, Event as ChannelEvent, Sender},
};

use crate::{logind::end_with_the_compositor, state::Desktop};

const INHIBITED_LINE: &str = "inhibited";
const SCREEN_SAVER_SERVICE: &str = r#"
const Gio = imports.gi.Gio;
const GLib = imports.gi.GLib;
const GioUnix = imports.gi.GioUnix;
const serviceName = 'org.freedesktop.ScreenSaver';
const objectPaths = ['/org/freedesktop/ScreenSaver', '/ScreenSaver'];
const description = Gio.DBusNodeInfo.new_for_xml(`<node><interface name="org.freedesktop.ScreenSaver">
  <method name="Inhibit">
    <arg type="s" direction="in" name="application_name"/>
    <arg type="s" direction="in" name="reason_for_inhibit"/>
    <arg type="u" direction="out" name="cookie"/>
  </method>
  <method name="UnInhibit"><arg type="u" direction="in" name="cookie"/></method>
</interface></node>`).interfaces[0];
const standardOutput = new GioUnix.OutputStream({fd: 1, close_fd: false});
const callerOfCookie = new Map();
const watchOfCaller = new Map();
let nextCookie = 1;
let lastReport = '';

function report() {
    const state = callerOfCookie.size > 0 ? 'inhibited' : 'released';
    if (state === lastReport) return;
    lastReport = state;
    standardOutput.write_all(state + '\n', null);
}

function forgetCaller(connection, caller) {
    for (const [cookie, owner] of callerOfCookie) if (owner === caller) callerOfCookie.delete(cookie);
    const watch = watchOfCaller.get(caller);
    if (watch !== undefined) Gio.bus_unwatch_name(watch);
    watchOfCaller.delete(caller);
    report();
}

function handleCall(connection, caller, objectPath, interfaceName, method, parameters, invocation) {
    if (method === 'Inhibit') {
        const cookie = nextCookie++;
        callerOfCookie.set(cookie, caller);
        if (!watchOfCaller.has(caller)) {
            watchOfCaller.set(caller, Gio.bus_watch_name_on_connection(
                connection, caller, Gio.BusNameWatcherFlags.NONE, null, () => forgetCaller(connection, caller)));
        }
        invocation.return_value(new GLib.Variant('(u)', [cookie]));
        report();
        return;
    }
    const [cookie] = parameters.deep_unpack();
    const caller_of_cookie = callerOfCookie.get(cookie);
    callerOfCookie.delete(cookie);
    const callerHoldsNothingElse = ![...callerOfCookie.values()].includes(caller_of_cookie);
    if (caller_of_cookie !== undefined && callerHoldsNothingElse) forgetCaller(connection, caller_of_cookie);
    invocation.return_value(null);
    report();
}

const loop = new GLib.MainLoop(null, false);
Gio.bus_own_name(
    Gio.BusType.SESSION, serviceName, Gio.BusNameOwnerFlags.DO_NOT_QUEUE,
    connection => objectPaths.forEach(path => connection.register_object(path, description, handleCall, null, null)),
    null,
    () => loop.quit());
loop.run();
"#;

fn send_whether_apps_inhibit_idle(inhibited_sender: Sender<bool>) {
    let mut service_command = Command::new("gjs");
    service_command
        .args(["-c", SCREEN_SAVER_SERVICE])
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    end_with_the_compositor(&mut service_command);
    let mut service = match service_command.spawn() {
        Ok(service) => service,
        Err(spawn_error) => {
            tracing::warn!("apps can't hold off idling over D-Bus: {spawn_error}");
            return;
        }
    };
    let Some(service_output) = service.stdout.take() else {
        return;
    };
    for line in BufReader::new(service_output).lines().map_while(Result::ok) {
        let _ = inhibited_sender.send(line == INHIBITED_LINE);
    }
    let _ = inhibited_sender.send(false);
    match service.wait() {
        Ok(status) => tracing::warn!("apps can no longer hold off idling over D-Bus: {status}"),
        Err(wait_error) => {
            tracing::warn!("apps can no longer hold off idling over D-Bus: {wait_error}")
        }
    }
}

pub fn listen_for_apps_inhibiting_idle_over_dbus(loop_handle: &LoopHandle<'static, Desktop>) {
    let (inhibited_sender, inhibited_receiver) = channel::channel();
    let inserted = loop_handle.insert_source(inhibited_receiver, |event, _, desktop| {
        if let ChannelEvent::Msg(is_inhibited) = event {
            desktop.idle_is_inhibited_over_dbus = is_inhibited;
        }
    });
    if let Err(insert_error) = inserted {
        tracing::warn!("apps can't hold off idling over D-Bus: {insert_error}");
        return;
    }
    std::thread::spawn(move || send_whether_apps_inhibit_idle(inhibited_sender));
}
