import AstalBattery from 'gi://AstalBattery?version=0.1';
import AstalBluetooth from 'gi://AstalBluetooth?version=0.1';
import AstalNetwork from 'gi://AstalNetwork?version=0.1';
import Astal from 'gi://Astal?version=4.0';
import Gdk from 'gi://Gdk?version=4.0';
import Gio from 'gi://Gio?version=2.0';
import GLib from 'gi://GLib?version=2.0';
import Gtk from 'gi://Gtk?version=4.0';
import NM from 'gi://NM?version=1.0';
import Pango from 'gi://Pango?version=1.0';
import System from 'system';

import { Notifications } from './notifications.js';
import { createQuickSettings } from './quick-settings.js';
import { createNotificationPopups } from './notification-popups.js';
import { askCompositor } from './quick-settings-items.js';

const APPLICATION_ID = 'app.champdemars.panel';
const EXIT_STATUS_SYSTEMD_RESTARTS_THE_PANEL_AFTER = 1;
const PIECE_NAMESPACE_PREFIX = 'champ-de-mars-panel';
const PIECE_TOP_MARGIN_PIXELS = 0;
const RECORDING_INDICATOR_GAP_PIXELS = 6;
const CLOCK_DATE_FORMAT = '%a %b %-d';
const CLOCK_FORMAT_24H = '%H:%M';
const CLOCK_FORMAT_12H = '%-l:%M %p';
const CLOCK_REFRESH_SECONDS = 1;
const VOLUME_REFRESH_SECONDS = 1;
const SINK = '@DEFAULT_AUDIO_SINK@';
const VOLUME_SCROLL_STEP = '5%';
const MAXIMUM_VOLUME = '1.0';
const KEYBOARD_CONFIGURATION_PATH = '/etc/X11/xorg.conf.d/00-keyboard.conf';
const KEYBOARD_LAYOUT_STATE_PATH = GLib.build_filenamev([
    GLib.get_user_runtime_dir(),
    `champ-de-mars-${GLib.getenv('WAYLAND_DISPLAY')}.keyboard-layout`,
]);
const ENGLISH_LAYOUT = 'us';
const WORKSPACE_DOT_CLASS = 'workspace-dot';
const WORKSPACE_DOT_DIAMETER_PIXELS = 6;
const WORKSPACE_DOT_BASE_SIZE_PIXELS = 8;
const WORKSPACE_PILL_MULTIPLIER_FOR_FEW_WORKSPACES = 3.625;
const WORKSPACE_PILL_MULTIPLIER_FOR_SOME_WORKSPACES = 3.25;
const WORKSPACE_PILL_MULTIPLIER_FOR_MANY_WORKSPACES = 2.75;
const WORKSPACE_PILL_FEW_COUNT_MAXIMUM = 2;
const WORKSPACE_PILL_SOME_COUNT_MAXIMUM = 5;
const WORKSPACE_INDICATOR_GAP_PIXELS = 5;
const ACTIVE_WORKSPACE_DOT_CLASS = 'workspace-dot-active';
const STATUS_ICON_SIZE_PIXELS = 16;
const PANEL_BUTTON_PRESSED_CLASS = 'pressed';
const OVERVIEW_REQUEST = 'overview';
const VOLUME_LOW_LEVEL = 0.33;
const VOLUME_HIGH_LEVEL = 0.66;
const WORKSPACE_HELPER = GLib.getenv('CHAMP_DE_MARS_WORKSPACES') ?? 'champ-de-mars-workspaces';
const VPN_CONNECTION_TYPES = ['vpn', 'wireguard', 'tun'];
const STATUS_ICON_SPACING_PIXELS = 12;
const STYLE_PATH = GLib.build_filenamev([GLib.path_get_dirname(import.meta.url.replace('file://', '')), 'style.css']);
const ACCENT_FOREGROUND = '#ffffff';
const ACCENT_BACKGROUNDS = {
    blue: '#3584e4',
    teal: '#2190a4',
    green: '#3a944a',
    yellow: '#c88800',
    orange: '#ed5b00',
    red: '#e62d42',
    pink: '#d56199',
    purple: '#9141ac',
    slate: '#6f8396',
};

