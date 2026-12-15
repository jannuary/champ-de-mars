import Astal from 'gi://Astal?version=4.0';
import Gio from 'gi://Gio?version=2.0';
import GioUnix from 'gi://GioUnix?version=2.0';
import GLib from 'gi://GLib?version=2.0';
import Gdk from 'gi://Gdk?version=4.0';
import Gtk from 'gi://Gtk?version=4.0';
import { SHOW_APP_GRID_LINE, createAppGrid, firstAppsOfTheGrid, miniatureTile, watchAppGridSources } from './app-grid.js';

const APPLICATION_ID = 'app.champdemars.dash';
const NAMESPACE = 'champ-de-mars-dash';
const BOTTOM_MARGIN_PIXELS = 12;
const ICON_SIZE_PIXELS = 48;
const APP_SPACING_PIXELS = 4;
const DESKTOP_FILE_SUFFIX = '.desktop';
const SHELL_SCHEMA = 'org.gnome.shell';
const FAVORITES_KEY = 'favorite-apps';
const FIELD_SEPARATOR = '\t';
const RUNNING_APPS_LINE_START = 'running';
const RUNNING_APPS_REFRESH_MILLISECONDS = 100;
const APP_GRID_OPENED_LINE = 'app grid opened';
const APP_GRID_CLOSED_LINE = 'app grid closed';
const CLOSE_APP_FOLDER_LINE = 'close app folder';
const APP_LIBRARY_NAME = 'Show Apps';
const PANEL_ONLY_ENVIRONMENT = ['LD_PRELOAD', 'LD_LIBRARY_PATH', 'GI_TYPELIB_PATH'];
const STYLE_PATH = GLib.build_filenamev([GLib.path_get_dirname(import.meta.url.replace('file://', '')), 'style.css']);

const application = new Gtk.Application({ application_id: APPLICATION_ID, flags: Gio.ApplicationFlags.NON_UNIQUE });
const shellSettings = Gio.SettingsSchemaSource.get_default().lookup(SHELL_SCHEMA, true)
    ? new Gio.Settings({ schema_id: SHELL_SCHEMA })
    : null;
const shownOnMonitors = new Map();
let runningApplicationIds = [];

function desktopFileOf(applicationId) {
    const candidates = [applicationId, applicationId.toLowerCase()].map((name) => name + DESKTOP_FILE_SUFFIX);
    return candidates.find((candidate) => GioUnix.DesktopAppInfo.new(candidate) !== null) ?? null;
}

function favoriteDesktopFiles() {
    const favorites = shellSettings?.get_strv(FAVORITES_KEY) ?? [];
    return favorites.filter((desktopFile) => GioUnix.DesktopAppInfo.new(desktopFile) !== null);
}

function runningApplicationIdOf(desktopFile) {
    return runningApplicationIds.find((applicationId) => desktopFileOf(applicationId) === desktopFile) ?? null;
}

function appLaunchContext() {
    const context = Gdk.Display.get_default().get_app_launch_context();
    // gjs needs these to load Astal and gtk4-layer-shell, but apps it starts
    // should inherit the session's own environment, not the panel's.
    PANEL_ONLY_ENVIRONMENT.forEach((variable) => context.unsetenv(variable));
    return context;
}

function activateOrLaunch(desktopFile, applicationIdIfRunning) {
    if (applicationIdIfRunning !== null) {
        print(['activate', encodeURIComponent(applicationIdIfRunning)].join(FIELD_SEPARATOR));
        return;
    }
    GioUnix.DesktopAppInfo.new(desktopFile).launch([], appLaunchContext());
    print('launched');
}

function appButton(desktopFile, applicationIdIfRunning) {
    const appInfo = GioUnix.DesktopAppInfo.new(desktopFile);
    const iconAndDot = new Gtk.Box({ orientation: Gtk.Orientation.VERTICAL });
    iconAndDot.append(new Gtk.Image({ gicon: appInfo.get_icon(), pixel_size: ICON_SIZE_PIXELS }));
    const runningDot = new Gtk.Box({ halign: Gtk.Align.CENTER, css_classes: ['dash-running-dot'] });
    runningDot.set_opacity(applicationIdIfRunning === null ? 0 : 1);
    iconAndDot.append(runningDot);
    const button = new Gtk.Button({ child: iconAndDot, css_classes: ['dash-app'], tooltip_text: appInfo.get_display_name() });
    button.connect('clicked', () => activateOrLaunch(desktopFile, applicationIdIfRunning));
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
    box.append(new Gtk.Separator({ orientation: Gtk.Orientation.VERTICAL, css_classes: ['dash-separator'] }));
    const libraryButton = appLibraryButton();
    box.append(libraryButton);
    return libraryButton;
}

function showAppsButtonBounds({ dashBox, button }, gdkMonitor) {
    if (button === null) return null;
    const [hasBounds, bounds] = button.compute_bounds(dashBox);
    if (!hasBounds) return null;
    const { width: monitorWidth, height: monitorHeight } = gdkMonitor.get_geometry();
    const dashWidth = dashBox.get_width();
    const dashHeight = dashBox.get_height();
    return {
        x: (monitorWidth - dashWidth) / 2 + bounds.get_x(),
        y: monitorHeight - BOTTOM_MARGIN_PIXELS - dashHeight + bounds.get_y(),
        width: bounds.get_width(),
        height: bounds.get_height(),
    };
}

