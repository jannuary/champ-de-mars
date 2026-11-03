import AstalBattery from 'gi://AstalBattery?version=0.1';
import AstalBluetooth from 'gi://AstalBluetooth?version=0.1';
import AstalNetwork from 'gi://AstalNetwork?version=0.1';
import Astal from 'gi://Astal?version=4.0';
import Gdk from 'gi://Gdk?version=4.0';
import Gio from 'gi://Gio?version=2.0';
import GLib from 'gi://GLib?version=2.0';
import Gtk from 'gi://Gtk?version=4.0';

const APPLICATION_ID = 'app.champdemars.panel';
const PIECE_NAMESPACE_PREFIX = 'champ-de-mars-panel';
const PIECE_TOP_MARGIN_PIXELS = 0;
const PIECE_SIDE_MARGIN_PIXELS = 6;
const CLOCK_FORMAT = '%a %b %d %H:%M';
const CLOCK_REFRESH_SECONDS = 1;
const VOLUME_REFRESH_SECONDS = 1;
const SINK = '@DEFAULT_AUDIO_SINK@';
const KEYBOARD_CONFIGURATION_PATH = '/etc/X11/xorg.conf.d/00-keyboard.conf';
const ENGLISH_LAYOUT = 'us';
const WORKSPACE_DOT_CLASS = 'workspace-dot';
const WORKSPACE_DOT_DIAMETER_PIXELS = 6;
const ACTIVE_WORKSPACE_WIDTH_PIXELS = 26;
const WORKSPACE_INDICATOR_HEIGHT_PIXELS = 8;
const WORKSPACE_INDICATOR_GAP_PIXELS = 6;
const ACTIVE_WORKSPACE_DOT_CLASS = 'workspace-dot-active';
const VOLUME_LOW_LEVEL = 0.33;
const VOLUME_HIGH_LEVEL = 0.66;
const WORKSPACE_HELPER = GLib.getenv('CHAMP_DE_MARS_WORKSPACES') ?? 'champ-de-mars-workspaces';
const STYLE_PATH = GLib.build_filenamev([GLib.path_get_dirname(import.meta.url.replace('file://', '')), 'style.css']);

const application = new Gtk.Application({ application_id: APPLICATION_ID });
const network = AstalNetwork.get_default();
const battery = AstalBattery.get_default();
const bluetooth = AstalBluetooth.get_default();
const workspaceBoxesByConnector = new Map();

function clockLabel() {
    const label = new Gtk.Label({ css_classes: ['panel-text'] });
    const refresh = () => label.set_label(GLib.DateTime.new_now_local().format(CLOCK_FORMAT));
    refresh();
    GLib.timeout_add_seconds(GLib.PRIORITY_DEFAULT, CLOCK_REFRESH_SECONDS, () => {
        refresh();
        return GLib.SOURCE_CONTINUE;
    });
    return label;
}

function keyboardLayoutLabel() {
    const configuration = new TextDecoder().decode(Gio.File.new_for_path(KEYBOARD_CONFIGURATION_PATH).load_contents(null)[1]);
    const layouts = configuration.match(/"XkbLayout"\s+"([^"]+)"/)?.[1].split(',') ?? [ENGLISH_LAYOUT];
    const layout = layouts[0];
    const text = layout === ENGLISH_LAYOUT ? 'EN' : layout.toUpperCase();
    return new Gtk.Label({ label: text, css_classes: ['panel-text'] });
}

function commandOutput(commandLine) {
    const [, standardOutput] = GLib.spawn_command_line_sync(commandLine);
    return new TextDecoder().decode(standardOutput).trim();
}

function volumeIcon() {
    const icon = new Gtk.Image({ css_classes: ['panel-icon'] });
    const refresh = () => {
        const output = commandOutput(`wpctl get-volume ${SINK}`);
        const level = parseFloat(output.match(/Volume:\s*([\d.]+)/)?.[1] ?? '0');
        const muted = output.includes('[MUTED]');
        let iconName = 'audio-volume-high-symbolic';
        if (muted || level === 0) iconName = 'audio-volume-muted-symbolic';
        else if (level < VOLUME_LOW_LEVEL) iconName = 'audio-volume-low-symbolic';
        else if (level < VOLUME_HIGH_LEVEL) iconName = 'audio-volume-medium-symbolic';
        icon.set_from_icon_name(iconName);
    };
    refresh();
    GLib.timeout_add_seconds(GLib.PRIORITY_DEFAULT, VOLUME_REFRESH_SECONDS, () => {
        refresh();
        return GLib.SOURCE_CONTINUE;
    });
    const click = new Gtk.GestureClick();
    click.connect('pressed', () => {
        GLib.spawn_command_line_async(`wpctl set-mute ${SINK} toggle`);
        refresh();
    });
    icon.add_controller(click);
    return icon;
}

function networkIcon() {
    const icon = new Gtk.Image({ css_classes: ['panel-icon'] });
    const refresh = () => {
        const connection = network.wifi?.enabled ? network.wifi : network.wired;
        icon.set_from_icon_name(connection?.icon_name ?? 'network-offline-symbolic');
    };
    refresh();
    network.connect('notify', refresh);
    return icon;
}

