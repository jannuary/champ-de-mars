import Adw from 'gi://Adw?version=1';
import Astal from 'gi://Astal?version=4.0';
import Gdk from 'gi://Gdk?version=4.0';
import Gio from 'gi://Gio?version=2.0';
import GioUnix from 'gi://GioUnix?version=2.0';
import GLib from 'gi://GLib?version=2.0';
import GObject from 'gi://GObject?version=2.0';
import Graphene from 'gi://Graphene?version=1.0';
import Gtk from 'gi://Gtk?version=4.0';
import Pango from 'gi://Pango?version=1.0';

import { makeInputTransparent } from './dnd.js';

const NAMESPACE = 'champ-de-mars-app-grid';
const SHELL_SCHEMA = 'org.gnome.shell';
const LAYOUT_KEY = 'app-picker-layout';
const FAVORITES_KEY = 'favorite-apps';
const FOLDERS_SCHEMA = 'org.gnome.desktop.app-folders';
const FOLDER_SCHEMA = 'org.gnome.desktop.app-folders.folder';
const FOLDERS_PATH = '/org/gnome/desktop/app-folders/folders/';
const FOLDER_CHILDREN_KEY = 'folder-children';
const DIRECTORY_FILE_SUFFIX = '.directory';
const DIRECTORY_FILES_FOLDER = 'desktop-directories';
const DESKTOP_ENTRY_GROUP = 'Desktop Entry';
const CATEGORY_SEPARATOR = ';';

const OVERVIEW_TOP_MARGIN_PIXELS = 70;
const WORKSPACE_STRIP_HEIGHT_FRACTION = 0.16;
const OVERVIEW_BOTTOM_MARGIN_PIXELS = 112;

const GNOME_SHELL_ICONS_RESOURCE = '/usr/share/gnome-shell/gnome-shell-icons.gresource';
const GNOME_SHELL_ICONS_RESOURCE_PATH = '/org/gnome/shell/icons';
const GNOME_VERTICAL_SPACING_RATIO = 0.02;
const GNOME_GRID_MODES = [
    { rows: 8, columns: 3 },
    { rows: 6, columns: 4 },
    { rows: 4, columns: 6 },
    { rows: 3, columns: 8 },
];
const GNOME_FOLDER_GRID_MODES = [{ rows: 3, columns: 3 }];
const GNOME_ICON_SIZES_LARGEST_FIRST = [96, 64, 48, 32, 24, 16];
const GNOME_ICON_SPACING_PIXELS = 12;
const GNOME_MAXIMUM_ICON_SPACING_PIXELS = 36;
const GNOME_PAGE_PADDING_PIXELS = { top: 24, bottom: 24, left: 18, right: 18 };
const GNOME_PAGE_PREVIEW_RATIO = 0.2;
const GNOME_TILE_PADDING_PIXELS = 12;
const GNOME_ICON_TO_LABEL_SPACING_PIXELS = 6;
const GNOME_RUNNING_DOT_SIZE_PIXELS = 5;
const GNOME_RUNNING_DOT_OFFSET_PIXELS = 6;
const GNOME_FOLDER_SUBICON_FRACTION = 0.4;
const GNOME_PAGE_ARROW_SIZE_PIXELS = 60;
const GNOME_PAGE_ARROW_MARGIN_PIXELS = 6;
const GNOME_PAGE_ARROW_ICON_SIZE_PIXELS = 24;
const GNOME_PAGE_INDICATORS_HEIGHT_PIXELS = 16;
const GNOME_FOLDER_DIALOG_SIZE_PIXELS = 720;
const GNOME_FOLDER_DIALOG_BORDER_PIXELS = 1;
const GNOME_FOLDER_DIALOG_INDICATORS_MARGIN_PIXELS = 24;
const GNOME_FOLDER_DIALOG_ANIMATION_MILLISECONDS = 200;
const GNOME_GRID_OPEN_DURATION_MICROSECONDS = 280_000;
const GNOME_GRID_OPEN_MAXIMUM_DELAY_MICROSECONDS = Math.round((2 / 3) * GNOME_GRID_OPEN_DURATION_MICROSECONDS);
const GNOME_GRID_OPEN_FADE_MICROSECONDS = Math.round(GNOME_GRID_OPEN_DURATION_MICROSECONDS / 4);
const GNOME_GRID_CLOSE_MILLISECONDS = 300;
const TILE_TEXTURE_CAPTURE_DELAY_MILLISECONDS = 100;
const GNOME_SCROLL_TIMEOUT_MILLISECONDS = 150;
const FOLDER_DIALOG_MINIMUM_SCREEN_MARGIN_PIXELS = 40;
const GNOME_DIVIDER_LEEWAY_PIXELS = 20;
const GNOME_DELAYED_MOVE_TIMEOUT_MILLISECONDS = 200;
const GNOME_FOLDER_PREVIEW_TIMEOUT_MILLISECONDS = 500;
const GNOME_DRAG_PAGE_SWITCH_INITIAL_TIMEOUT_MILLISECONDS = 1000;
const GNOME_DRAG_PAGE_SWITCH_REPEAT_TIMEOUT_MILLISECONDS = 1000;
const GNOME_DRAG_PAGE_SWITCH_IMMEDIATELY_THRESHOLD_PIXELS = 20;
const DRAG_SUPPRESS_CLICK_MICROSECONDS = 250_000;
const DRAG_START_THRESHOLD_PIXELS = 8;
const DRAG_LOCATION = {
    INVALID: 'invalid',
    START_EDGE: 'start-edge',
    ON_ICON: 'on-icon',
    END_EDGE: 'end-edge',
    EMPTY_SPACE: 'empty-space',
};
const REFLOW_DIRECTION = { START: -1, END: 1 };

const MINIATURE_ICON_SIZE_PIXELS = 20;
const MINIATURE_GRID_SIDE = 2;
const MINIATURE_ICON_COUNT = MINIATURE_GRID_SIDE * MINIATURE_GRID_SIDE;
const LABEL_HEIGHT_SAMPLE_TEXT = 'Xg';
const NEXT_PAGE = 1;
const PREVIOUS_PAGE = -1;
export const HIDE_APP_GRID_LINE = 'hide app grid';
export const SHOW_APP_GRID_LINE = 'show app grid';
export const APP_FOLDER_OPENED_LINE = 'app folder opened';
export const APP_FOLDER_CLOSED_LINE = 'app folder closed';

const shellSettings = new Gio.Settings({ schema_id: SHELL_SCHEMA });
const folderSettings = new Gio.Settings({ schema_id: FOLDERS_SCHEMA });
let suppressClickUntil = 0;

function suppressClicks() {
    suppressClickUntil = GLib.get_monotonic_time() + DRAG_SUPPRESS_CLICK_MICROSECONDS;
}

function clicksAreSuppressed() {
    return GLib.get_monotonic_time() < suppressClickUntil;
}

function installedApps() {
    const favorites = shellSettings.get_strv(FAVORITES_KEY);
    const shown = Gio.AppInfo.get_all()
        .filter((appInfo) => appInfo.should_show() && appInfo.get_id() !== null)
        .filter((appInfo) => !favorites.includes(appInfo.get_id()));
    return new Map(shown.map((appInfo) => [appInfo.get_id(), appInfo]));
}

function directoryName(directoryFile) {
    const searchFolders = [GLib.get_user_data_dir(), ...GLib.get_system_data_dirs()];
    const keyFile = new GLib.KeyFile();
    const found = searchFolders.some((folder) => {
        try {
            return keyFile.load_from_file(GLib.build_filenamev([folder, DIRECTORY_FILES_FOLDER, directoryFile]), GLib.KeyFileFlags.NONE);
        } catch {
            return false;
        }
    });
    return found ? keyFile.get_locale_string(DESKTOP_ENTRY_GROUP, 'Name', null) : directoryFile;
}

function folderOf(folderId, apps) {
    const settings = new Gio.Settings({ schema_id: FOLDER_SCHEMA, path: `${FOLDERS_PATH}${folderId}/` });
    const storedName = settings.get_string('name');
    const name = storedName.endsWith(DIRECTORY_FILE_SUFFIX) ? directoryName(storedName) : storedName;
    const categories = settings.get_strv('categories');
    const excluded = settings.get_strv('excluded-apps');
    const listed = settings.get_strv('apps').filter((desktopId) => apps.has(desktopId));
    const byCategory = [...apps.values()]
        .filter((appInfo) => {
            const appCategories = (appInfo.get_categories() ?? '').split(CATEGORY_SEPARATOR);
            return categories.some((category) => appCategories.includes(category));
        })
        .map((appInfo) => appInfo.get_id())
        .sort((first, second) => apps.get(first).get_display_name().localeCompare(apps.get(second).get_display_name()));
    const contents = [...new Set([...listed, ...byCategory])].filter((desktopId) => !excluded.includes(desktopId));
    return { kind: 'folder', id: folderId, name, apps: contents };
}

function layoutPages() {
    const pages = shellSettings.get_value(LAYOUT_KEY).recursiveUnpack();
    return pages.map((page) => Object.entries(page)
        .sort(([, first], [, second]) => first.position - second.position)
        .map(([id]) => id));
}

function pagesOf(items, itemsPerPage) {
    const pages = [];
    for (let start = 0; start < items.length; start += itemsPerPage)
        pages.push(items.slice(start, start + itemsPerPage));
    return pages;
}

function overflowingOntoLaterPages(pages, itemsPerPage) {
    const fitted = [];
    let carriedOver = [];
    pages.forEach((page) => {
        const items = [...carriedOver, ...page];
        fitted.push(items.slice(0, itemsPerPage));
        carriedOver = items.slice(itemsPerPage);
    });
    return [...fitted, ...pagesOf(carriedOver, itemsPerPage)];
}

function withUnplacedAppended(pages, unplaced, itemsPerPage) {
    const firstPageTakingNewApps = pages.length > 1 ? 1 : 0;
    unplaced.forEach((item) => {
        const pageWithRoom = pages.slice(firstPageTakingNewApps).find((page) => page.length < itemsPerPage);
        if (pageWithRoom !== undefined) {
            pageWithRoom.push(item);
            return;
        }
        pages.push([item]);
    });
    return pages;
}

function nameOf(item, apps) {
    return item.kind === 'folder' ? item.name : apps.get(item.id).get_display_name();
}

function itemKey(item) {
    return `${item.kind}:${item.id}`;
}

function translatedDirectoryName(fileName) {
    const searchFolders = [GLib.get_user_data_dir(), ...GLib.get_system_data_dirs()];
    const keyFile = new GLib.KeyFile();
    for (const folder of searchFolders) {
        try {
            if (keyFile.load_from_file(GLib.build_filenamev([folder, DIRECTORY_FILES_FOLDER, fileName]), GLib.KeyFileFlags.NONE)) {
                return keyFile.get_locale_string(DESKTOP_ENTRY_GROUP, 'Name', null);
            }
        } catch {
            continue;
        }
    }
    return null;
}

