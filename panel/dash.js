import Astal from 'gi://Astal?version=4.0';
import Gio from 'gi://Gio?version=2.0';
import GioUnix from 'gi://GioUnix?version=2.0';
import GLib from 'gi://GLib?version=2.0';
import Gdk from 'gi://Gdk?version=4.0';
import Gtk from 'gi://Gtk?version=4.0';
import { SHOW_APP_GRID_LINE, createAppGrid, firstAppsOfTheGrid, miniatureTile, watchAppGridSources } from './app-grid.js';
import { DragManager, createDragOverlay } from './dnd.js';

const APPLICATION_ID = 'app.champdemars.dash';
const NAMESPACE = 'champ-de-mars-dash';
const BOTTOM_MARGIN_PIXELS = 12;
const ICON_SIZE_PIXELS = 64;
const APP_SPACING_PIXELS = 12;
const DESKTOP_FILE_SUFFIX = '.desktop';
const SHELL_SCHEMA = 'org.gnome.shell';
const FAVORITES_KEY = 'favorite-apps';
const FIELD_SEPARATOR = '\t';
const RUNNING_APPS_LINE_START = 'running';
const POINTER_LINE_START = 'pointer';
const SWIPE_LINE_START = 'swipe';
const RUNNING_APPS_REFRESH_MILLISECONDS = 100;
const APP_GRID_OPENED_LINE = 'app grid opened';
const APP_GRID_CLOSED_LINE = 'app grid closed';
const CLOSE_APP_FOLDER_LINE = 'close app folder';
const APP_LIBRARY_NAME = 'Show Apps';
const DASH_DRAG_SUPPRESS_CLICK_MICROSECONDS = 250_000;
const DASH_DRAG_START_THRESHOLD_PIXELS = 8;
const PANEL_ONLY_ENVIRONMENT = ['LD_PRELOAD', 'LD_LIBRARY_PATH', 'GI_TYPELIB_PATH'];
const STYLE_PATH = GLib.build_filenamev([GLib.path_get_dirname(import.meta.url.replace('file://', '')), 'style.css']);

const application = new Gtk.Application({ application_id: APPLICATION_ID, flags: Gio.ApplicationFlags.NON_UNIQUE });
const shellSettings = Gio.SettingsSchemaSource.get_default().lookup(SHELL_SCHEMA, true)
    ? new Gio.Settings({ schema_id: SHELL_SCHEMA })
    : null;
const shownOnMonitors = new Map();
let runningApplicationIds = [];
let suppressDashClickUntil = 0;
let pendingRefresh = false;
const dnd = new DragManager({
    onSettled: refreshAfterDrag,
    onDragStateChange: (active) => print(active ? 'drag active' : 'drag inactive'),
});

function suppressDashClicks() {
    suppressDashClickUntil = GLib.get_monotonic_time() + DASH_DRAG_SUPPRESS_CLICK_MICROSECONDS;
}

function dashClicksAreSuppressed() {
    return GLib.get_monotonic_time() < suppressDashClickUntil;
}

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
    button.connect('clicked', () => {
        if (dashClicksAreSuppressed()) return;
        activateOrLaunch(desktopFile, applicationIdIfRunning);
    });
    return button;
}

function fillDash(box, record) {
    let child = box.get_first_child();
    while (child !== null) {
        box.remove(child);
        child = box.get_first_child();
    }
    record.dashItems = new Map();
    record.dragPlaceholder = null;
    record.dragPlaceholderPosition = -1;
    record.dragHover = null;
    record.favoriteSeparator = null;
    record.trailingSeparator = null;
    const runningByDesktopFile = new Map();
    runningApplicationIds.forEach((applicationId) => {
        const desktopFile = desktopFileOf(applicationId);
        if (desktopFile !== null && !runningByDesktopFile.has(desktopFile)) runningByDesktopFile.set(desktopFile, applicationId);
    });
    const appendItem = (desktopFile, applicationIdIfRunning, isFavorite) => {
        const button = appButton(desktopFile, applicationIdIfRunning);
        record.dashItems.set(button, { desktopFile, isFavorite });
        box.append(button);
    };
    const favorites = favoriteDesktopFiles();
    favorites.forEach((desktopFile) => appendItem(desktopFile, runningByDesktopFile.get(desktopFile) ?? null, true));
    const runningOnly = [...runningByDesktopFile].filter(([desktopFile]) => !favorites.includes(desktopFile));
    if (favorites.length > 0 && runningOnly.length > 0) {
        record.favoriteSeparator = new Gtk.Separator({ orientation: Gtk.Orientation.VERTICAL, valign: Gtk.Align.CENTER, css_classes: ['dash-separator'] });
        box.append(record.favoriteSeparator);
    }
    runningOnly.forEach(([desktopFile, applicationId]) => appendItem(desktopFile, applicationId, false));
    record.trailingSeparator = new Gtk.Separator({ orientation: Gtk.Orientation.VERTICAL, valign: Gtk.Align.CENTER, css_classes: ['dash-separator'] });
    box.append(record.trailingSeparator);
    const libraryButton = appLibraryButton();
    box.append(libraryButton);
    return libraryButton;
}