function followAccentColor(display) {
    const interfaceSettings = new Gio.Settings({ schema_id: 'org.gnome.desktop.interface' });
    const provider = new Gtk.CssProvider();
    const load = () => {
        const background = ACCENT_BACKGROUNDS[interfaceSettings.get_string('accent-color')] ?? ACCENT_BACKGROUNDS.blue;
        provider.load_from_string(`@define-color accent_bg_color ${background};\n@define-color accent_fg_color ${ACCENT_FOREGROUND};\n`);
    };
    load();
    interfaceSettings.connect('changed::accent-color', load);
    Gtk.StyleContext.add_provider_for_display(display, provider, Gtk.STYLE_PROVIDER_PRIORITY_APPLICATION);
}

const application = new Gtk.Application({ application_id: APPLICATION_ID });
const network = AstalNetwork.get_default();
const battery = AstalBattery.get_default();
const bluetooth = AstalBluetooth.get_default();
const workspaceBoxesByConnector = new Map();
const keyboardLayoutMonitors = [];

function recordingIndicator(monitor, index, statusButton) {
    const label = new Gtk.Label({ label: '●  00:00' });
    const indicator = new Gtk.Button({ child: label, css_classes: ['recording-pill'], tooltip_text: 'Stop screen recording' });
    const window = new Astal.Window({
        application,
        namespace: `champ-de-mars-recording-indicator-${index}`,
        gdkmonitor: monitor,
        anchor: Astal.WindowAnchor.TOP | Astal.WindowAnchor.RIGHT,
        exclusivity: Astal.Exclusivity.IGNORE,
        layer: Astal.Layer.OVERLAY,
        child: indicator,
    });
    let startedAt = null;
    function updatePosition() {
        window.set_margin_right(statusButton.get_allocated_width() + RECORDING_INDICATOR_GAP_PIXELS);
    }
    Gio.bus_watch_name(Gio.BusType.SESSION, 'app.champdemars.ScreenRecording', Gio.BusNameWatcherFlags.NONE,
        () => {
            startedAt = GLib.get_monotonic_time();
            label.set_label('●  00:00');
            updatePosition();
            window.present();
        },
        () => { startedAt = null; window.set_visible(false); });
    GLib.timeout_add_seconds(GLib.PRIORITY_DEFAULT, 1, () => {
        if (startedAt === null) return GLib.SOURCE_CONTINUE;
        const seconds = Math.floor((GLib.get_monotonic_time() - startedAt) / GLib.USEC_PER_SEC);
        label.set_label(`●  ${String(Math.floor(seconds / 60)).padStart(2, '0')}:${String(seconds % 60).padStart(2, '0')}`);
        updatePosition();
        return GLib.SOURCE_CONTINUE;
    });
    indicator.connect('clicked', () => {
        Gio.DBus.session.call('app.champdemars.ScreenRecording', '/app/champdemars/ScreenRecording',
            'app.champdemars.ScreenRecording', 'Stop', null, null, Gio.DBusCallFlags.NONE, -1, null, null);
    });
}

function clockLabel() {
    const label = new Gtk.Label({ css_classes: ['panel-text'] });
    const attributes = new Pango.AttrList();
    attributes.insert(Pango.attr_font_features_new('tnum=1'));
    label.set_attributes(attributes);
    const interfaceSettings = new Gio.Settings({ schema_id: 'org.gnome.desktop.interface' });
    const refresh = () => {
        const timeFormat = interfaceSettings.get_string('clock-format') === '12h' ? CLOCK_FORMAT_12H : CLOCK_FORMAT_24H;
        const format = interfaceSettings.get_boolean('clock-show-date') ? `${CLOCK_DATE_FORMAT} ${timeFormat}` : timeFormat;
        label.set_label(GLib.DateTime.new_now_local().format(format));
    };
    refresh();
    interfaceSettings.connect('changed::clock-format', refresh);
    interfaceSettings.connect('changed::clock-show-date', refresh);
    GLib.timeout_add_seconds(GLib.PRIORITY_DEFAULT, CLOCK_REFRESH_SECONDS, () => {
        refresh();
        return GLib.SOURCE_CONTINUE;
    });
    return label;
}