function bestFolderName(desktopIds) {
    const appInfos = desktopIds.map((desktopId) => GioUnix.DesktopAppInfo.new(desktopId));
    const categoryCounter = new Map();
    const commonCategories = [];
    appInfos.forEach((appInfo) => {
        const categories = (appInfo?.get_categories() ?? '').split(CATEGORY_SEPARATOR).filter((category) => category.length > 0);
        categories.forEach((category) => {
            const count = (categoryCounter.get(category) ?? 0) + 1;
            categoryCounter.set(category, count);
            if (count === appInfos.length && !commonCategories.includes(category)) commonCategories.push(category);
        });
    });
    for (const category of commonCategories) {
        const name = translatedDirectoryName(`${category}.directory`);
        if (name !== null) return name;
    }
    return 'Unnamed Folder';
}

function folderSettingsFor(folderId) {
    return new Gio.Settings({ schema_id: FOLDER_SCHEMA, path: `${FOLDERS_PATH}${folderId}/` });
}

function addAppToFolder(folderId, appId) {
    const settings = folderSettingsFor(folderId);
    const apps = settings.get_strv('apps');
    if (!apps.includes(appId)) {
        apps.push(appId);
        settings.set_strv('apps', apps);
    }
    const excluded = settings.get_strv('excluded-apps');
    const excludedIndex = excluded.indexOf(appId);
    if (excludedIndex >= 0) {
        excluded.splice(excludedIndex, 1);
        settings.set_strv('excluded-apps', excluded);
    }
}

function removeAppFromFolder(folderId, appId) {
    const settings = folderSettingsFor(folderId);
    const apps = settings.get_strv('apps');
    const appIndex = apps.indexOf(appId);
    if (appIndex >= 0) apps.splice(appIndex, 1);
    if (apps.length === 0) {
        for (const key of settings.settings_schema.list_keys()) settings.reset(key);
        const children = folderSettings.get_strv(FOLDER_CHILDREN_KEY).filter((id) => id !== folderId);
        folderSettings.set_strv(FOLDER_CHILDREN_KEY, children);
        return;
    }
    if (settings.get_strv('categories').length > 0) {
        const excluded = settings.get_strv('excluded-apps');
        if (!excluded.includes(appId)) {
            excluded.push(appId);
            settings.set_strv('excluded-apps', excluded);
        }
    }
    settings.set_strv('apps', apps);
}

function createFolderWithApps(desktopIds) {
    const folderId = GLib.uuid_string_random();
    const name = bestFolderName(desktopIds);
    const children = folderSettings.get_strv(FOLDER_CHILDREN_KEY);
    children.push(folderId);
    folderSettings.set_strv(FOLDER_CHILDREN_KEY, children);
    let settings;
    try {
        settings = folderSettingsFor(folderId);
    } catch {
        return null;
    }
    settings.delay();
    settings.set_string('name', name);
    settings.set_strv('apps', desktopIds);
    settings.apply();
    return { kind: 'folder', id: folderId, name, apps: [...desktopIds] };
}

function savePageLayout(pages) {
    const packedPages = [];
    pages.filter((page) => page.length > 0).forEach((page) => {
        const pageData = {};
        page.forEach((item, index) => {
            pageData[item.id] = new GLib.Variant('a{sv}', { position: new GLib.Variant('i', index) });
        });
        packedPages.push(pageData);
    });
    shellSettings.set_value(LAYOUT_KEY, new GLib.Variant('aa{sv}', packedPages));
}

function closestDropTarget(layout, itemCount, x, y) {
    const childSize = layout.tileSize;
    const leftEmptySpace = layout.horizontalStart;
    const topEmptySpace = layout.verticalStart;
    const hSpacing = layout.horizontalSpacing;
    const vSpacing = layout.verticalSpacing;
    const gridWidth = childSize * layout.columns + hSpacing * (layout.columns - 1);
    const gridHeight = childSize * layout.rows + vSpacing * (layout.rows - 1);
    const inTopEmptySpace = y < topEmptySpace;
    const inBottomEmptySpace = y > topEmptySpace + gridHeight;
    const inLeftEmptySpace = x < leftEmptySpace;
    const inRightEmptySpace = x > leftEmptySpace + gridWidth;
    if (inTopEmptySpace || inBottomEmptySpace) return [-1, DRAG_LOCATION.INVALID];
    const halfHSpacing = hSpacing / 2;
    const halfVSpacing = vSpacing / 2;
    for (let index = 0; index < itemCount; index++) {
        const position = layout.positionOf(index);
        const firstInRow = index % layout.columns === 0;
        const lastInRow = index % layout.columns === layout.columns - 1;
        if ((inLeftEmptySpace && firstInRow) || (inRightEmptySpace && lastInRow)) {
            if (y < position.y - halfVSpacing || y > position.y + childSize + halfVSpacing) continue;
        } else if (
            x < position.x - halfHSpacing || x > position.x + childSize + halfHSpacing
            || y < position.y - halfVSpacing || y > position.y + childSize + halfVSpacing
        ) {
            continue;
        }
        let dragLocation;
        if (x < position.x + GNOME_DIVIDER_LEEWAY_PIXELS) dragLocation = DRAG_LOCATION.START_EDGE;
        else if (x > position.x + childSize - GNOME_DIVIDER_LEEWAY_PIXELS) dragLocation = DRAG_LOCATION.END_EDGE;
        else dragLocation = DRAG_LOCATION.ON_ICON;
        return [index, dragLocation];
    }
    return [-1, DRAG_LOCATION.EMPTY_SPACE];
}

function adjustedDropTarget(layout, sourcePage, sourcePosition, targetPage, targetPosition, dragLocation, allowIncompletePages) {
    let reflowDirection = REFLOW_DIRECTION.END;
    if (sourcePosition === targetPosition) reflowDirection = -1;
    if (sourcePage === targetPage && sourcePosition < targetPosition) reflowDirection = REFLOW_DIRECTION.START;
    if (!allowIncompletePages && sourcePage < targetPage) reflowDirection = REFLOW_DIRECTION.START;
    if (dragLocation === DRAG_LOCATION.START_EDGE && reflowDirection === REFLOW_DIRECTION.START) {
        const targetColumn = targetPosition % layout.columns;
        if (targetColumn > 0) {
            targetPosition -= 1;
            dragLocation = DRAG_LOCATION.END_EDGE;
        }
    } else if (dragLocation === DRAG_LOCATION.END_EDGE && reflowDirection === REFLOW_DIRECTION.END) {
        const targetColumn = targetPosition % layout.columns;
        if (targetColumn < layout.columns - 1) {
            targetPosition += 1;
            dragLocation = DRAG_LOCATION.START_EDGE;
        }
    }
    return [targetPage, targetPosition, dragLocation];
}

function spillOverfullPages(pages, itemsPerPage, fromPage = 0) {
    for (let pageIndex = fromPage; pageIndex < pages.length; pageIndex++) {
        if (pages[pageIndex].length <= itemsPerPage) continue;
        const overflow = pages[pageIndex].splice(itemsPerPage);
        if (pages.length === pageIndex + 1) pages.push([]);
        pages[pageIndex + 1].unshift(...overflow);
    }
}

function moveItemBetweenPages(pages, key, targetPage, targetPosition, itemsPerPage) {
    const keyOf = (item) => (typeof item === 'string' ? item : itemKey(item));
    let sourcePage = -1;
    let sourceIndex = -1;
    pages.forEach((page, pageIndex) => {
        const index = page.findIndex((item) => keyOf(item) === key);
        if (index >= 0) {
            sourcePage = pageIndex;
            sourceIndex = index;
        }
    });
    if (sourcePage === -1) return false;
    const [sourceItem] = pages[sourcePage].splice(sourceIndex, 1);
    if (pages[sourcePage].length === 0) {
        pages.splice(sourcePage, 1);
        if (targetPage > sourcePage) targetPage -= 1;
    }
    if (targetPage < 0) targetPage = 0;
    while (pages.length <= targetPage) pages.push([]);
    const targetItems = pages[targetPage];
    let insertAt;
    if (targetPosition === -1) {
        insertAt = targetItems.length;
    } else {
        insertAt = Math.max(0, Math.min(targetPosition, targetItems.length));
    }
    targetItems.splice(insertAt, 0, sourceItem);
    spillOverfullPages(pages, itemsPerPage, targetPage);
    return true;
}

export function appGridPages(itemsPerPage) {
    const apps = installedApps();
    const folders = new Map(folderSettings.get_strv(FOLDER_CHILDREN_KEY)
        .map((folderId) => folderOf(folderId, apps))
        .filter((folder) => folder.apps.length > 0)
        .map((folder) => [folder.id, folder]));
    const inFolders = new Set([...folders.values()].flatMap((folder) => folder.apps));
    const appItemOf = (id) => ({ kind: 'app', id, name: apps.get(id).get_display_name() });
    const itemOf = (id) => folders.get(id) ?? (apps.has(id) && !inFolders.has(id) ? appItemOf(id) : null);
    const laidOut = layoutPages()
        .map((page) => page.map(itemOf).filter((item) => item !== null))
        .filter((page) => page.length > 0);
    const placed = new Set(laidOut.flat().map((item) => item.id));
    const unplaced = [...folders.values(), ...[...apps.keys()].filter((id) => !inFolders.has(id)).map(appItemOf)]
        .filter((item) => !placed.has(item.id))
        .sort((first, second) => nameOf(first, apps).localeCompare(nameOf(second, apps)));
    return withUnplacedAppended(overflowingOntoLaterPages(laidOut, itemsPerPage), unplaced, itemsPerPage);
}

export function miniatureTile(desktopIds) {
    const tile = new Gtk.Box({ orientation: Gtk.Orientation.VERTICAL });
    const icons = miniatureIcons(desktopIds);
    tile.append(icons);
    tile.append(new Gtk.Box({ css_classes: ['dash-running-dot'], opacity: 0, halign: Gtk.Align.CENTER }));
    return tile;
}

function miniatureIcons(desktopIds) {
    const grid = new Gtk.Grid({
        css_classes: ['app-folder-icon'],
        halign: Gtk.Align.CENTER,
        valign: Gtk.Align.CENTER,
        row_homogeneous: true,
        column_homogeneous: true,
        row_spacing: 10,
        column_spacing: 10,
    });
    desktopIds.slice(0, MINIATURE_ICON_COUNT).forEach((desktopId, index) => {
        const appInfo = GioUnix.DesktopAppInfo.new(desktopId);
        const image = new Gtk.Image({ gicon: appInfo?.get_icon() ?? null, pixel_size: MINIATURE_ICON_SIZE_PIXELS });
        grid.attach(image, index % MINIATURE_GRID_SIDE, Math.floor(index / MINIATURE_GRID_SIDE), 1, 1);
    });
    return grid;
}

export function firstAppsOfTheGrid() {
    return appGridPages(Number.MAX_SAFE_INTEGER)
        .flat()
        .flatMap((item) => (item.kind === 'folder' ? item.apps : [item.id]))
        .slice(0, MINIATURE_ICON_COUNT);
}

function tileLabel(text) {
    return new Gtk.Label({
        label: text,
        ellipsize: Pango.EllipsizeMode.END,
        justify: Gtk.Justification.CENTER,
        wrap_mode: Pango.WrapMode.WORD_CHAR,
        css_classes: ['overview-tile-label'],
    });
}

