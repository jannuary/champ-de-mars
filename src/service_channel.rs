use std::{
    io::{BufRead, BufReader},
    os::unix::net::UnixListener,
    path::PathBuf,
    process::{Command, Stdio},
    sync::Arc,
};

use smithay::reexports::calloop::{Interest, LoopHandle, Mode, PostAction, generic::Generic};

use crate::{
    graphical_session::run_session_command,
    logind::end_with_the_compositor,
    state::{ClientState, Desktop},
};

const NAME_OWNED_LINE: &str = "ready";
const GNOME_PORTAL_BACKEND_UNIT: &str = "xdg-desktop-portal-gnome.service";
const WAYLAND_SERVICE: &str = r#"
const Gio = imports.gi.Gio;
const GLib = imports.gi.GLib;
const GioUnix = imports.gi.GioUnix;
const serviceName = 'org.gnome.Mutter.ServiceChannel';
const socketPath = GLib.getenv('CHAMP_DE_MARS_SERVICE_CHANNEL_SOCKET');
const description = Gio.DBusNodeInfo.new_for_xml(`<node><interface name="org.gnome.Mutter.ServiceChannel">
  <method name="OpenWaylandServiceConnection">
    <arg type="u" direction="in" name="service_client_type"/>
    <arg type="h" direction="out" name="fd"/>
  </method>
</interface></node>`).interfaces[0];
const standardOutput = new GioUnix.OutputStream({fd: 1, close_fd: false});
function handleCall(connection, caller, objectPath, interfaceName, method, parameters, invocation) {
    const socket = Gio.Socket.new(
        Gio.SocketFamily.UNIX,
        Gio.SocketType.STREAM,
        Gio.SocketProtocol.DEFAULT);
    try {
        socket.connect(new Gio.UnixSocketAddress({path: socketPath}), null);
    } catch (error) {
        invocation.return_dbus_error('org.freedesktop.DBus.Error.Failed', error.message);
        return;
    }
    const fdList = new Gio.UnixFDList();
    const fdIndex = fdList.append(socket.get_fd());
    invocation.return_value_with_unix_fd_list(new GLib.Variant('(h)', [fdIndex]), fdList);
    socket.close(null);
}
const loop = new GLib.MainLoop(null, false);
Gio.bus_own_name(
    Gio.BusType.SESSION, serviceName, Gio.BusNameOwnerFlags.DO_NOT_QUEUE,
    connection => {
        connection.register_object('/org/gnome/Mutter/ServiceChannel', description, handleCall, null, null);
        standardOutput.write_all('ready\n', null);
    },
    null,
    () => loop.quit());
loop.run();
"#;

pub fn serve_wayland_connections(loop_handle: &LoopHandle<'static, Desktop>, socket_path: PathBuf) {
    let _ = std::fs::remove_file(&socket_path);
    let listener = match UnixListener::bind(&socket_path) {
        Ok(listener) => listener,
        Err(bind_error) => {
            tracing::warn!("GNOME portal dialogs can't open: {bind_error}");
            return;
        }
    };
    if let Err(nonblocking_error) = listener.set_nonblocking(true) {
        tracing::warn!("GNOME portal dialogs can't open: {nonblocking_error}");
        return;
    }
    let mut service_command = Command::new("gjs");
    service_command
        .args(["-c", WAYLAND_SERVICE])
        .env("CHAMP_DE_MARS_SERVICE_CHANNEL_SOCKET", &socket_path)
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    end_with_the_compositor(&mut service_command);
    let mut service = match service_command.spawn() {
        Ok(service) => service,
        Err(spawn_error) => {
            tracing::warn!("GNOME portal dialogs can't open: {spawn_error}");
            return;
        }
    };
    let inserted = loop_handle.insert_source(
        Generic::new(listener, Interest::READ, Mode::Level),
        |_, listener, desktop| {
            loop {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let inserted_client = desktop
                            .display_handle
                            .insert_client(stream, Arc::new(ClientState::default()));
                        if let Err(insert_error) = inserted_client {
                            tracing::warn!("portal dialog connection refused: {insert_error}");
                        }
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => break,
                    Err(accept_error) => {
                        tracing::warn!("portal dialog connection failed: {accept_error}");
                        break;
                    }
                }
            }
            Ok(PostAction::Continue)
        },
    );
    if let Err(insert_error) = inserted {
        tracing::warn!("GNOME portal dialogs can't open: {insert_error}");
        return;
    }
    let Some(service_output) = service.stdout.take() else {
        return;
    };
    std::thread::spawn(move || {
        for line in BufReader::new(service_output).lines().map_while(Result::ok) {
            if line == NAME_OWNED_LINE {
                run_session_command(
                    "systemctl",
                    &["--user", "restart", GNOME_PORTAL_BACKEND_UNIT],
                );
            }
        }
        let _ = service.wait();
    });
}