function fileText(path) {
    try {
        return new TextDecoder().decode(Gio.File.new_for_path(path).load_contents(null)[1]);
    } catch {
        return '';
    }
}

function keyboardLayoutLabel() {
    const layouts = fileText(KEYBOARD_CONFIGURATION_PATH).match(/"XkbLayout"\s+"([^"]+)"/)?.[1].split(',') ?? [ENGLISH_LAYOUT];
    const label = new Gtk.Label({ css_classes: ['panel-text'] });
    const refresh = () => {
        const layout = layouts[parseInt(fileText(KEYBOARD_LAYOUT_STATE_PATH)) || 0] ?? ENGLISH_LAYOUT;
        label.set_label(layout === ENGLISH_LAYOUT ? 'EN' : layout.toUpperCase());
    };
    refresh();
    const monitor = Gio.File.new_for_path(KEYBOARD_LAYOUT_STATE_PATH).monitor_file(Gio.FileMonitorFlags.NONE, null);
    monitor.connect('changed', refresh);
    keyboardLayoutMonitors.push(monitor);
    return label;
}

function commandOutput(argumentsList, callback) {
    try {
        const process = Gio.Subprocess.new(argumentsList, Gio.SubprocessFlags.STDOUT_PIPE | Gio.SubprocessFlags.STDERR_SILENCE);
        process.communicate_utf8_async(null, null, (_process, result) => {
            let text = '';
            try {
                text = process.communicate_utf8_finish(result)[1]?.trim() ?? '';
            } catch (_) {}
            callback(text);
        });
    } catch (_) {
        callback('');
    }
}

function volumeIcon() {
    const icon = new Gtk.Image({ css_classes: ['panel-icon'], pixel_size: STATUS_ICON_SIZE_PIXELS });
    let reading = false;
    const showVolume = (output) => {
        reading = false;
        const level = parseFloat(output.match(/Volume:\s*([\d.]+)/)?.[1] ?? '0');
        const muted = output.includes('[MUTED]');
        let iconName = 'audio-volume-high-symbolic';
        if (muted || level === 0) iconName = 'audio-volume-muted-symbolic';
        else if (level < VOLUME_LOW_LEVEL) iconName = 'audio-volume-low-symbolic';
        else if (level < VOLUME_HIGH_LEVEL) iconName = 'audio-volume-medium-symbolic';
        icon.set_from_icon_name(iconName);
    };
    const refresh = () => {
        if (reading) return;
        reading = true;
        commandOutput(['wpctl', 'get-volume', SINK], showVolume);
    };
    refresh();
    GLib.timeout_add_seconds(GLib.PRIORITY_DEFAULT, VOLUME_REFRESH_SECONDS, () => {
        refresh();
        return GLib.SOURCE_CONTINUE;
    });
    return icon;
}

function vpnIsUp(activeConnections) {
    return activeConnections.some((active) => (
        active.get_state() === NM.ActiveConnectionState.ACTIVATED
        && VPN_CONNECTION_TYPES.includes(active.get_connection()?.get_connection_type())
    ));
}