function labelHeight() {
    const [, naturalHeight] = tileLabel(LABEL_HEIGHT_SAMPLE_TEXT).measure(Gtk.Orientation.VERTICAL, -1);
    return naturalHeight;
}

function tileSizeFor(iconSize) {
    return 2 * GNOME_TILE_PADDING_PIXELS + iconSize + GNOME_ICON_TO_LABEL_SPACING_PIXELS + labelHeight();
}

function modeClosestToShapeOf(width, height, modes) {
    const shape = width / height;
    const distanceFromShape = (mode) => Math.abs(shape - mode.columns / mode.rows);
    return modes.reduce((closest, mode) => (distanceFromShape(mode) < distanceFromShape(closest) ? mode : closest));
}

function emptySpaceAlong(length, tileSize, tileCount) {
    return length - tileSize * tileCount - GNOME_ICON_SPACING_PIXELS * (tileCount - 1);
}

function tilesSpreadAlong(emptySpace, tileCount, fillsThePage) {
    if (!fillsThePage) return { start: Math.floor(emptySpace / 2), spacing: GNOME_ICON_SPACING_PIXELS };
    const spacing = GNOME_ICON_SPACING_PIXELS + emptySpace / (tileCount - 1);
    if (spacing <= GNOME_MAXIMUM_ICON_SPACING_PIXELS) return { start: 0, spacing };
    const spaceTakenByWiderSpacing = (GNOME_MAXIMUM_ICON_SPACING_PIXELS - GNOME_ICON_SPACING_PIXELS) * (tileCount - 1);
    return { start: Math.max((emptySpace - spaceTakenByWiderSpacing) / 2, 0), spacing: GNOME_MAXIMUM_ICON_SPACING_PIXELS };
}

function iconGridLayout({ pageWidth, pageHeight, sideWidth, modes, fillsThePage }) {
    const padding = { ...GNOME_PAGE_PADDING_PIXELS, left: GNOME_PAGE_PADDING_PIXELS.left + sideWidth, right: GNOME_PAGE_PADDING_PIXELS.right + sideWidth };
    const width = pageWidth - padding.left - padding.right;
    const height = pageHeight - padding.top - padding.bottom;
    const { columns, rows } = modeClosestToShapeOf(width, height, modes);
    const fits = (size) => emptySpaceAlong(width, tileSizeFor(size), columns) >= 0 && emptySpaceAlong(height, tileSizeFor(size), rows) > 0;
    const iconSize = GNOME_ICON_SIZES_LARGEST_FIRST.find(fits) ?? GNOME_ICON_SIZES_LARGEST_FIRST.at(-1);
    const tileSize = tileSizeFor(iconSize);
    const horizontal = tilesSpreadAlong(emptySpaceAlong(width, tileSize, columns), columns, fillsThePage);
    const vertical = tilesSpreadAlong(emptySpaceAlong(height, tileSize, rows), rows, fillsThePage);
    return {
        pageWidth,
        pageHeight,
        columns,
        rows,
        iconSize,
        tileSize,
        horizontalStart: padding.left + horizontal.start,
        verticalStart: padding.top + vertical.start,
        horizontalSpacing: horizontal.spacing,
        verticalSpacing: vertical.spacing,
        positionOf: (index) => ({
            x: Math.round(padding.left + horizontal.start + (index % columns) * (tileSize + horizontal.spacing)),
            y: Math.round(padding.top + vertical.start + Math.floor(index / columns) * (tileSize + vertical.spacing)),
        }),
    };
}

function sideWidthOf(pageWidth) {
    const arrowWidth = GNOME_PAGE_ARROW_SIZE_PIXELS + 2 * GNOME_PAGE_ARROW_MARGIN_PIXELS;
    return Math.max((pageWidth * GNOME_PAGE_PREVIEW_RATIO) / 2, arrowWidth);
}

function folderIcon(desktopIds, size) {
    const subiconSize = Math.floor(GNOME_FOLDER_SUBICON_FRACTION * size);
    const grid = new Gtk.Grid({ row_homogeneous: true, column_homogeneous: true, halign: Gtk.Align.CENTER });
    grid.set_size_request(size, size);
    Array.from({ length: MINIATURE_ICON_COUNT }, (_, index) => desktopIds[index]).forEach((desktopId, index) => {
        const gicon = desktopId === undefined ? null : GioUnix.DesktopAppInfo.new(desktopId)?.get_icon() ?? null;
        const subicon = new Gtk.Image({ gicon, pixel_size: subiconSize, halign: Gtk.Align.CENTER, valign: Gtk.Align.CENTER });
        grid.attach(subicon, index % MINIATURE_GRID_SIDE, Math.floor(index / MINIATURE_GRID_SIDE), 1, 1);
    });
    return grid;
}

function wrapLabelWhileHovered(button, label) {
    const hover = new Gtk.EventControllerMotion();
    const setExpanded = (expanded) => {
        label.set_wrap(expanded);
        label.set_ellipsize(expanded ? Pango.EllipsizeMode.NONE : Pango.EllipsizeMode.END);
    };
    hover.connect('enter', () => setExpanded(true));
    hover.connect('leave', () => setExpanded(false));
    button.add_controller(hover);
}

function tile({ icon, name, tileSize, cssClasses }) {
    icon.add_css_class('overview-tile-icon');
    const label = tileLabel(name);
    const iconAndLabel = new Gtk.Box({
        orientation: Gtk.Orientation.VERTICAL,
        spacing: GNOME_ICON_TO_LABEL_SPACING_PIXELS,
        valign: Gtk.Align.START,
        margin_top: GNOME_TILE_PADDING_PIXELS,
        margin_bottom: GNOME_TILE_PADDING_PIXELS,
        margin_start: GNOME_TILE_PADDING_PIXELS,
        margin_end: GNOME_TILE_PADDING_PIXELS,
    });
    iconAndLabel.append(icon);
    iconAndLabel.append(label);
    const runningDot = new Gtk.Box({
        css_classes: ['app-grid-running-dot'],
        halign: Gtk.Align.CENTER,
        valign: Gtk.Align.END,
        margin_bottom: GNOME_TILE_PADDING_PIXELS - GNOME_RUNNING_DOT_OFFSET_PIXELS - GNOME_RUNNING_DOT_SIZE_PIXELS,
        opacity: 0,
        can_target: false,
    });
    const content = new Gtk.Overlay({ child: iconAndLabel });
    content.add_overlay(runningDot);
    const button = new Gtk.Button({ child: content, css_classes: ['overview-tile', ...cssClasses] });
    button.set_size_request(tileSize, tileSize);
    wrapLabelWhileHovered(button, label);
    return { button, runningDot };
}

function gridPage(items, layout, tileOf) {
    const page = new Gtk.Fixed();
    page.set_size_request(layout.pageWidth, layout.pageHeight);
    const tiles = items.map((item, index) => {
        const { x, y } = layout.positionOf(index);
        const widget = tileOf(item);
        page.put(widget, x, y);
        return { item, widget, x, y, size: layout.tileSize };
    });
    return { page, tiles };
}

function pageArrowIconName(direction) {
    const iconTheme = Gtk.IconTheme.get_for_display(Gdk.Display.get_default());
    const gnomeName = direction === NEXT_PAGE ? 'carousel-arrow-next-symbolic' : 'carousel-arrow-previous-symbolic';
    const fallbackName = direction === NEXT_PAGE ? 'go-next-symbolic' : 'go-previous-symbolic';
    return iconTheme.has_icon(gnomeName) ? gnomeName : fallbackName;
}

function pageArrow(direction, sideWidth, goToPageAt) {
    const sideMargin = Math.round((sideWidth - GNOME_PAGE_ARROW_SIZE_PIXELS) / 2);
    const arrow = new Gtk.Button({
        child: new Gtk.Image({ icon_name: pageArrowIconName(direction), pixel_size: GNOME_PAGE_ARROW_ICON_SIZE_PIXELS }),
        css_classes: ['page-navigation-arrow'],
        halign: direction === NEXT_PAGE ? Gtk.Align.END : Gtk.Align.START,
        valign: Gtk.Align.CENTER,
        margin_start: sideMargin,
        margin_end: sideMargin,
    });
    arrow.connect('clicked', () => goToPageAt(direction));
    return arrow;
}

function setShown(widget, shown) {
    widget.set_can_target(shown);
    if (shown) widget.remove_css_class('hidden');
    else widget.add_css_class('hidden');
}

function pagedView({ pages, sideWidth, initialPage = 0, allowNewPageOnDrag = false }) {
    const carousel = new Adw.Carousel({ allow_scroll_wheel: true, hexpand: true, vexpand: true });
    pages.forEach((page) => carousel.append(page));
    let dragActive = false;
    const currentPageIndex = () => Math.round(carousel.get_position());
    const currentPagePosition = () => carousel.get_position();
    const goToPage = (index, animate) => {
        const target = Math.min(Math.max(index, 0), pages.length - 1);
        if (pages.length > 0) carousel.scroll_to(pages[target], animate);
    };
    const goToPageAt = (direction) => goToPage(currentPageIndex() + direction, true);
    const previousArrow = pageArrow(PREVIOUS_PAGE, sideWidth, goToPageAt);
    const nextArrow = pageArrow(NEXT_PAGE, sideWidth, goToPageAt);
    const pagesAndArrows = new Gtk.Overlay({ child: carousel });
    pagesAndArrows.add_overlay(previousArrow);
    pagesAndArrows.add_overlay(nextArrow);
    const indicators = new Gtk.Box({ halign: Gtk.Align.CENTER, visible: pages.length > 1, css_classes: ['page-indicators'] });
    const indicatorButtons = pages.map((_, index) => {
        const indicator = new Gtk.Button({ child: new Gtk.Box({ css_classes: ['page-indicator-icon'] }), css_classes: ['page-indicator'] });
        indicator.connect('clicked', () => goToPage(index, true));
        indicators.append(indicator);
        return indicator;
    });
    const showCurrentPage = () => {
        const current = currentPageIndex();
        indicatorButtons.forEach((indicator, index) => {
            if (index === current) indicator.add_css_class('current');
            else indicator.remove_css_class('current');
        });
        setShown(previousArrow, current > 0);
        setShown(nextArrow, current < pages.length - 1 || (dragActive && allowNewPageOnDrag));
    };
    carousel.connect('notify::position', showCurrentPage);
    showCurrentPage();
    if (initialPage > 0) {
        goToPage(initialPage, false);
        showCurrentPage();
    }
    let indicatorsCanScroll = true;
    const indicatorsScroll = new Gtk.EventControllerScroll({ flags: Gtk.EventControllerScrollFlags.VERTICAL | Gtk.EventControllerScrollFlags.DISCRETE });
    indicatorsScroll.connect('scroll', (_controller, _horizontal, vertical) => {
        if (!indicatorsCanScroll || vertical === 0) return true;
        goToPageAt(vertical > 0 ? NEXT_PAGE : PREVIOUS_PAGE);
        indicatorsCanScroll = false;
        GLib.timeout_add(GLib.PRIORITY_DEFAULT, GNOME_SCROLL_TIMEOUT_MILLISECONDS, () => {
            indicatorsCanScroll = true;
            return GLib.SOURCE_REMOVE;
        });
        return true;
    });
    indicators.add_controller(indicatorsScroll);
    const widget = new Gtk.Box({ orientation: Gtk.Orientation.VERTICAL });
    widget.append(pagesAndArrows);
    widget.append(indicators);
    return {
        widget,
        pagesAndArrows,
        previousArrow,
        nextArrow,
        pageCount: pages.length,
        currentPageIndex,
        currentPagePosition,
        goToPage,
        setDragActive: (active) => {
            dragActive = active;
            showCurrentPage();
        },
        showFirstPage: () => goToPage(0, false),
    };
}