function dashGeometry(record, gdkMonitor) {
    const { width: monitorWidth, height: monitorHeight } = gdkMonitor.get_geometry();
    const width = record.dashBox.get_width();
    const height = record.dashBox.get_height();
    return {
        left: (monitorWidth - width) / 2,
        top: monitorHeight - BOTTOM_MARGIN_PIXELS - height,
        width,
        height,
    };
}

function dashPointOf(record, gdkMonitor, startX, startY, offsetX, offsetY) {
    const geometry = dashGeometry(record, gdkMonitor);
    const { x, y } = gdkMonitor.get_geometry();
    return { x: x + geometry.left + startX + offsetX, y: y + geometry.top + startY + offsetY };
}

function dashChildAt(box, index) {
    let child = box.get_first_child();
    let childIndex = 0;
    while (child !== null) {
        if (childIndex === index) return child;
        child = child.get_next_sibling();
        childIndex++;
    }
    return null;
}

function clearDashPlaceholder(record) {
    if (record.dragPlaceholder === null) return;
    record.dashBox.remove(record.dragPlaceholder);
    record.dragPlaceholder = null;
    record.dragPlaceholderPosition = -1;
}

function clearDashShowAppsHover(record) {
    if (record.dragHover !== 'showApps') return;
    const button = record.source.button;
    if (button !== null) {
        button.remove_css_class('dash-drop-target');
        button.set_tooltip_text(APP_LIBRARY_NAME);
    }
    record.dragHover = null;
}

function createDashDragTarget(record, gdkMonitor) {
    return {
        hitTest(localPoint, context) {
            if (context.item?.kind !== 'app') return false;
            if (shellSettings === null || !shellSettings.is_writable(FAVORITES_KEY)) return false;
            const geometry = dashGeometry(record, gdkMonitor);
            return localPoint.x >= geometry.left && localPoint.x <= geometry.left + geometry.width
                && localPoint.y >= geometry.top && localPoint.y <= geometry.top + geometry.height + BOTTOM_MARGIN_PIXELS;
        },
        dragOver(context, localPoint) {
            const geometry = dashGeometry(record, gdkMonitor);
            const localX = localPoint.x - geometry.left;
            const localY = localPoint.y - geometry.top;
            const libraryButton = record.source.button;
            if (libraryButton !== null) {
                const [hasBounds, bounds] = libraryButton.compute_bounds(record.dashBox);
                if (hasBounds
                    && localX >= bounds.get_x() && localX < bounds.get_x() + bounds.get_width()
                    && localY >= bounds.get_y() && localY < bounds.get_y() + bounds.get_height()) {
                    clearDashPlaceholder(record);
                    if (context.sourceType === 'dash' && context.favorite) {
                        record.dragHover = 'showApps';
                        libraryButton.add_css_class('dash-drop-target');
                        libraryButton.set_tooltip_text('Unpin');
                    } else {
                        clearDashShowAppsHover(record);
                    }
                    return;
                }
            }
            clearDashShowAppsHover(record);
            const favorites = favoriteDesktopFiles();
            const favoriteIds = new Set(favorites);
            const sourceId = context.item.id;
            const favoriteIndex = favorites.indexOf(sourceId);
            const itemChildren = [];
            let child = record.dashBox.get_first_child();
            while (child !== null) {
                if (record.dashItems.has(child) && child !== record.dragPlaceholder) itemChildren.push(child);
                child = child.get_next_sibling();
            }
            const numChildren = itemChildren.length;
            const boxWidth = itemChildren.reduce((sum, item) => sum + item.get_width(), 0)
                + (numChildren > 0 ? APP_SPACING_PIXELS * (numChildren - 1) : 0);
            let position = numChildren > 0 && boxWidth > 0 ? Math.floor(localX * numChildren / boxWidth) : 0;
            position = Math.max(0, Math.min(favorites.length, position));
            if (favoriteIndex !== -1 && (position === favoriteIndex || position === favoriteIndex + 1)) {
                clearDashPlaceholder(record);
                record.dragHover = null;
                return;
            }
            if (record.dragPlaceholder === null) {
                record.dragPlaceholder = new Gtk.Box({
                    width_request: ICON_SIZE_PIXELS,
                    height_request: Math.floor(ICON_SIZE_PIXELS / 2),
                    halign: Gtk.Align.CENTER,
                    valign: Gtk.Align.CENTER,
                    css_classes: ['dash-drop-placeholder'],
                });
            } else if (record.dragPlaceholderPosition === position) {
                record.dragHover = 'placeholder';
                return;
            }
            record.dashBox.remove(record.dragPlaceholder);
            const previousChild = dashChildAt(record.dashBox, position - 1);
            record.dashBox.insert_child_after(record.dragPlaceholder, previousChild);
            record.dragPlaceholderPosition = position;
            record.dragHover = 'placeholder';
        },
        acceptDrop(context, _localPoint) {
            if (record.dragHover === 'showApps') {
                const id = context.item.id;
                const favorites = shellSettings.get_strv(FAVORITES_KEY).filter((desktopFile) => desktopFile !== id);
                shellSettings.set_strv(FAVORITES_KEY, favorites);
                clearDashShowAppsHover(record);
                return true;
            }
            if (record.dragPlaceholder === null) return false;
            const favorites = favoriteDesktopFiles();
            const favoriteIds = new Set(favorites);
            const id = context.item.id;
            let favoritePosition = 0;
            let child = record.dashBox.get_first_child();
            while (child !== null && child !== record.dragPlaceholder) {
                const metadata = record.dashItems.get(child);
                if (metadata !== undefined && metadata.desktopFile !== id && favoriteIds.has(metadata.desktopFile)) favoritePosition++;
                child = child.get_next_sibling();
            }
            const updatedFavorites = favorites.filter((desktopFile) => desktopFile !== id);
            updatedFavorites.splice(Math.min(favoritePosition, updatedFavorites.length), 0, id);
            shellSettings.set_strv(FAVORITES_KEY, updatedFavorites);
            clearDashPlaceholder(record);
            record.dragHover = null;
            return true;
        },
        dragLeave(_context) {
            clearDashPlaceholder(record);
            clearDashShowAppsHover(record);
        },
    };
}