function networkIcon() {
    const connectionIcon = new Gtk.Image({ css_classes: ['panel-icon'], pixel_size: STATUS_ICON_SIZE_PIXELS });
    const vpnIcon = new Gtk.Image({
        icon_name: 'network-vpn-symbolic',
        css_classes: ['panel-icon'],
        pixel_size: STATUS_ICON_SIZE_PIXELS,
        tooltip_text: 'VPN',
        visible: false,
    });
    const icon = new Gtk.Box({ spacing: STATUS_ICON_SPACING_PIXELS });
    icon.append(connectionIcon);
    icon.append(vpnIcon);

    const stateHandlers = new Map();
    const refresh = () => {
        const connection = network.wifi?.enabled ? network.wifi : network.wired;
        connectionIcon.set_from_icon_name(connection?.icon_name ?? 'network-offline-symbolic');
        const activeConnections = network.client.get_active_connections();
        vpnIcon.set_visible(vpnIsUp(activeConnections));
        for (const active of activeConnections) {
            if (stateHandlers.has(active.get_path())) continue;
            stateHandlers.set(active.get_path(), { active, handler: active.connect('notify::state', refresh) });
        }
        for (const [path, watched] of stateHandlers) {
            if (activeConnections.some((active) => active.get_path() === path)) continue;
            watched.active.disconnect(watched.handler);
            stateHandlers.delete(path);
        }
    };
    refresh();
    network.connect('notify', refresh);
    network.client.connect('notify::active-connections', refresh);
    return icon;
}

function batteryIcon() {
    const icon = new Gtk.Image({ css_classes: ['panel-icon'], pixel_size: STATUS_ICON_SIZE_PIXELS });
    const refresh = () => {
        icon.set_visible(battery.is_present);
        icon.set_from_icon_name(battery.battery_icon_name ?? 'battery-missing-symbolic');
    };
    refresh();
    battery.connect('notify', refresh);
    return icon;
}

function bluetoothIcon() {
    const icon = new Gtk.Image({ css_classes: ['panel-icon'], pixel_size: STATUS_ICON_SIZE_PIXELS });
    const refresh = () => {
        icon.set_from_icon_name(bluetooth.is_powered ? 'bluetooth-active-symbolic' : 'bluetooth-disabled-symbolic');
    };
    refresh();
    bluetooth.connect('notify', refresh);
    return icon;
}

const ANIMATION_DURATION_MICROSECONDS = 250_000;
const ANIMATION_FRAME_MILLISECONDS = 16;
const MICROSECONDS_PER_MILLISECOND = 1000;

function easeOutCubic(progress) {
    return 1 - Math.pow(1 - progress, 3);
}

function activateWorkspace(connector, index) {
    GLib.spawn_async(null, [WORKSPACE_HELPER, 'activate', connector, String(index)], null, GLib.SpawnFlags.SEARCH_PATH, null);
}

function dotIndexAt(entry, x, y) {
    return entry.cells.findIndex((cell) => {
        if (cell.removing) return false;
        const [inside, dotX, dotY] = entry.root.translate_coordinates(cell.widget, x, y);
        const allocation = cell.widget.get_allocation();
        return inside && dotX >= 0 && dotY >= 0 && dotX < allocation.width && dotY < allocation.height;
    });
}

function workspaceBox(connector) {
    const box = new Gtk.Box({ spacing: WORKSPACE_INDICATOR_GAP_PIXELS, valign: Gtk.Align.CENTER, css_classes: ['panel-workspaces'] });
    const root = new Gtk.Box({ css_classes: ['panel-button'] });
    root.append(box);
    const entry = { root, box, cells: [], count: 0, activeIndex: 0 };
    workspaceBoxesByConnector.set(connector, entry);

    const click = new Gtk.GestureClick();
    click.connect('pressed', (_gesture, _pressCount, x, y) => {
        root.add_css_class(PANEL_BUTTON_PRESSED_CLASS);
        const index = dotIndexAt(entry, x, y);
        if (index >= 0) activateWorkspace(connector, index);
        else askCompositor(OVERVIEW_REQUEST);
    });
    click.connect('released', () => root.remove_css_class(PANEL_BUTTON_PRESSED_CLASS));
    root.add_controller(click);

    const scroll = new Gtk.EventControllerScroll({ flags: Gtk.EventControllerScrollFlags.VERTICAL });
    scroll.connect('scroll', (_controller, _horizontal, vertical) => {
        const target = GLib.clamp(entry.activeIndex + (vertical > 0 ? 1 : -1), 0, Math.max(0, entry.count - 1));
        if (target !== entry.activeIndex) activateWorkspace(connector, target);
        return true;
    });
    root.add_controller(scroll);
    return root;
}