function pickedIsInside(widget, x, y, type) {
    for (let picked = widget.pick(x, y, Gtk.PickFlags.DEFAULT); picked !== null; picked = picked.get_parent()) {
        if (picked instanceof type) return true;
        if (picked === widget) return false;
    }
    return false;
}

function whenClickedOutside(widget, keeps, react) {
    const click = new Gtk.GestureClick();
    click.connect('released', (_gesture, _presses, x, y) => {
        if (!pickedIsInside(widget, x, y, keeps)) react();
    });
    widget.add_controller(click);
}

function replaceOnlyChild(box, child) {
    const previous = box.get_first_child();
    if (previous !== null) box.remove(previous);
    box.append(child);
}

function useGnomeShellIcons() {
    if (!GLib.file_test(GNOME_SHELL_ICONS_RESOURCE, GLib.FileTest.EXISTS)) return;
    Gio.resources_register(Gio.Resource.load(GNOME_SHELL_ICONS_RESOURCE));
    Gtk.IconTheme.get_for_display(Gdk.Display.get_default()).add_resource_path(GNOME_SHELL_ICONS_RESOURCE_PATH);
}

function folderDialog(application, gdkMonitor, appTileIn, dnd, folderLoader) {
    const { width: monitorWidth, height: monitorHeight } = gdkMonitor.get_geometry();
    const size = Math.min(GNOME_FOLDER_DIALOG_SIZE_PIXELS, monitorWidth - 2 * FOLDER_DIALOG_MINIMUM_SCREEN_MARGIN_PIXELS, monitorHeight - 2 * FOLDER_DIALOG_MINIMUM_SCREEN_MARGIN_PIXELS);
    const pageWidth = size - 2 * GNOME_FOLDER_DIALOG_BORDER_PIXELS;
    const sideWidth = sideWidthOf(pageWidth);
    const title = new Gtk.Label({ css_classes: ['folder-name-label'] });
    const [, titleHeight] = new Gtk.Label({ label: LABEL_HEIGHT_SAMPLE_TEXT, css_classes: ['folder-name-label'] }).measure(Gtk.Orientation.VERTICAL, -1);
    const indicatorsHeight = GNOME_PAGE_INDICATORS_HEIGHT_PIXELS + GNOME_FOLDER_DIALOG_INDICATORS_MARGIN_PIXELS;
    const pageHeightWith = (pageCount) => size - titleHeight - (pageCount > 1 ? indicatorsHeight : 0);
    const layoutWith = (pageCount) => iconGridLayout({ pageWidth, pageHeight: pageHeightWith(pageCount), sideWidth, modes: GNOME_FOLDER_GRID_MODES, fillsThePage: false });
    const itemsPerPage = layoutWith(1).columns * layoutWith(1).rows;
    const viewBox = new Gtk.Box({ vexpand: true, overflow: Gtk.Overflow.HIDDEN });
    const dialog = new Gtk.Box({ orientation: Gtk.Orientation.VERTICAL, css_classes: ['app-folder-dialog'], halign: Gtk.Align.CENTER, valign: Gtk.Align.CENTER, hexpand: true, vexpand: true, overflow: Gtk.Overflow.HIDDEN });
    dialog.set_size_request(size, size);
    dialog.append(title);
    dialog.append(viewBox);
    const shade = new Gtk.Box({ css_classes: ['app-folder-shade'] });
    shade.append(dialog);
    const window = new Astal.Window({
        application,
        namespace: NAMESPACE,
        gdkmonitor: gdkMonitor,
        anchor: Astal.WindowAnchor.TOP | Astal.WindowAnchor.BOTTOM | Astal.WindowAnchor.LEFT | Astal.WindowAnchor.RIGHT,
        exclusivity: Astal.Exclusivity.NORMAL,
        layer: Astal.Layer.OVERLAY,
        visible: false,
        child: shade,
    });
    let closing = null;
    let currentFolderId = null;
    let folderLayout = layoutWith(1);
    let folderPages = [];
    let folderMetadata = new Map();
    let folderView = null;
    let folderDragState = null;
    let dragStart = null;

    const hide = () => {
        if (closing !== null) GLib.source_remove(closing);
        closing = null;
        shade.remove_css_class('closing');
        window.set_visible(false);
    };
    const close = () => {
        if (!window.get_visible() || closing !== null) return;
        print(APP_FOLDER_CLOSED_LINE);
        shade.add_css_class('closing');
        closing = GLib.timeout_add(GLib.PRIORITY_DEFAULT, GNOME_FOLDER_DIALOG_ANIMATION_MILLISECONDS, () => {
            closing = null;
            hide();
            return GLib.SOURCE_REMOVE;
        });
    };
    const isOpen = () => window.get_visible() && closing === null;

    const applyFolderDragStyle = () => {
        if (folderDragState === null) return;
        folderMetadata.forEach((metadata, widget) => {
            if (metadata.desktopId === folderDragState.desktopId) widget.add_css_class('drag-source');
        });
    };
    const renderFolder = (initialPage = 0) => {
        folderMetadata = new Map();
        const appTileOf = appTileIn(folderLayout);
        const pageViews = folderPages.map((desktopIds, pageIndex) => {
            const pageView = gridPage(desktopIds, folderLayout, appTileOf);
            pageView.tiles.forEach((tile, index) => {
                folderMetadata.set(tile.widget, { desktopId: tile.item, pageIndex, index, widget: tile.widget });
            });
            return pageView;
        });
        folderView = pagedView({ pages: pageViews.map(({ page }) => page), sideWidth, initialPage });
        replaceOnlyChild(viewBox, folderView.widget);
        applyFolderDragStyle();
    };
    const loadFolder = (folderId, initialPage = 0) => {
        const loaded = folderLoader(folderId);
        if (loaded === null) return false;
        currentFolderId = loaded.id;
        title.set_label(loaded.name);
        folderPages = pagesOf(loaded.apps, itemsPerPage).map((page) => [...page]);
        if (folderPages.length === 0) folderPages.push([]);
        folderLayout = layoutWith(folderPages.length);
        renderFolder(Math.min(initialPage, folderPages.length - 1));
        return true;
    };
    const open = (folder) => {
        hide();
        if (!loadFolder(folder.id)) return;
        window.set_visible(true);
        print(APP_FOLDER_OPENED_LINE);
    };
    const reload = () => {
        if (!isOpen() || currentFolderId === null) return;
        const currentPage = folderView?.currentPageIndex() ?? 0;
        if (!loadFolder(currentFolderId, currentPage)) close();
    };

    const clearFolderPendingMove = () => {
        if (folderDragState?.pending === null || folderDragState?.pending === undefined) return;
        GLib.source_remove(folderDragState.pending.timer);
        folderDragState.pending = null;
    };
    const clearFolderDragTimers = () => {
        if (folderDragState === null) return;
        clearFolderPendingMove();
        if (folderDragState.arrowTimer !== null) {
            GLib.source_remove(folderDragState.arrowTimer);
            folderDragState.arrowTimer = null;
        }
        if (folderDragState.repeatTimer !== null) {
            GLib.source_remove(folderDragState.repeatTimer);
            folderDragState.repeatTimer = null;
        }
    };
    const cleanupFolderDrag = () => {
        if (folderDragState !== null) clearFolderDragTimers();
        folderMetadata.forEach((_metadata, widget) => {
            widget.remove_css_class('drag-source');
        });
        shade.remove_css_class('drop-highlight');
        folderDragState = null;
        dragStart = null;
    };
    const folderPointOf = (startX, startY, offsetX, offsetY) => {
        const { x, y } = gdkMonitor.get_geometry();
        return { x: x + startX + offsetX, y: y + startY + offsetY };
    };
    const moveFolderItem = (desktopId, page, position) => {
        moveItemBetweenPages(folderPages, desktopId, page, position, itemsPerPage);
        const currentPage = Math.min(folderView?.currentPageIndex() ?? 0, Math.max(folderPages.length - 1, 0));
        renderFolder(currentPage);
    };
    const scheduleFolderMove = (page, position) => {
        if (folderDragState === null) return;
        const pending = folderDragState.pending;
        if (pending !== null && pending.page === page && pending.position === position) return;
        clearFolderPendingMove();
        const desktopId = folderDragState.desktopId;
        const timer = GLib.timeout_add(GLib.PRIORITY_DEFAULT, GNOME_DELAYED_MOVE_TIMEOUT_MILLISECONDS, () => {
            if (folderDragState === null) return GLib.SOURCE_REMOVE;
            folderDragState.pending = null;
            moveFolderItem(desktopId, page, position);
            return GLib.SOURCE_REMOVE;
        });
        folderDragState.pending = { page, position, timer };
    };
    const folderDragOver = (context, localPoint) => {
        if (folderDragState === null) return;
        const [hasOrigin, dialogOrigin] = dialog.compute_point(shade, new Graphene.Point({ x: 0, y: 0 }));
        const withinDialog = hasOrigin
            && localPoint.x >= dialogOrigin.x && localPoint.x < dialogOrigin.x + dialog.get_width()
            && localPoint.y >= dialogOrigin.y && localPoint.y < dialogOrigin.y + dialog.get_height();
        folderDragState.hoverOutside = !withinDialog;
        if (!withinDialog) {
            clearFolderPendingMove();
            shade.add_css_class('drop-highlight');
            return;
        }
        shade.remove_css_class('drop-highlight');
        const currentPosition = folderView.currentPagePosition();
        if (Math.abs(currentPosition - Math.round(currentPosition)) > 0.01) {
            clearFolderPendingMove();
            return;
        }
        const [hasPageOrigin, pageOrigin] = folderView.pagesAndArrows.compute_point(shade, new Graphene.Point({ x: 0, y: 0 }));
        if (!hasPageOrigin) return;
        const pageX = localPoint.x - pageOrigin.x;
        const pageY = localPoint.y - pageOrigin.y;
        const currentPage = folderView.currentPageIndex();
        const pageItems = folderPages[currentPage] ?? [];
        let [targetIndex, dragLocation] = closestDropTarget(folderLayout, pageItems.length, pageX, pageY);
        if (dragLocation === DRAG_LOCATION.INVALID || dragLocation === DRAG_LOCATION.ON_ICON) {
            clearFolderPendingMove();
            return;
        }
        if (targetIndex >= 0 && pageItems[targetIndex] === context.item.id) {
            clearFolderPendingMove();
            return;
        }
        let sourcePage = -1;
        let sourcePosition = -1;
        folderPages.forEach((pageItemsOnPage, pageIndex) => {
            const index = pageItemsOnPage.indexOf(folderDragState.desktopId);
            if (index >= 0) {
                sourcePage = pageIndex;
                sourcePosition = index;
            }
        });
        [targetIndex] = adjustedDropTarget(folderLayout, sourcePage, sourcePosition, currentPage, targetIndex, dragLocation, false);
        scheduleFolderMove(currentPage, targetIndex);
    };
    const folderDragAccept = (context, localPoint) => {
        if (folderDragState === null) return false;
        const [hasOrigin, dialogOrigin] = dialog.compute_point(shade, new Graphene.Point({ x: 0, y: 0 }));
        const withinDialog = hasOrigin
            && localPoint.x >= dialogOrigin.x && localPoint.x < dialogOrigin.x + dialog.get_width()
            && localPoint.y >= dialogOrigin.y && localPoint.y < dialogOrigin.y + dialog.get_height();
        if (!withinDialog) {
            const desktopId = context.item.id;
            removeAppFromFolder(currentFolderId, desktopId);
            close();
            return true;
        }
        if (folderDragState.pending !== null) {
            const { page, position } = folderDragState.pending;
            const desktopId = folderDragState.desktopId;
            clearFolderPendingMove();
            moveFolderItem(desktopId, page, position);
        }
        const settings = folderSettingsFor(currentFolderId);
        settings.set_strv('apps', folderPages.flat());
        return true;
    };
    const folderDragTarget = {
        dragOver: folderDragOver,
        acceptDrop: folderDragAccept,
        dragLeave: () => {
            clearFolderPendingMove();
            shade.remove_css_class('drop-highlight');
        },
    };

    const dragGesture = new Gtk.GestureDrag();
    dragGesture.set_propagation_phase(Gtk.PropagationPhase.CAPTURE);
    let pendingFolderDrag = null;
    dragGesture.connect('drag-begin', (gesture, startX, startY) => {
        pendingFolderDrag = null;
        const deny = () => gesture.set_state(Gtk.EventSequenceState.DENIED);
        if (!window.get_visible() || closing !== null || folderDragState !== null) return deny();
        let picked = shade.pick(startX, startY, Gtk.PickFlags.DEFAULT);
        let metadata = null;
        while (picked !== null) {
            metadata = folderMetadata.get(picked) ?? null;
            if (metadata !== null) break;
            if (picked === shade) break;
            picked = picked.get_parent();
        }
        if (metadata === null) return deny();
        pendingFolderDrag = { metadata, startX, startY };
    });
    dragGesture.connect('drag-update', (_gesture, offsetX, offsetY) => {
        if (folderDragState === null) {
            if (pendingFolderDrag === null) return;
            if (Math.abs(offsetX) < DRAG_START_THRESHOLD_PIXELS && Math.abs(offsetY) < DRAG_START_THRESHOLD_PIXELS) return;
            const { metadata, startX, startY } = pendingFolderDrag;
            pendingFolderDrag = null;
            const desktopId = metadata.desktopId;
            folderDragState = {
                desktopId,
                pending: null,
                arrowTimer: null,
                repeatTimer: null,
                hoverOutside: false,
            };
            metadata.widget.add_css_class('drag-source');
            dragStart = { x: startX, y: startY };
            const appInfo = GioUnix.DesktopAppInfo.new(desktopId);
            const context = {
                sourceType: 'folderDialog',
                sourceMonitor: gdkMonitor,
                sourceFolderId: currentFolderId,
                item: { kind: 'app', id: desktopId, name: appInfo?.get_display_name() ?? desktopId },
            };
            const started = dnd.start(
                context,
                folderPointOf(startX, startY, offsetX, offsetY),
                {
                    onEnd: () => {
                        suppressClicks();
                        cleanupFolderDrag();
                    },
                },
                gdkMonitor,
            );
            if (!started) cleanupFolderDrag();
            return;
        }
        if (dragStart === null || !dnd.isDragging()) return;
        dnd.update(folderPointOf(dragStart.x, dragStart.y, offsetX, offsetY));
    });
    dragGesture.connect('drag-end', (_gesture, offsetX, offsetY) => {
        const startX = dragStart?.x ?? pendingFolderDrag?.startX;
        const startY = dragStart?.y ?? pendingFolderDrag?.startY;
        pendingFolderDrag = null;
        if (startX === undefined || startY === undefined || !dnd.isDragging()) return;
        suppressClicks();
        dnd.end(folderPointOf(startX, startY, offsetX, offsetY));
    });
    dragGesture.connect('cancel', () => {
        pendingFolderDrag = null;
        if (!dnd.isDragging()) return;
        suppressClicks();
        dnd.cancel();
    });
    shade.add_controller(dragGesture);

    whenClickedOutside(shade, Gtk.Button, () => {
        if (clicksAreSuppressed()) return;
        close();
    });
    return {
        open,
        close,
        reload,
        isOpen,
        dragTarget: folderDragTarget,
        dragOver: folderDragOver,
        acceptDrop: folderDragAccept,
        dragLeave: cleanupFolderDrag,
        destroy: () => {
            cleanupFolderDrag();
            if (closing !== null) GLib.source_remove(closing);
            window.destroy();
        },
    };
}
function appGridBox(gdkMonitor) {
    const { width, height } = gdkMonitor.get_geometry();
    const spacing = Math.round(height * GNOME_VERTICAL_SPACING_RATIO);
    const top = OVERVIEW_TOP_MARGIN_PIXELS + Math.round(height * WORKSPACE_STRIP_HEIGHT_FRACTION) + spacing;
    const bottom = OVERVIEW_BOTTOM_MARGIN_PIXELS;
    return { top, bottom, pageWidth: width, pageHeight: height - top - bottom - GNOME_PAGE_INDICATORS_HEIGHT_PIXELS };
}