function createDashDragGesture(record, gdkMonitor) {
    const gesture = new Gtk.GestureDrag();
    gesture.set_propagation_phase(Gtk.PropagationPhase.CAPTURE);
    let pendingDrag = null;
    gesture.connect('drag-begin', (dragGesture, startX, startY) => {
        pendingDrag = null;
        const deny = () => dragGesture.set_state(Gtk.EventSequenceState.DENIED);
        if (record.dragSourceStart !== null) return deny();
        if (shellSettings === null || !shellSettings.is_writable(FAVORITES_KEY)) return deny();
        let picked = record.dashBox.pick(startX, startY, Gtk.PickFlags.DEFAULT);
        let metadata = null;
        while (picked !== null) {
            metadata = record.dashItems.get(picked) ?? null;
            if (metadata !== null) break;
            if (picked === record.dashBox) break;
            picked = picked.get_parent();
        }
        if (metadata === null) return deny();
        pendingDrag = { metadata, startX, startY };
    });
    gesture.connect('drag-update', (_gesture, offsetX, offsetY) => {
        if (record.dragSourceStart === null) {
            if (pendingDrag === null) return;
            if (Math.abs(offsetX) < DASH_DRAG_START_THRESHOLD_PIXELS && Math.abs(offsetY) < DASH_DRAG_START_THRESHOLD_PIXELS) return;
            const { metadata, startX, startY } = pendingDrag;
            pendingDrag = null;
            const appInfo = GioUnix.DesktopAppInfo.new(metadata.desktopFile);
            record.dragSourceStart = { x: startX, y: startY };
            suppressDashClicks();
            const context = {
                sourceType: metadata.isFavorite ? 'dash' : 'dashRunning',
                sourceMonitor: gdkMonitor,
                favorite: metadata.isFavorite,
                item: { kind: 'app', id: metadata.desktopFile, name: appInfo?.get_display_name() ?? metadata.desktopFile },
            };
            const started = dnd.start(
                context,
                dashPointOf(record, gdkMonitor, startX, startY, offsetX, offsetY),
                {
                    onEnd: () => {
                        suppressDashClicks();
                        record.dragSourceStart = null;
                    },
                },
                gdkMonitor,
            );
            if (!started) record.dragSourceStart = null;
            return;
        }
        dnd.update(dashPointOf(record, gdkMonitor, record.dragSourceStart.x, record.dragSourceStart.y, offsetX, offsetY));
    });
    gesture.connect('drag-end', (_gesture, offsetX, offsetY) => {
        pendingDrag = null;
        if (record.dragSourceStart === null || !dnd.isDragging()) return;
        suppressDashClicks();
        dnd.end(dashPointOf(record, gdkMonitor, record.dragSourceStart.x, record.dragSourceStart.y, offsetX, offsetY));
    });
    gesture.connect('cancel', () => {
        pendingDrag = null;
        if (record.dragSourceStart === null) return;
        suppressDashClicks();
        dnd.cancel();
    });
    return gesture;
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
    const tile = miniatureTile(firstAppsOfTheGrid());
    const button = new Gtk.Button({ child: tile, css_classes: ['dash-app'], tooltip_text: APP_LIBRARY_NAME });
    button.connect('clicked', () => {
        if (dashClicksAreSuppressed()) return;
        print(SHOW_APP_GRID_LINE);
    });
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
    shownOnMonitors.forEach((record) => {
        record.source.button = fillDash(record.dashBox, record);
    });
}