function targetSize(isActive, workspaceCount) {
    if (!isActive) {
        return { width: WORKSPACE_DOT_DIAMETER_PIXELS, height: WORKSPACE_DOT_DIAMETER_PIXELS };
    }
    const multiplier = workspaceCount <= WORKSPACE_PILL_FEW_COUNT_MAXIMUM
        ? WORKSPACE_PILL_MULTIPLIER_FOR_FEW_WORKSPACES
        : workspaceCount <= WORKSPACE_PILL_SOME_COUNT_MAXIMUM
            ? WORKSPACE_PILL_MULTIPLIER_FOR_SOME_WORKSPACES
            : WORKSPACE_PILL_MULTIPLIER_FOR_MANY_WORKSPACES;
    return {
        width: Math.round(WORKSPACE_DOT_BASE_SIZE_PIXELS * multiplier),
        height: WORKSPACE_DOT_BASE_SIZE_PIXELS,
    };
}

function animateCell(cell, toWidth, toOpacity, onDone) {
    if (cell.animationTimer) GLib.source_remove(cell.animationTimer);
    const fromWidth = cell.width;
    const fromOpacity = cell.widget.get_opacity();
    const startTime = GLib.get_monotonic_time();
    cell.animationTimer = GLib.timeout_add(GLib.PRIORITY_DEFAULT, ANIMATION_FRAME_MILLISECONDS, () => {
        const progress = Math.min(1, (GLib.get_monotonic_time() - startTime) / ANIMATION_DURATION_MICROSECONDS);
        const eased = easeOutCubic(progress);
        cell.width = fromWidth + (toWidth - fromWidth) * eased;
        cell.widget.set_size_request(Math.round(cell.width), cell.height);
        cell.widget.set_opacity(fromOpacity + (toOpacity - fromOpacity) * eased);
        if (progress < 1) return GLib.SOURCE_CONTINUE;
        cell.animationTimer = null;
        if (onDone) onDone();
        return GLib.SOURCE_REMOVE;
    });
}

function createCell(box, cells) {
    const widget = new Gtk.Box({ css_classes: [WORKSPACE_DOT_CLASS], valign: Gtk.Align.CENTER });
    const cell = { widget, width: 0, height: WORKSPACE_DOT_DIAMETER_PIXELS, animationTimer: null, removing: false };
    widget.set_size_request(0, cell.height);
    widget.set_opacity(0);
    box.append(widget);
    cells.push(cell);
    return cell;
}

function updateWorkspaces(connector, count, activeIndex) {
    const entry = workspaceBoxesByConnector.get(connector);
    if (!entry) return;
    entry.count = count;
    entry.activeIndex = activeIndex;
    const { box, cells } = entry;
    for (let index = 0; index < Math.max(count, cells.length); index++) {
        if (index < count) {
            const isActive = index === activeIndex;
            let cell = cells[index];
            if (!cell || cell.removing) cell = createCell(box, cells);
            const { width, height } = targetSize(isActive, count);
            cell.height = height;
            cell.widget.set_css_classes(isActive ? [WORKSPACE_DOT_CLASS, ACTIVE_WORKSPACE_DOT_CLASS] : [WORKSPACE_DOT_CLASS]);
            if (cell.width !== width || cell.animationTimer || cell.widget.get_opacity() !== 1) {
                animateCell(cell, width, 1);
            }
        } else if (cells[index] && !cells[index].removing) {
            const cell = cells[index];
            cell.removing = true;
            animateCell(cell, 0, 0, () => {
                box.remove(cell.widget);
                cells.splice(cells.indexOf(cell), 1);
            });
        }
    }
}

