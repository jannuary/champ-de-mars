import Astal from 'gi://Astal?version=4.0';
import Gio from 'gi://Gio?version=2.0';
import GioUnix from 'gi://GioUnix?version=2.0';
import GLib from 'gi://GLib?version=2.0';
import Gdk from 'gi://Gdk?version=4.0';
import Gtk from 'gi://Gtk?version=4.0';

const APPLICATION_ID = 'app.champdemars.dash';
const NAMESPACE = 'champ-de-mars-dash';
const BOTTOM_MARGIN_PIXELS = 12;
const ICON_SIZE_PIXELS = 48;
const APP_SPACING_PIXELS = 4;
const OVERVIEW_TRANSITION_MILLISECONDS = 300;
const HIDDEN_DASH_CLASS = 'dash-hidden';
const DESKTOP_FILE_SUFFIX = '.desktop';
const SHELL_SCHEMA = 'org.gnome.shell';
const FAVORITES_KEY = 'favorite-apps';
const FIELD_SEPARATOR = '\t';
const OVERVIEW_OPENED_LINE = 'overview open';
const OVERVIEW_CLOSED_LINE = 'overview closed';
const RUNNING_APPS_LINE_START = 'running';
const STYLE_PATH = GLib.build_filenamev([GLib.path_get_dirname(import.meta.url.replace('file://', '')), 'style.css']);

const application = new Gtk.Application({ application_id: APPLICATION_ID, flags: Gio.ApplicationFlags.NON_UNIQUE });
const shellSettings = Gio.SettingsSchemaSource.get_default().lookup(SHELL_SCHEMA, true)
    ? new Gio.Settings({ schema_id: SHELL_SCHEMA })
    : null;
const dashes = [];
let runningApplicationIds = [];

function desktopFileOf(applicationId) {
    const candidates = [applicationId, applicationId.toLowerCase()].map((name) => name + DESKTOP_FILE_SUFFIX);
    return candidates.find((candidate) => GioUnix.DesktopAppInfo.new(candidate) !== null) ?? null;
}

function favoriteDesktopFiles() {
    const favorites = shellSettings?.get_strv(FAVORITES_KEY) ?? [];
    return favorites.filter((desktopFile) => GioUnix.DesktopAppInfo.new(desktopFile) !== null);
}

function appButton(desktopFile, applicationIdIfRunning) {
    const appInfo = GioUnix.DesktopAppInfo.new(desktopFile);
    const content = new Gtk.Box({ orientation: Gtk.Orientation.VERTICAL });
    content.append(new Gtk.Image({ gicon: appInfo.get_icon(), pixel_size: ICON_SIZE_PIXELS }));
    const runningDot = new Gtk.Box({ halign: Gtk.Align.CENTER, css_classes: ['dash-running-dot'] });
    runningDot.set_opacity(applicationIdIfRunning === null ? 0 : 1);
    content.append(runningDot);
    const button = new Gtk.Button({ child: content, css_classes: ['dash-app'], tooltip_text: appInfo.get_display_name() });
    button.connect('clicked', () => {
        if (applicationIdIfRunning !== null) {
            print(['activate', applicationIdIfRunning].join(FIELD_SEPARATOR));
            return;
        }
        appInfo.launch([], Gdk.Display.get_default().get_app_launch_context());
        print('launched');
    });
    return button;
}

function fillDash(box) {
    let child = box.get_first_child();
    while (child !== null) {
        box.remove(child);
        child = box.get_first_child();
    }
    const runningByDesktopFile = new Map();
    runningApplicationIds.forEach((applicationId) => {
        const desktopFile = desktopFileOf(applicationId);
        if (desktopFile !== null && !runningByDesktopFile.has(desktopFile)) runningByDesktopFile.set(desktopFile, applicationId);
    });
    const favorites = favoriteDesktopFiles();
    favorites.forEach((desktopFile) => box.append(appButton(desktopFile, runningByDesktopFile.get(desktopFile) ?? null)));
    const runningOnly = [...runningByDesktopFile].filter(([desktopFile]) => !favorites.includes(desktopFile));
    if (favorites.length > 0 && runningOnly.length > 0) box.append(new Gtk.Separator({ orientation: Gtk.Orientation.VERTICAL, css_classes: ['dash-separator'] }));
    runningOnly.forEach(([desktopFile, applicationId]) => box.append(appButton(desktopFile, applicationId)));
}

function refillDashes() {
    dashes.forEach(({ box }) => fillDash(box));
}

function showDash(dash) {
    if (dash.hiding !== null) GLib.source_remove(dash.hiding);
    dash.hiding = null;
    dash.window.present();
    dash.box.add_tick_callback(() => {
        dash.box.remove_css_class(HIDDEN_DASH_CLASS);
        return GLib.SOURCE_REMOVE;
    });
}

function hideDash(dash) {
    if (dash.hiding !== null) return;
    dash.box.add_css_class(HIDDEN_DASH_CLASS);
    dash.hiding = GLib.timeout_add(GLib.PRIORITY_DEFAULT, OVERVIEW_TRANSITION_MILLISECONDS, () => {
        dash.hiding = null;
        dash.window.set_visible(false);
        return GLib.SOURCE_REMOVE;
    });
}

function followCompositor() {
    const reader = new Gio.DataInputStream({ base_stream: new GioUnix.InputStream({ fd: 0, close_fd: false }) });
    const readNextLine = () => {
        reader.read_line_async(GLib.PRIORITY_DEFAULT, null, (stream, result) => {
            const [line] = stream.read_line_finish_utf8(result);
            if (line === null) {
                application.quit();
                return;
            }
            if (line === OVERVIEW_OPENED_LINE) dashes.forEach(showDash);
            if (line === OVERVIEW_CLOSED_LINE) dashes.forEach(hideDash);
            const [lineStart, ...applicationIds] = line.split(FIELD_SEPARATOR);
            if (lineStart === RUNNING_APPS_LINE_START) {
                runningApplicationIds = applicationIds;
                refillDashes();
            }
            readNextLine();
        });
    };
    readNextLine();
}

function monitorsOfDisplay() {
    const monitors = Gdk.Display.get_default().get_monitors();
    return Array.from({ length: monitors.get_n_items() }, (_, index) => monitors.get_item(index));
}

application.connect('activate', () => {
    const provider = new Gtk.CssProvider();
    provider.load_from_path(STYLE_PATH);
    Gtk.StyleContext.add_provider_for_display(Gdk.Display.get_default(), provider, Gtk.STYLE_PROVIDER_PRIORITY_APPLICATION);
    monitorsOfDisplay().forEach((gdkMonitor) => {
        const box = new Gtk.Box({ spacing: APP_SPACING_PIXELS, margin_bottom: BOTTOM_MARGIN_PIXELS, css_classes: ['capture-chooser', 'dash', HIDDEN_DASH_CLASS] });
        const window = new Astal.Window({
            application,
            namespace: NAMESPACE,
            gdkmonitor: gdkMonitor,
            anchor: Astal.WindowAnchor.BOTTOM,
            exclusivity: Astal.Exclusivity.IGNORE,
            layer: Astal.Layer.OVERLAY,
            child: box,
        });
        dashes.push({ window, box, hiding: null });
    });
    refillDashes();
    shellSettings?.connect(`changed::${FAVORITES_KEY}`, refillDashes);
    application.hold();
    followCompositor();
});

application.run([]);
