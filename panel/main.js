import Astal from 'gi://Astal?version=4.0';
import AstalBattery from 'gi://AstalBattery?version=0.1';
import AstalNetwork from 'gi://AstalNetwork?version=0.1';
import Gdk from 'gi://Gdk?version=4.0';
import Gio from 'gi://Gio?version=2.0';
import GLib from 'gi://GLib?version=2.0';
import Gtk from 'gi://Gtk?version=4.0';

const APPLICATION_ID = 'app.champdemars.panel';
const PIECE_NAMESPACE_PREFIX = 'champ-de-mars-panel';
const PIECE_TOP_MARGIN_PIXELS = 3;
const PIECE_SIDE_MARGIN_PIXELS = 6;
const CLOCK_FORMAT = '%a %b %d %H:%M';
const CLOCK_REFRESH_SECONDS = 1;
const STYLE_PATH = GLib.build_filenamev([GLib.path_get_dirname(import.meta.url.replace('file://', '')), 'style.css']);

const application = new Gtk.Application({ application_id: APPLICATION_ID });
const network = AstalNetwork.Network.get_default();
const battery = AstalBattery.get_default();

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
        pieceWindow(gdkMonitor, `left-${index}`, Astal.WindowAnchor.TOP | Astal.WindowAnchor.LEFT, [clockLabel()]);
        pieceWindow(gdkMonitor, `right-${index}`, Astal.WindowAnchor.TOP | Astal.WindowAnchor.RIGHT, [
            networkIcon(),
            batteryIcon(),
            clockLabel(),
        ]);
    });
    const provider = new Gtk.CssProvider();
    provider.load_from_path(STYLE_PATH);
    Gtk.StyleContext.add_provider_for_display(Gdk.Display.get_default(), provider, Gtk.STYLE_PROVIDER_PRIORITY_APPLICATION);
});

application.run([]);