function watchWorkspaces() {
    let subprocess;
    try {
        subprocess = Gio.Subprocess.new([WORKSPACE_HELPER], Gio.SubprocessFlags.STDOUT_PIPE);
    } catch (error) {
        // The dots are optional; a missing helper must not take the rest of the panel with it.
        logError(error);
        return;
    }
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
    const pieceClasses = ['panel-piece'];
    if (anchor & Astal.WindowAnchor.RIGHT) pieceClasses.push('panel-piece-right');
    const box = new Gtk.Box({ spacing: 12, css_classes: pieceClasses });
    children.forEach((child) => box.append(child));
    const window = new Astal.Window({
        application: application,
        namespace: `${PIECE_NAMESPACE_PREFIX}-${namespace}`,
        gdkmonitor: gdkMonitor,
        anchor: anchor,
        exclusivity: Astal.Exclusivity.IGNORE,
        layer: Astal.Layer.TOP,
        margin_top: PIECE_TOP_MARGIN_PIXELS,
        margin_right: 0,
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
    const display = Gdk.Display.get_default();
    // Load the theme before anything that can fail, so a missing helper doesn't leave the
    // whole panel looking like plain GTK windows.
    followAccentColor(display);
    const provider = new Gtk.CssProvider();
    provider.load_from_path(STYLE_PATH);
    Gtk.StyleContext.add_provider_for_display(display, provider, Gtk.STYLE_PROVIDER_PRIORITY_APPLICATION);
    const notifications = new Notifications();
    const monitors = monitorsOfDisplay();
    if (monitors.length > 0) createNotificationPopups(application, monitors[0], notifications);
    monitors.forEach((gdkMonitor, index) => {
        const connector = gdkMonitor.get_connector();
        pieceWindow(gdkMonitor, `left-${index}`, Astal.WindowAnchor.TOP | Astal.WindowAnchor.LEFT, [workspaceBox(connector)]);
        const status = new Gtk.Box({ spacing: STATUS_ICON_SPACING_PIXELS, css_classes: ['panel-status'] });
        [keyboardLayoutLabel(), bluetoothIcon(), networkIcon(), volumeIcon(), batteryIcon()].forEach((item) => status.append(item));
        const notificationCount = new Gtk.Label({ css_classes: ['notification-count'] });
        notifications.subscribe(() => {
            notificationCount.set_visible(notifications.items.length > 0);
            notificationCount.set_label(String(notifications.items.length));
        });
        status.append(notificationCount);
        status.append(clockLabel());
        const statusButton = new Gtk.Button({ child: status, css_classes: ['panel-button'] });
        const menu = createQuickSettings(application, gdkMonitor, index, statusButton, notifications, network, bluetooth, battery);
        statusButton.connect('clicked', () => menu.toggle());
        const volumeScroll = new Gtk.EventControllerScroll({ flags: Gtk.EventControllerScrollFlags.VERTICAL });
        volumeScroll.connect('scroll', (_controller, _horizontal, vertical) => {
            const change = vertical < 0 ? `${VOLUME_SCROLL_STEP}+` : `${VOLUME_SCROLL_STEP}-`;
            GLib.spawn_async(null, ['wpctl', 'set-volume', '-l', MAXIMUM_VOLUME, SINK, change], null, GLib.SpawnFlags.SEARCH_PATH, null);
            return true;
        });
        statusButton.add_controller(volumeScroll);
        pieceWindow(gdkMonitor, `right-${index}`, Astal.WindowAnchor.TOP | Astal.WindowAnchor.RIGHT, [statusButton]);
        recordingIndicator(gdkMonitor, index, statusButton);
    });
    watchWorkspaces();
    display.get_monitors().connect('items-changed', () => System.exit(EXIT_STATUS_SYSTEMD_RESTARTS_THE_PANEL_AFTER));
});

application.run([]);