function easeInOutQuad(amount) {
    const progress = Math.min(Math.max(amount, 0), 1);
    if (progress < 0.5) return 2 * progress * progress;
    return 1 - Math.pow(-2 * progress + 2, 2) / 2;
}

const GridOpeningAnimationLayer = GObject.registerClass(
class GridOpeningAnimationLayer extends Gtk.Widget {
    tiles = [];
    elapsedMicroseconds = 0;

    vfunc_snapshot(snapshot) {
        for (const tile of this.tiles) {
            const localElapsed = this.elapsedMicroseconds - tile.delayMicroseconds;
            const movement = easeInOutQuad(localElapsed / GNOME_GRID_OPEN_DURATION_MICROSECONDS);
            const opacity = easeInOutQuad(localElapsed / GNOME_GRID_OPEN_FADE_MICROSECONDS);
            if (opacity <= 0) continue;
            const x = tile.startX + (tile.finalX - tile.startX) * movement;
            const y = tile.startY + (tile.finalY - tile.startY) * movement;
            const width = tile.size * (tile.startScaleX + (1 - tile.startScaleX) * movement);
            const height = tile.size * (tile.startScaleY + (1 - tile.startScaleY) * movement);
            if (opacity < 1) snapshot.push_opacity(opacity);
            snapshot.append_texture(tile.texture, new Graphene.Rect({ origin: { x, y }, size: { width, height } }));
            if (opacity < 1) snapshot.pop();
        }
    }
});