function appLibraryButton() {
    const tile = miniatureTile(firstAppsOfTheGrid(), ICON_SIZE_PIXELS);
    const button = new Gtk.Button({ child: tile, css_classes: ['dash-app'], tooltip_text: APP_LIBRARY_NAME });
    button.connect('clicked', () => print(SHOW_APP_GRID_LINE));
    return button;
}

const gridLauncher = {
    isRunning: (desktopFile) => runningApplicationIdOf(desktopFile) !== null,
    activate: (desktopFile) => activateOrLaunch(desktopFile, runningApplicationIdOf(desktopFile)),
};

function forEachAppGrid(react) {
    shownOnMonitors.forEach(({ appGrid }) => react(appGrid));
}

function refillAppGrids() {
    forEachAppGrid((appGrid) => appGrid.refill());
}

function refillDashes() {
    shownOnMonitors.forEach(({ dashBox, source }) => {
        source.button = fillDash(dashBox);
    });
}

function followCompositor() {
    const reader = new Gio.DataInputStream({ base_stream: new GioUnix.InputStream({ fd: 0, close_fd: false }) });
    let pendingApplicationIds = null;
    const queueRunningApps = (applicationIds) => {
        if (pendingApplicationIds === null) {
            GLib.timeout_add(GLib.PRIORITY_DEFAULT, RUNNING_APPS_REFRESH_MILLISECONDS, () => {
                runningApplicationIds = pendingApplicationIds.map(decodeURIComponent);
                pendingApplicationIds = null;
                refillDashes();
                forEachAppGrid((appGrid) => appGrid.showRunning());
                return GLib.SOURCE_REMOVE;
            });
        }
        pendingApplicationIds = applicationIds;
    };
    const readNextLine = () => {
        reader.read_line_async(GLib.PRIORITY_DEFAULT, null, (stream, result) => {
            const [line] = stream.read_line_finish_utf8(result);
            if (line === null) {
                application.quit();
                return;
            }
            const [lineStart, ...applicationIds] = line.split(FIELD_SEPARATOR);
            if (lineStart === RUNNING_APPS_LINE_START) {
                queueRunningApps(applicationIds);
            }
            if (line === APP_GRID_OPENED_LINE) forEachAppGrid((appGrid) => appGrid.opened());
            if (line === APP_GRID_CLOSED_LINE) forEachAppGrid((appGrid) => appGrid.closed());
            if (line === CLOSE_APP_FOLDER_LINE) forEachAppGrid((appGrid) => appGrid.closeFolder());
            readNextLine();
        });
    };
    readNextLine();
}

function monitorsOfDisplay() {
    const monitors = Gdk.Display.get_default().get_monitors();
    return Array.from({ length: monitors.get_n_items() }, (_, index) => monitors.get_item(index));
}

function showOn(gdkMonitor) {
    const dashBox = new Gtk.Box({ spacing: APP_SPACING_PIXELS, margin_bottom: BOTTOM_MARGIN_PIXELS, css_classes: ['capture-chooser', 'dash'] });
    const dashWindow = new Astal.Window({
        application,
        namespace: NAMESPACE,
        gdkmonitor: gdkMonitor,
        anchor: Astal.WindowAnchor.BOTTOM,
        exclusivity: Astal.Exclusivity.IGNORE,
        layer: Astal.Layer.OVERLAY,
        child: dashBox,
    });
    dashWindow.present();
    const source = { dashBox, button: fillDash(dashBox) };
    const appGrid = createAppGrid(application, gdkMonitor, gridLauncher, () => showAppsButtonBounds(source, gdkMonitor));
    shownOnMonitors.set(gdkMonitor, { dashBox, dashWindow, appGrid, source });
}

function hideFrom(gdkMonitor) {
    const { dashWindow, appGrid } = shownOnMonitors.get(gdkMonitor);
    shownOnMonitors.delete(gdkMonitor);
    dashWindow.destroy();
    appGrid.destroy();
}

function showAgainAtNewSize(gdkMonitor) {
    if (!shownOnMonitors.has(gdkMonitor)) return;
    hideFrom(gdkMonitor);
    showOn(gdkMonitor);
}

function showOnEveryMonitor() {
    const monitors = monitorsOfDisplay();
    [...shownOnMonitors.keys()].filter((gdkMonitor) => !monitors.includes(gdkMonitor)).forEach(hideFrom);
    monitors.filter((gdkMonitor) => !shownOnMonitors.has(gdkMonitor)).forEach((gdkMonitor) => {
        showOn(gdkMonitor);
        gdkMonitor.connect('notify::geometry', () => showAgainAtNewSize(gdkMonitor));
    });
}

application.connect('activate', () => {
    const provider = new Gtk.CssProvider();
    provider.load_from_path(STYLE_PATH);
    Gtk.StyleContext.add_provider_for_display(Gdk.Display.get_default(), provider, Gtk.STYLE_PROVIDER_PRIORITY_APPLICATION);
    showOnEveryMonitor();
    Gdk.Display.get_default().get_monitors().connect('items-changed', showOnEveryMonitor);
    watchAppGridSources(() => {
        refillDashes();
        refillAppGrids();
    });
    shellSettings?.connect(`changed::${FAVORITES_KEY}`, refillDashes);
    application.hold();
    followCompositor();
});

application.run([]);