function batteryIcon() {
    const icon = new Gtk.Image({ css_classes: ['panel-icon'] });
    const refresh = () => {
        icon.set_visible(battery.is_present);
        icon.set_from_icon_name(battery.battery_icon_name ?? 'battery-missing-symbolic');
    };
    refresh();
    battery.connect('notify', refresh);
    return icon;
}

function bluetoothIcon() {
    const icon = new Gtk.Image({ css_classes: ['panel-icon'] });
    const refresh = () => {
        icon.set_from_icon_name(bluetooth.is_powered ? 'bluetooth-active-symbolic' : 'bluetooth-disabled-symbolic');
    };
    refresh();
    bluetooth.connect('notify', refresh);
    return icon;
}

function workspaceBox(connector) {
    const box = new Gtk.Box({ spacing: WORKSPACE_INDICATOR_GAP_PIXELS, valign: Gtk.Align.CENTER, css_classes: ['panel-workspaces'] });
    workspaceBoxesByConnector.set(connector, box);
    return box;
}

function updateWorkspaces(connector, count, activeIndex) {
    const box = workspaceBoxesByConnector.get(connector);
    if (!box) return;
    for (let child = box.get_first_child(); child; child = box.get_first_child()) box.remove(child);
    for (let index = 0; index < count; index++) {
        const isActive = index === activeIndex;
        const cell = new Gtk.Box({
            css_classes: [WORKSPACE_DOT_CLASS, ...(isActive ? [ACTIVE_WORKSPACE_DOT_CLASS] : [])],
            valign: Gtk.Align.CENTER,
        });
        cell.set_size_request(
            isActive ? ACTIVE_WORKSPACE_WIDTH_PIXELS : WORKSPACE_DOT_DIAMETER_PIXELS,
            isActive ? WORKSPACE_INDICATOR_HEIGHT_PIXELS : WORKSPACE_DOT_DIAMETER_PIXELS,
        );
        const click = new Gtk.GestureClick();
        click.connect('pressed', () => {
            GLib.spawn_async(null, [WORKSPACE_HELPER, 'activate', connector, String(index)], null, GLib.SpawnFlags.SEARCH_PATH, null);
        });
        cell.add_controller(click);
        box.append(cell);
    }
}

function watchWorkspaces() {
    const subprocess = Gio.Subprocess.new([WORKSPACE_HELPER], Gio.SubprocessFlags.STDOUT_PIPE);
    const lines = new Gio.DataInputStream({ base_stream: subprocess.get_stdout_pipe() });
    let pending = [];
    const readNextLine = () => {
        lines.read_line_async(GLib.PRIORITY_DEFAULT, null, (stream, result) => {
            const [line] = stream.read_line_finish_utf8(result);
            if (line === null) return;
            if (line === 'done') {
                pending.forEach(({ connector, count, active }) => updateWorkspaces(connector, count, active));
                pending = [];
            } else if (line.startsWith('workspaces ')) {
                const [, connector, count, active] = line.split(' ');
                pending.push({ connector, count: Number(count), active: Number(active) });
            }
            readNextLine();
        });
    };
    readNextLine();
}

function pieceWindow(gdkMonitor, namespace, anchor, children) {
    const box = new Gtk.Box({ spacing: 12, css_classes: ['panel-piece'] });
    children.forEach((child) => box.append(child));
    const window = new Astal.Window({
        application: application,
        namespace: `${PIECE_NAMESPACE_PREFIX}-${namespace}`,
        gdkmonitor: gdkMonitor,
        anchor: anchor,
        exclusivity: Astal.Exclusivity.IGNORE,
        layer: Astal.Layer.TOP,
        margin_top: PIECE_TOP_MARGIN_PIXELS,
        margin_left: anchor & Astal.WindowAnchor.LEFT ? PIECE_SIDE_MARGIN_PIXELS : 0,
        margin_right: anchor & Astal.WindowAnchor.RIGHT ? PIECE_SIDE_MARGIN_PIXELS : 0,
        child: box,
    });
    window.present();
    return window;
}

function monitorsOfDisplay() {
    const monitors = Gdk.Display.get_default().get_monitors();
    return Array.from({ length: monitors.get_n_items() }, (_, index) => monitors.get_item(index));
}

application.connect('activate', () => {
    monitorsOfDisplay().forEach((gdkMonitor, index) => {
        const connector = gdkMonitor.get_connector();
        pieceWindow(gdkMonitor, `left-${index}`, Astal.WindowAnchor.TOP | Astal.WindowAnchor.LEFT, [workspaceBox(connector)]);
        pieceWindow(gdkMonitor, `right-${index}`, Astal.WindowAnchor.TOP | Astal.WindowAnchor.RIGHT, [
            keyboardLayoutLabel(),
            bluetoothIcon(),
            networkIcon(),
            volumeIcon(),
            batteryIcon(),
            clockLabel(),
        ]);
    });
    watchWorkspaces();
    const provider = new Gtk.CssProvider();
    provider.load_from_path(STYLE_PATH);
    Gtk.StyleContext.add_provider_for_display(Gdk.Display.get_default(), provider, Gtk.STYLE_PROVIDER_PRIORITY_APPLICATION);
});

application.run([]);