function refreshAfterDrag() {
    pendingRefresh = false;
    refillDashes();
    forEachAppGrid((appGrid) => appGrid.refill({ keepFolder: true, keepPage: true }));
}

function refreshForSourceChange() {
    if (dnd.isDragging()) {
        pendingRefresh = true;
        return;
    }
    refillDashes();
    refillAppGrids();
}

function followCompositor() {
    const reader = new Gio.DataInputStream({ base_stream: new GioUnix.InputStream({ fd: 0, close_fd: false }) });
    let pendingApplicationIds = null;
    const queueRunningApps = (applicationIds) => {
        if (pendingApplicationIds === null) {
            GLib.timeout_add(GLib.PRIORITY_DEFAULT, RUNNING_APPS_REFRESH_MILLISECONDS, () => {
                runningApplicationIds = pendingApplicationIds.map(decodeURIComponent);
                pendingApplicationIds = null;
                if (dnd.isDragging()) {
                    pendingRefresh = true;
                } else {
                    refillDashes();
                    forEachAppGrid((appGrid) => appGrid.showRunning());
                }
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
            if (lineStart === POINTER_LINE_START) {
                const x = Number(applicationIds[0]);
                const y = Number(applicationIds[1]);
                const released = applicationIds[2] === '1';
                if (dnd.isDragging()) {
                    const location = { x, y };
                    dnd.update(location);
                    if (released) dnd.end(location);
                }
            }
            if (lineStart === SWIPE_LINE_START) {
                const fraction = Number(applicationIds[0]);
                if (!Number.isNaN(fraction)) forEachAppGrid((appGrid) => appGrid.swipeProgress(fraction));
            }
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
    const record = {
        dashBox,
        dashWindow,
        source: { dashBox, button: null },
        appGrid: null,
        overlay: null,
        dashItems: new Map(),
        dragPlaceholder: null,
        dragPlaceholderPosition: -1,
        dragHover: null,
        dragSourceStart: null,
        dashTarget: null,
    };
    record.source.button = fillDash(dashBox, record);
    record.appGrid = createAppGrid(application, gdkMonitor, gridLauncher, () => showAppsButtonBounds(record.source, gdkMonitor), dnd);
    record.overlay = createDragOverlay(application, gdkMonitor);
    record.dashTarget = createDashDragTarget(record, gdkMonitor);
    dashWindow.add_controller(createDashDragGesture(record, gdkMonitor));
    const { appGrid, dashTarget } = record;
    dnd.addMonitor(gdkMonitor, {
        overlay: record.overlay,
        targets: () => [appGrid.dragTarget, dashTarget],
    });
    shownOnMonitors.set(gdkMonitor, record);
}

function hideFrom(gdkMonitor) {
    const record = shownOnMonitors.get(gdkMonitor);
    if (record === undefined) return;
    shownOnMonitors.delete(gdkMonitor);
    dnd.removeMonitor(gdkMonitor);
    record.dashWindow.destroy();
    record.appGrid.destroy();
    record.overlay.window.destroy();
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
    watchAppGridSources(refreshForSourceChange);
    shellSettings?.connect(`changed::${FAVORITES_KEY}`, () => {
        if (dnd.isDragging()) pendingRefresh = true;
        else refillDashes();
    });
    application.hold();
    followCompositor();
});

application.run([]);