export function createAppGrid(application, gdkMonitor, launcher, sourceBoundsOf, dnd) {
    useGnomeShellIcons();
    const { top, bottom, pageWidth, pageHeight } = appGridBox(gdkMonitor);
    const sideWidth = sideWidthOf(pageWidth);
    const layout = iconGridLayout({ pageWidth, pageHeight, sideWidth, modes: GNOME_GRID_MODES, fillsThePage: true });
    const itemsPerPage = layout.columns * layout.rows;
    const content = new Gtk.Box();
    const window = new Astal.Window({
        application,
        namespace: NAMESPACE,
        gdkmonitor: gdkMonitor,
        anchor: Astal.WindowAnchor.TOP | Astal.WindowAnchor.BOTTOM | Astal.WindowAnchor.LEFT | Astal.WindowAnchor.RIGHT,
        exclusivity: Astal.Exclusivity.IGNORE,
        layer: Astal.Layer.OVERLAY,
        margin_top: top,
        margin_bottom: bottom,
        child: content,
    });
    const animationLayer = new GridOpeningAnimationLayer({ hexpand: true, vexpand: true, can_target: false });
    const animationWindow = new Astal.Window({
        application,
        namespace: NAMESPACE,
        gdkmonitor: gdkMonitor,
        anchor: Astal.WindowAnchor.TOP | Astal.WindowAnchor.BOTTOM | Astal.WindowAnchor.LEFT | Astal.WindowAnchor.RIGHT,
        exclusivity: Astal.Exclusivity.IGNORE,
        layer: Astal.Layer.OVERLAY,
        child: animationLayer,
    });
    const applyAnimationInputRegion = makeInputTransparent(animationWindow);
    let gridRunningDots = [];
    let folderRunningDots = [];
    let pageViews = [];
    let animationTiles = [];
    let localPages = [];
    let tileMetadata = new Map();
    let itemTileWidgets = new Map();
    let view = null;
    let gridIsOpen = false;
    let openingAnimationTick = null;
    let openingAnimationGeneration = 0;
    let scrubElapsedMicroseconds = null;
    let scrubTotalDuration = 0;
    let reverseTick = null;
    let hideTilesTimer = null;
    let textureCaptureTimer = null;
    let gridDragState = null;
    let gridDragStart = null;
    const showWhetherRunning = ({ desktopId, runningDot }) => runningDot.set_opacity(launcher.isRunning(desktopId) ? 1 : 0);
    const showRunning = () => {
        [...gridRunningDots, ...folderRunningDots].forEach(showWhetherRunning);
        animationTiles = [];
        if (!gridIsOpen) scheduleTextureCapture();
    };
    const appTileParts = (desktopId, tileLayout) => {
        const appInfo = GioUnix.DesktopAppInfo.new(desktopId);
        const icon = new Gtk.Image({ gicon: appInfo.get_icon(), pixel_size: tileLayout.iconSize });
        return tile({ icon, name: appInfo.get_display_name(), tileSize: tileLayout.tileSize, cssClasses: [] });
    };
    const appTile = (desktopId, tileLayout, runningDots) => {
        const { button, runningDot } = appTileParts(desktopId, tileLayout);
        button.connect('clicked', () => {
            if (clicksAreSuppressed()) return;
            launcher.activate(desktopId);
        });
        runningDots.push({ desktopId, runningDot });
        showWhetherRunning({ desktopId, runningDot });
        return button;
    };
    const folderLoader = (folderId) => {
        const folder = folderOf(folderId, installedApps());
        return folder.apps.length === 0 ? null : folder;
    };
    const folder = folderDialog(application, gdkMonitor, (folderLayout) => {
        folderRunningDots = [];
        return (desktopId) => appTile(desktopId, folderLayout, folderRunningDots);
    }, dnd, folderLoader);
    const folderTileParts = (item) => tile({
        icon: folderIcon(item.apps, layout.iconSize),
        name: item.name,
        tileSize: layout.tileSize,
        cssClasses: ['app-folder'],
    });
    const folderTileOf = (item) => {
        const { button } = folderTileParts(item);
        button.connect('clicked', () => {
            if (clicksAreSuppressed()) return;
            folder.open(item);
        });
        return button;
    };
    const tileOf = (item) => (item.kind === 'folder' ? folderTileOf(item) : appTile(item.id, layout, gridRunningDots));
    const forEachTile = (react) => pageViews.forEach(({ tiles }) => tiles.forEach(react));
    const cancelTextureCapture = () => {
        if (textureCaptureTimer === null) return;
        GLib.source_remove(textureCaptureTimer);
        textureCaptureTimer = null;
    };
    const captureAnimationTiles = () => {
        const firstPage = pageViews[0];
        const native = window.get_native();
        const renderer = native?.get_renderer?.() ?? null;
        if (firstPage === undefined || renderer === null || firstPage.page.get_width() === 0) return false;
        const capturedTiles = [];
        for (const tile of firstPage.tiles) {
            const opacity = tile.widget.get_opacity();
            tile.widget.set_opacity(1);
            const snapshot = new Gtk.Snapshot();
            firstPage.page.snapshot_child(tile.widget, snapshot);
            tile.widget.set_opacity(opacity);
            const node = snapshot.to_node();
            if (node === null) return false;
            const viewport = new Graphene.Rect({
                origin: { x: tile.x, y: tile.y },
                size: { width: tile.size, height: tile.size },
            });
            capturedTiles.push({ ...tile, texture: renderer.render_texture(node, viewport) });
        }
        animationTiles = capturedTiles;
        return true;
    };
    function scheduleTextureCapture() {
        cancelTextureCapture();
        textureCaptureTimer = GLib.timeout_add(GLib.PRIORITY_DEFAULT, TILE_TEXTURE_CAPTURE_DELAY_MILLISECONDS, () => {
            textureCaptureTimer = null;
            if (!gridIsOpen && animationTiles.length === 0) captureAnimationTiles();
            return GLib.SOURCE_REMOVE;
        });
    }
    const showAllTiles = () => forEachTile(({ widget }) => {
        widget.set_opacity(1);
        widget.set_can_target(true);
    });
    const hideAllTiles = () => forEachTile(({ widget }) => {
        widget.set_opacity(0);
        widget.set_can_target(false);
    });
    const stopOpeningAnimation = () => {
        openingAnimationGeneration += 1;
        if (reverseTick !== null) {
            animationLayer.remove_tick_callback(reverseTick);
            reverseTick = null;
        }
        if (openingAnimationTick === null) return;
        animationLayer.remove_tick_callback(openingAnimationTick);
        openingAnimationTick = null;
    };
    const cancelHideTilesTimer = () => {
        if (hideTilesTimer === null) return;
        GLib.source_remove(hideTilesTimer);
        hideTilesTimer = null;
    };
    const scheduleHideTiles = () => {
        cancelHideTilesTimer();
        hideTilesTimer = GLib.timeout_add(GLib.PRIORITY_DEFAULT, GNOME_GRID_CLOSE_MILLISECONDS, () => {
            hideTilesTimer = null;
            if (gridIsOpen) return GLib.SOURCE_REMOVE;
            stopOpeningAnimation();
            animationLayer.tiles = [];
            animationWindow.set_visible(false);
            hideAllTiles();
            scheduleTextureCapture();
            return GLib.SOURCE_REMOVE;
        });
    };
    const buildOpeningClones = () => {
        const firstPage = pageViews[0];
        if (firstPage === undefined || firstPage.tiles.length === 0) return null;
        if (animationTiles.length !== firstPage.tiles.length) captureAnimationTiles();
        if (animationTiles.length !== firstPage.tiles.length) return null;
        const { width: monitorWidth, height: monitorHeight } = gdkMonitor.get_geometry();
        const source = sourceBoundsOf?.() ?? { x: monitorWidth / 2 - 32, y: monitorHeight - 64, width: 64, height: 64 };
        const sourceCenterX = source.x + source.width / 2;
        const sourceCenterY = source.y + source.height / 2;
        const sourceScaledWidth = source.width / 2;
        const sourceScaledHeight = source.height / 2;
        const clones = animationTiles.map(({ x, y, size, texture }) => {
            const finalX = x;
            const finalY = top + y;
            const startScaleX = sourceScaledWidth / size;
            const startScaleY = sourceScaledHeight / size;
            const startSpread = Math.min(startScaleX, startScaleY);
            return {
                texture,
                size,
                finalX,
                finalY,
                startX: sourceCenterX + (finalX + size / 2 - sourceCenterX) * startSpread - (size * startScaleX) / 2,
                startY: sourceCenterY + (finalY + size / 2 - sourceCenterY) * startSpread - (size * startScaleY) / 2,
                startScaleX,
                startScaleY,
                distance: Math.hypot(finalX - source.x, finalY - source.y),
            };
        });
        const distances = clones.map(({ distance }) => distance);
        const minimumDistance = Math.min(...distances);
        const maximumDistance = Math.max(...distances);
        const normalization = maximumDistance - minimumDistance;
        clones.forEach((clone) => {
            const normalizationAmount = normalization > 0 ? (clone.distance - minimumDistance) / normalization : 0;
            clone.delayMicroseconds = (1 - normalizationAmount) * GNOME_GRID_OPEN_MAXIMUM_DELAY_MICROSECONDS;
        });
        const totalDuration = Math.max(...clones.map(({ delayMicroseconds }) => delayMicroseconds)) + GNOME_GRID_OPEN_DURATION_MICROSECONDS;
        return { clones, totalDuration };
    };
    const startTimedOpening = (built, startElapsedMicroseconds) => {
        scrubTotalDuration = built.totalDuration;
        animationLayer.tiles = built.clones;
        animationLayer.elapsedMicroseconds = startElapsedMicroseconds;
        animationLayer.queue_draw();
        const generation = openingAnimationGeneration;
        let startedAt = null;
        openingAnimationTick = animationLayer.add_tick_callback((_widget, frameClock) => {
            const frameTime = frameClock.get_frame_time();
            startedAt ??= frameTime;
            const elapsed = startElapsedMicroseconds + (frameTime - startedAt);
            animationLayer.elapsedMicroseconds = elapsed;
            animationLayer.queue_draw();
            if (elapsed < built.totalDuration) return GLib.SOURCE_CONTINUE;
            openingAnimationTick = null;
            GLib.idle_add(GLib.PRIORITY_DEFAULT_IDLE, () => {
                if (!gridIsOpen || generation !== openingAnimationGeneration) return GLib.SOURCE_REMOVE;
                scrubElapsedMicroseconds = null;
                animationLayer.tiles = [];
                showAllTiles();
                animationWindow.set_visible(false);
                window.queue_draw();
                view.widget.queue_draw();
                return GLib.SOURCE_REMOVE;
            });
            return GLib.SOURCE_REMOVE;
        });
    };
    const startReverseOpening = () => {
        const startElapsedMicroseconds = scrubElapsedMicroseconds;
        let startedAt = null;
        reverseTick = animationLayer.add_tick_callback((_widget, frameClock) => {
            const frameTime = frameClock.get_frame_time();
            startedAt ??= frameTime;
            const elapsed = startElapsedMicroseconds - (frameTime - startedAt);
            animationLayer.elapsedMicroseconds = Math.max(elapsed, 0);
            animationLayer.queue_draw();
            if (elapsed > 0) return GLib.SOURCE_CONTINUE;
            reverseTick = null;
            scrubElapsedMicroseconds = null;
            animationLayer.tiles = [];
            animationWindow.set_visible(false);
            hideAllTiles();
            scheduleTextureCapture();
            return GLib.SOURCE_REMOVE;
        });
    };
    const findItemPosition = (key) => {
        for (let pageIndex = 0; pageIndex < localPages.length; pageIndex++) {
            const index = localPages[pageIndex].findIndex((item) => itemKey(item) === key);
            if (index >= 0) return [pageIndex, index];
        }
        return [-1, -1];
    };
    const findItemByKey = (key) => {
        for (const page of localPages) {
            const item = page.find((candidate) => itemKey(candidate) === key);
            if (item !== undefined) return item;
        }
        return null;
    };
    const removeKeyFromPages = (key, spliceEmpty = false) => {
        for (let pageIndex = 0; pageIndex < localPages.length; pageIndex++) {
            const index = localPages[pageIndex].findIndex((item) => itemKey(item) === key);
            if (index < 0) continue;
            const [removedItem] = localPages[pageIndex].splice(index, 1);
            if (spliceEmpty && localPages[pageIndex].length === 0) localPages.splice(pageIndex, 1);
            return { item: removedItem, pageIndex, index };
        }
        return null;
    };
    const pruneEmptyPages = () => {
        const nonEmpty = localPages.filter((page) => page.length > 0);
        localPages = nonEmpty.length > 0 ? nonEmpty : [[]];
    };
    const removeFavoriteByDesktopId = (desktopId) => {
        const favorites = shellSettings.get_strv(FAVORITES_KEY);
        if (!favorites.includes(desktopId)) return;
        shellSettings.set_strv(FAVORITES_KEY, favorites.filter((id) => id !== desktopId));
    };
    const applyGridDragStyle = () => {
        if (gridDragState === null) return;
        const widget = itemTileWidgets.get(gridDragState.key);
        if (widget !== undefined) widget.add_css_class('drag-source');
    };
    const stopArrowTimers = () => {
        if (gridDragState === null) return;
        const arrow = gridDragState.arrow;
        if (arrow.timer !== null) {
            GLib.source_remove(arrow.timer);
            arrow.timer = null;
        }
        if (arrow.repeatTimer !== null) {
            GLib.source_remove(arrow.repeatTimer);
            arrow.repeatTimer = null;
        }
        arrow.direction = 0;
        arrow.lastOvershoot = -1;
    };
    const cancelGridPendingMove = () => {
        if (gridDragState === null || gridDragState.pending === null) return;
        GLib.source_remove(gridDragState.pending.timer);
        gridDragState.pending = null;
    };
    const cancelGridPreviewTimer = () => {
        if (gridDragState === null || gridDragState.previewTimer === null) return;
        GLib.source_remove(gridDragState.previewTimer);
        gridDragState.previewTimer = null;
    };
    const clearGridHover = () => {
        if (gridDragState === null) return;
        cancelGridPreviewTimer();
        if (gridDragState.hoverWidget !== null) {
            gridDragState.hoverWidget.remove_css_class('drop');
            gridDragState.hoverWidget.remove_css_class('folder-preview');
            gridDragState.hoverWidget = null;
        }
        gridDragState.hoverTarget = null;
    };
    const cleanupGridDrag = () => {
        if (gridDragState === null) return;
        cancelGridPendingMove();
        cancelGridPreviewTimer();
        stopArrowTimers();
        if (gridDragState.hoverWidget !== null) {
            gridDragState.hoverWidget.remove_css_class('drop');
            gridDragState.hoverWidget.remove_css_class('folder-preview');
        }
        itemTileWidgets.forEach((widget) => {
            widget.remove_css_class('drag-source');
            widget.remove_css_class('drop');
            widget.remove_css_class('folder-preview');
        });
        tileMetadata.forEach((_metadata, widget) => {
            widget.remove_css_class('drag-source');
            widget.remove_css_class('drop');
            widget.remove_css_class('folder-preview');
        });
        view?.setDragActive(false);
        gridDragState = null;
        gridDragStart = null;
    };
    const gridPointOf = (startX, startY, offsetX, offsetY) => {
        const { x, y } = gdkMonitor.get_geometry();
        return { x: x + startX + offsetX, y: y + top + startY + offsetY };
    };
    const renderPages = ({ preservePage = false } = {}) => {
        stopOpeningAnimation();
        scrubElapsedMicroseconds = null;
        const previousPage = preservePage && view !== null ? view.currentPageIndex() : 0;
        gridRunningDots = [];
        animationTiles = [];
        tileMetadata = new Map();
        itemTileWidgets = new Map();
        pageViews = localPages.map((items, pageIndex) => {
            const pageView = gridPage(items, layout, tileOf);
            pageView.tiles.forEach((tile, index) => {
                const metadata = { item: tile.item, key: itemKey(tile.item), pageIndex, index, widget: tile.widget };
                tileMetadata.set(tile.widget, metadata);
                itemTileWidgets.set(metadata.key, tile.widget);
            });
            return pageView;
        });
        view = pagedView({ pages: pageViews.map(({ page }) => page), sideWidth, initialPage: previousPage, allowNewPageOnDrag: true });
        whenClickedOutside(view.pagesAndArrows, Gtk.Button, () => {
            if (openingAnimationTick === null && scrubElapsedMicroseconds === null && !dnd.isDragging() && !clicksAreSuppressed()) print(HIDE_APP_GRID_LINE);
        });
        replaceOnlyChild(content, view.widget);
        animationLayer.tiles = [];
        animationWindow.set_visible(false);
        if (gridDragState !== null) view.setDragActive(true);
        if (gridIsOpen) showAllTiles();
        else hideAllTiles();
        applyGridDragStyle();
    };
    const refill = ({ keepFolder = false, keepPage = false } = {}) => {
        if (!keepFolder) folder.close();
        stopOpeningAnimation();
        cancelHideTilesTimer();
        cancelTextureCapture();
        if (gridDragState !== null && !dnd.isDragging()) cleanupGridDrag();
        localPages = appGridPages(itemsPerPage).map((page) => page.map((item) => (item.kind === 'folder' ? { ...item, apps: [...item.apps] } : { ...item })));
        if (localPages.length === 0) localPages.push([]);
        renderPages({ preservePage: keepPage && gridIsOpen });
        if (keepFolder) folder.reload();
        if (!gridIsOpen) scheduleTextureCapture();
    };
    const newGridDragState = (key, item, context) => ({
        key,
        item,
        context,
        pending: null,
        previewTimer: null,
        previewWidget: null,
        hoverWidget: null,
        hoverTarget: null,
        arrow: { direction: 0, timer: null, repeatTimer: null, lastOvershoot: -1 },
    });
    const ensureGridDragSource = (context) => {
        if (gridDragState !== null && gridDragState.context === context) return true;
        const key = itemKey(context.item);
        let item = findItemByKey(key);
        if (item === null) {
            if (context.sourceType !== 'dash' && context.sourceType !== 'dashRunning') return false;
            item = { kind: 'app', id: context.item.id, name: context.item.name };
            if (localPages.length === 0) localPages.push([]);
            const lastPage = localPages.at(-1);
            if (lastPage.length >= itemsPerPage) localPages.push([item]);
            else lastPage.push(item);
            gridDragState = newGridDragState(key, item, context);
            renderPages({ preservePage: true });
        } else {
            gridDragState = newGridDragState(key, item, context);
            applyGridDragStyle();
        }
        view?.setDragActive(true);
        return true;
    };
    const canSwitchPage = (direction) => {
        const target = view.currentPageIndex() + direction;
        return target >= 0 && target < view.pageCount;
    };
    const switchPage = (direction) => {
        if (!canSwitchPage(direction)) return;
        view.goToPage(view.currentPageIndex() + direction, true);
    };
    const startArrowRepeat = (direction) => {
        if (gridDragState.arrow.repeatTimer !== null) return;
        gridDragState.arrow.repeatTimer = GLib.timeout_add(GLib.PRIORITY_DEFAULT, GNOME_DRAG_PAGE_SWITCH_REPEAT_TIMEOUT_MILLISECONDS, () => {
            if (gridDragState === null || gridDragState.arrow.direction !== direction) return GLib.SOURCE_REMOVE;
            switchPage(direction);
            return GLib.SOURCE_CONTINUE;
        });
    };
    const updateArrowHover = (direction, pageX) => {
        if (gridDragState === null) return;
        const arrow = gridDragState.arrow;
        const singleMonitor = Gdk.Display.get_default().get_monitors().get_n_items() === 1;
        const edgeDirection = singleMonitor && pageX <= GNOME_DRAG_PAGE_SWITCH_IMMEDIATELY_THRESHOLD_PIXELS
            ? -1
            : singleMonitor && pageX >= pageWidth - GNOME_DRAG_PAGE_SWITCH_IMMEDIATELY_THRESHOLD_PIXELS ? 1 : 0;
        if (edgeDirection !== 0 && canSwitchPage(edgeDirection)) {
            if (arrow.lastOvershoot === -1) {
                stopArrowTimers();
                arrow.direction = edgeDirection;
                switchPage(edgeDirection);
                startArrowRepeat(edgeDirection);
                arrow.lastOvershoot = pageX;
            }
            return;
        }
        if (arrow.lastOvershoot !== -1) stopArrowTimers();
        if (direction === 0) {
            if (arrow.direction !== 0) stopArrowTimers();
            return;
        }
        if (arrow.direction === direction) return;
        stopArrowTimers();
        arrow.direction = direction;
        if (!canSwitchPage(direction)) return;
        arrow.timer = GLib.timeout_add(GLib.PRIORITY_DEFAULT, GNOME_DRAG_PAGE_SWITCH_INITIAL_TIMEOUT_MILLISECONDS, () => {
            if (gridDragState === null || gridDragState.arrow.direction !== direction) return GLib.SOURCE_REMOVE;
            arrow.timer = null;
            switchPage(direction);
            startArrowRepeat(direction);
            return GLib.SOURCE_REMOVE;
        });
    };
    const setGridHover = (target, widget) => {
        if (gridDragState === null) return;
        const same = gridDragState.hoverTarget !== null
            && gridDragState.hoverTarget.type === target.type
            && gridDragState.hoverTarget.key === target.key
            && gridDragState.hoverTarget.direction === target.direction
            && gridDragState.hoverWidget === widget;
        if (same) return;
        clearGridHover();
        gridDragState.hoverTarget = target;
        if (widget === null) return;
        gridDragState.hoverWidget = widget;
        if (target.type === 'folder') {
            widget.add_css_class('drop');
        } else if (target.type === 'app') {
            gridDragState.previewTimer = GLib.timeout_add(GLib.PRIORITY_DEFAULT, GNOME_FOLDER_PREVIEW_TIMEOUT_MILLISECONDS, () => {
                gridDragState.previewTimer = null;
                if (gridDragState !== null && gridDragState.hoverTarget === target) {
                    widget.add_css_class('drop');
                    widget.add_css_class('folder-preview');
                    gridDragState.previewWidget = widget;
                }
                return GLib.SOURCE_REMOVE;
            });
        }
    };
    const scheduleGridDelayedMove = (page, position) => {
        if (gridDragState === null) return;
        const pending = gridDragState.pending;
        if (pending !== null && pending.page === page && pending.position === position) return;
        cancelGridPendingMove();
        const key = gridDragState.key;
        const timer = GLib.timeout_add(GLib.PRIORITY_DEFAULT, GNOME_DELAYED_MOVE_TIMEOUT_MILLISECONDS, () => {
            if (gridDragState === null) return GLib.SOURCE_REMOVE;
            gridDragState.pending = null;
            clearGridHover();
            moveItemBetweenPages(localPages, key, page, position, itemsPerPage);
            renderPages({ preservePage: true });
            return GLib.SOURCE_REMOVE;
        });
        gridDragState.pending = { page, position, timer };
    };
    const applyGridPendingMoveNow = () => {
        if (gridDragState === null || gridDragState.pending === null) return;
        const { page, position } = gridDragState.pending;
        cancelGridPendingMove();
        moveItemBetweenPages(localPages, gridDragState.key, page, position, itemsPerPage);
    };
    const moveToAdjacentPageForDrop = (key, direction) => {
        const current = view.currentPageIndex();
        const removed = removeKeyFromPages(key, true);
        if (removed === null) return -1;
        if (direction === -1) {
            const startPage = Math.max(0, current - 1);
            let targetPage = -1;
            for (let pageIndex = startPage; pageIndex < localPages.length; pageIndex++) {
                if (localPages[pageIndex].length < itemsPerPage) {
                    targetPage = pageIndex;
                    break;
                }
            }
            if (targetPage === -1) {
                if (localPages.length === 0) localPages.push([]);
                targetPage = localPages.length - 1;
                localPages[targetPage].push(removed.item);
                if (localPages[targetPage].length > itemsPerPage) {
                    const overflow = localPages[targetPage].splice(itemsPerPage);
                    localPages.push(overflow);
                    targetPage = localPages.length - 1;
                }
                return targetPage;
            }
            localPages[targetPage].push(removed.item);
            return targetPage;
        }
        const desiredPage = current + 1;
        if (desiredPage >= localPages.length) {
            localPages.push([removed.item]);
            return localPages.length - 1;
        }
        let targetPage = -1;
        for (let pageIndex = desiredPage; pageIndex < localPages.length; pageIndex++) {
            if (localPages[pageIndex].length < itemsPerPage) {
                targetPage = pageIndex;
                break;
            }
        }
        if (targetPage === -1) {
            localPages.push([removed.item]);
            return localPages.length - 1;
        }
        localPages[targetPage].push(removed.item);
        return targetPage;
    };
    const gridDragOver = (context, localPoint) => {
        if (folder.isOpen()) {
            folder.dragOver(context, localPoint);
            return;
        }
        if (!gridIsOpen) return;
        if (!ensureGridDragSource(context)) return;
        const pagePosition = view.currentPagePosition();
        if (Math.abs(pagePosition - Math.round(pagePosition)) > 0.01) {
            cancelGridPendingMove();
            return;
        }
        const pageX = localPoint.x;
        const pageY = localPoint.y - top;
        const currentPage = view.currentPageIndex();
        const arrowDirection = pageX < sideWidth ? -1 : pageX > pageWidth - sideWidth ? 1 : 0;
        if (arrowDirection !== 0 && (arrowDirection === 1 || currentPage > 0)) {
            cancelGridPendingMove();
            stopArrowTimers();
            setGridHover({ type: 'pageArrow', key: null, direction: arrowDirection }, null);
            updateArrowHover(arrowDirection, pageX);
            return;
        }
        updateArrowHover(0, pageX);
        const currentPageItems = localPages[currentPage] ?? [];
        let [rawIndex, rawLocation] = closestDropTarget(layout, currentPageItems.length, pageX, pageY);
        if (rawLocation === DRAG_LOCATION.INVALID) {
            clearGridHover();
            cancelGridPendingMove();
            return;
        }
        const hoveredItem = rawIndex >= 0 ? currentPageItems[rawIndex] : null;
        const hoveredWidget = rawIndex >= 0 ? pageViews[currentPage]?.tiles[rawIndex]?.widget ?? null : null;
        const pointerTileX = rawIndex >= 0 ? pageX - layout.positionOf(rawIndex).x : 0;
        const withinLeeway = rawIndex >= 0 && (pointerTileX < GNOME_DIVIDER_LEEWAY_PIXELS || pointerTileX > layout.tileSize - GNOME_DIVIDER_LEEWAY_PIXELS);
        const sourceItem = gridDragState.item;
        const sourcePageContext = context.sourceType === 'appGrid';
        const canDropOnFolder = !withinLeeway && sourcePageContext
            && sourceItem.kind === 'app' && hoveredItem?.kind === 'folder'
            && context.item.id !== hoveredItem.id
            && !(hoveredItem.apps ?? []).includes(context.item.id);
        const canDropOnApp = !withinLeeway && sourcePageContext
            && sourceItem.kind === 'app' && hoveredItem?.kind === 'app'
            && context.item.id !== hoveredItem.id;
        if (canDropOnFolder) {
            cancelGridPendingMove();
            setGridHover({ type: 'folder', key: itemKey(hoveredItem), folderId: hoveredItem.id, direction: 0 }, hoveredWidget);
            return;
        }
        if (canDropOnApp) {
            cancelGridPendingMove();
            setGridHover({ type: 'app', key: itemKey(hoveredItem), itemId: hoveredItem.id, direction: 0 }, hoveredWidget);
            return;
        }
        clearGridHover();
        if (rawLocation === DRAG_LOCATION.ON_ICON || rawLocation === DRAG_LOCATION.INVALID) {
            cancelGridPendingMove();
            return;
        }
        if (rawIndex >= 0 && hoveredItem !== null && itemKey(hoveredItem) === gridDragState.key) {
            cancelGridPendingMove();
            return;
        }
        const [sourcePage, sourcePosition] = findItemPosition(gridDragState.key);
        const [, targetPosition] = adjustedDropTarget(layout, sourcePage, sourcePosition, currentPage, rawIndex, rawLocation, true);
        scheduleGridDelayedMove(currentPage, targetPosition);
    };
    const gridDragAccept = (context, localPoint) => {
        if (folder.isOpen()) return folder.acceptDrop(context, localPoint);
        if (gridDragState === null || !gridIsOpen) return false;
        const hover = gridDragState.hoverTarget;
        if (hover?.type === 'pageArrow') {
            const realPage = moveToAdjacentPageForDrop(gridDragState.key, hover.direction);
            savePageLayout(localPages);
            if (realPage >= 0) view.goToPage(realPage, false);
            return true;
        }
        if (hover?.type === 'folder') {
            addAppToFolder(hover.folderId, context.item.id);
            removeKeyFromPages(gridDragState.key);
            pruneEmptyPages();
            savePageLayout(localPages);
            return true;
        }
        if (hover?.type === 'app') {
            const sourceKey = gridDragState.key;
            const targetKey = hover.key;
            const [targetPage, targetPosition] = findItemPosition(targetKey);
            const [sourcePage, sourcePosition] = findItemPosition(sourceKey);
            if (targetPage === -1 || sourcePage === -1) return false;
            const folderItem = createFolderWithApps([hover.itemId, context.item.id]);
            if (folderItem === null) return false;
            let folderPosition = targetPosition;
            if (sourcePage === targetPage && sourcePosition < targetPosition) folderPosition--;
            removeKeyFromPages(sourceKey);
            removeKeyFromPages(targetKey);
            const insertPage = Math.min(targetPage, localPages.length - 1);
            localPages[insertPage].splice(Math.min(Math.max(folderPosition, 0), localPages[insertPage].length), 0, folderItem);
            spillOverfullPages(localPages, itemsPerPage, insertPage);
            pruneEmptyPages();
            savePageLayout(localPages);
            return true;
        }
        applyGridPendingMoveNow();
        savePageLayout(localPages);
        if (context.sourceType === 'dash' || context.sourceType === 'dashRunning') removeFavoriteByDesktopId(context.item.id);
        return true;
    };
    const gridDragTarget = {
        hitTest(localPoint, context) {
            if (folder.isOpen()) return context.sourceType === 'folderDialog';
            if (!gridIsOpen) return false;
            return localPoint.y >= top && localPoint.y < top + pageHeight + GNOME_PAGE_INDICATORS_HEIGHT_PIXELS;
        },
        dragOver(context, localPoint) {
            if (context.sourceType === 'folderDialog') {
                folder.dragOver(context, localPoint);
                return;
            }
            gridDragOver(context, localPoint);
        },
        acceptDrop(context, localPoint) {
            if (context.sourceType === 'folderDialog') return folder.acceptDrop(context, localPoint);
            return gridDragAccept(context, localPoint);
        },
        dragLeave(context) {
            if (context.sourceType === 'folderDialog') {
                folder.dragLeave(context);
                return;
            }
            if (gridDragState !== null && gridDragState.context === context) {
                cancelGridPendingMove();
                clearGridHover();
                stopArrowTimers();
            }
        },
    };
    const gridDragGesture = new Gtk.GestureDrag();
    gridDragGesture.set_propagation_phase(Gtk.PropagationPhase.CAPTURE);
    let pendingGridDrag = null;
    gridDragGesture.connect('drag-begin', (gesture, startX, startY) => {
        pendingGridDrag = null;
        const deny = () => gesture.set_state(Gtk.EventSequenceState.DENIED);
        if (!gridIsOpen || folder.isOpen() || gridDragState !== null) return deny();
        if (!shellSettings.is_writable(LAYOUT_KEY) && !shellSettings.is_writable(FAVORITES_KEY)) return deny();
        let picked = content.pick(startX, startY, Gtk.PickFlags.DEFAULT);
        let metadata = null;
        while (picked !== null) {
            metadata = tileMetadata.get(picked) ?? null;
            if (metadata !== null) break;
            if (picked === content) break;
            picked = picked.get_parent();
        }
        if (metadata === null) return deny();
        const item = metadata.item;
        if (item.kind === 'folder' && !shellSettings.is_writable(LAYOUT_KEY)) return deny();
        pendingGridDrag = { metadata, startX, startY };
    });
    gridDragGesture.connect('drag-update', (_gesture, offsetX, offsetY) => {
        const currentPoint = gridPointOf(pendingGridDrag?.startX ?? gridDragStart?.x ?? 0, pendingGridDrag?.startY ?? gridDragStart?.y ?? 0, offsetX, offsetY);
        if (gridDragState === null) {
            if (pendingGridDrag === null) return;
            if (Math.abs(offsetX) < DRAG_START_THRESHOLD_PIXELS && Math.abs(offsetY) < DRAG_START_THRESHOLD_PIXELS) return;
            const { metadata, startX, startY } = pendingGridDrag;
            pendingGridDrag = null;
            const item = metadata.item;
            gridDragState = newGridDragState(metadata.key, item, null);
            metadata.widget.add_css_class('drag-source');
            view.setDragActive(true);
            gridDragStart = { x: startX, y: startY };
            const context = {
                sourceType: 'appGrid',
                sourceMonitor: gdkMonitor,
                favorite: false,
                item: item.kind === 'folder'
                    ? { kind: 'folder', id: item.id, name: item.name, apps: [...item.apps] }
                    : { kind: 'app', id: item.id, name: item.name },
            };
            gridDragState.context = context;
            const started = dnd.start(
                context,
                currentPoint,
                {
                    onEnd: () => {
                        suppressClicks();
                        cleanupGridDrag();
                    },
                },
                gdkMonitor,
            );
            if (!started) cleanupGridDrag();
            return;
        }
        if (gridDragStart === null || !dnd.isDragging()) return;
        dnd.update(gridPointOf(gridDragStart.x, gridDragStart.y, offsetX, offsetY));
    });
    gridDragGesture.connect('drag-end', (_gesture, offsetX, offsetY) => {
        const startX = gridDragStart?.x ?? pendingGridDrag?.startX;
        const startY = gridDragStart?.y ?? pendingGridDrag?.startY;
        pendingGridDrag = null;
        if (startX === undefined || startY === undefined || !dnd.isDragging()) return;
        suppressClicks();
        dnd.end(gridPointOf(startX, startY, offsetX, offsetY));
    });
    gridDragGesture.connect('cancel', () => {
        pendingGridDrag = null;
        if (!dnd.isDragging()) return;
        suppressClicks();
        dnd.cancel();
    });
    window.add_controller(gridDragGesture);
    refill();
    window.present();
    window.connect('map', () => {
        if (!gridIsOpen) scheduleTextureCapture();
    });
    return {
        refill,
        showRunning,
        dragTarget: gridDragTarget,
        opened() {
            gridIsOpen = true;
            cancelHideTilesTimer();
            cancelTextureCapture();
            folder.close();
            const startElapsedMicroseconds = scrubElapsedMicroseconds ?? 0;
            stopOpeningAnimation();
            animationLayer.tiles = [];
            view.showFirstPage();
            hideAllTiles();
            const built = buildOpeningClones();
            if (built === null) {
                scrubElapsedMicroseconds = null;
                showAllTiles();
                return;
            }
            animationWindow.present();
            applyAnimationInputRegion();
            startTimedOpening(built, startElapsedMicroseconds);
        },
        swipeProgress(fraction) {
            const firstPage = pageViews[0];
            if (firstPage === undefined || firstPage.tiles.length === 0) return;
            if (reverseTick !== null) stopOpeningAnimation();
            if (scrubElapsedMicroseconds === null) {
                cancelHideTilesTimer();
                folder.close();
                stopOpeningAnimation();
                view.showFirstPage();
                hideAllTiles();
                const built = buildOpeningClones();
                if (built === null) {
                    showAllTiles();
                    return;
                }
                scrubTotalDuration = built.totalDuration;
                animationLayer.tiles = built.clones;
                animationWindow.present();
                applyAnimationInputRegion();
            }
            scrubElapsedMicroseconds = Math.min(Math.max(fraction, 0), 1) * scrubTotalDuration;
            animationLayer.elapsedMicroseconds = scrubElapsedMicroseconds;
            animationLayer.queue_draw();
        },
        closed() {
            gridIsOpen = false;
            if (dnd.isDragging()) dnd.cancel();
            folder.close();
            stopOpeningAnimation();
            if (gridDragState !== null) cleanupGridDrag();
            if (scrubElapsedMicroseconds !== null && scrubElapsedMicroseconds > 0) {
                startReverseOpening();
                return;
            }
            scrubElapsedMicroseconds = null;
            scheduleHideTiles();
        },
        closeFolder: folder.close,
        destroy() {
            if (dnd.isDragging()) dnd.cancel();
            stopOpeningAnimation();
            cancelHideTilesTimer();
            cancelTextureCapture();
            if (gridDragState !== null) cleanupGridDrag();
            animationLayer.tiles = [];
            folder.destroy();
            animationWindow.destroy();
            window.destroy();
        },
    };
}
export function watchAppGridSources(onChange) {
    shellSettings.connect(`changed::${LAYOUT_KEY}`, onChange);
    shellSettings.connect(`changed::${FAVORITES_KEY}`, onChange);
    folderSettings.connect(`changed::${FOLDER_CHILDREN_KEY}`, onChange);
    Gio.AppInfoMonitor.get().connect('changed', onChange);
}
