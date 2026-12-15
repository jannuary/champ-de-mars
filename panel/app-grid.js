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
import cairo from 'cairo';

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

export function miniatureTile(desktopIds, size) {
    const tile = new Gtk.Box({ orientation: Gtk.Orientation.VERTICAL });
    const icons = miniatureIcons(desktopIds);
    icons.set_size_request(size, size);
    tile.append(icons);
    tile.append(new Gtk.Box({ css_classes: ['dash-running-dot'], opacity: 0, halign: Gtk.Align.CENTER }));
    return tile;
}

function miniatureIcons(desktopIds) {
    const grid = new Gtk.Grid({ css_classes: ['app-folder-icon'], halign: Gtk.Align.CENTER, valign: Gtk.Align.CENTER, row_homogeneous: true, column_homogeneous: true });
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

function pagedView({ pages, sideWidth }) {
    const carousel = new Adw.Carousel({ allow_scroll_wheel: true, hexpand: true, vexpand: true });
    pages.forEach((page) => carousel.append(page));
    const currentPageIndex = () => Math.round(carousel.get_position());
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
        setShown(nextArrow, current < pages.length - 1);
    };
    carousel.connect('notify::position', showCurrentPage);
    showCurrentPage();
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
    return { widget, pagesAndArrows, showFirstPage: () => goToPage(0, false) };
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

function folderDialog(application, gdkMonitor, appTileIn) {
    const { width: monitorWidth, height: monitorHeight } = gdkMonitor.get_geometry();
    const size = Math.min(GNOME_FOLDER_DIALOG_SIZE_PIXELS, monitorWidth - 2 * FOLDER_DIALOG_MINIMUM_SCREEN_MARGIN_PIXELS, monitorHeight - 2 * FOLDER_DIALOG_MINIMUM_SCREEN_MARGIN_PIXELS);
    const pageWidth = size - 2 * GNOME_FOLDER_DIALOG_BORDER_PIXELS;
    const title = new Gtk.Label({ css_classes: ['folder-name-label'] });
    const [, titleHeight] = new Gtk.Label({ label: LABEL_HEIGHT_SAMPLE_TEXT, css_classes: ['folder-name-label'] }).measure(Gtk.Orientation.VERTICAL, -1);
    const indicatorsHeight = GNOME_PAGE_INDICATORS_HEIGHT_PIXELS + GNOME_FOLDER_DIALOG_INDICATORS_MARGIN_PIXELS;
    const view = new Gtk.Box({ vexpand: true });
    const dialog = new Gtk.Box({ orientation: Gtk.Orientation.VERTICAL, css_classes: ['app-folder-dialog'], halign: Gtk.Align.CENTER, valign: Gtk.Align.CENTER, hexpand: true, vexpand: true, overflow: Gtk.Overflow.HIDDEN });
    dialog.set_size_request(size, size);
    dialog.append(title);
    dialog.append(view);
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
    const open = (folder) => {
        hide();
        title.set_label(folder.name);
        const sideWidth = sideWidthOf(pageWidth);
        const pageHeightWith = (pageCount) => size - titleHeight - (pageCount > 1 ? indicatorsHeight : 0);
        const layoutWith = (pageCount) => iconGridLayout({ pageWidth, pageHeight: pageHeightWith(pageCount), sideWidth, modes: GNOME_FOLDER_GRID_MODES, fillsThePage: false });
        const itemsPerPage = layoutWith(1).columns * layoutWith(1).rows;
        const pagesOfApps = pagesOf(folder.apps, itemsPerPage);
        const layout = layoutWith(pagesOfApps.length);
        const appTileOf = appTileIn(layout);
        const pages = pagesOfApps.map((desktopIds) => gridPage(desktopIds, layout, appTileOf).page);
        replaceOnlyChild(view, pagedView({ pages, sideWidth }).widget);
        window.set_visible(true);
        print(APP_FOLDER_OPENED_LINE);
    };
    whenClickedOutside(shade, Gtk.Button, close);
    return { open, close, destroy: () => window.destroy() };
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

function makeInputTransparent(window) {
    const apply = () => {
        const surface = window.get_surface();
        if (surface !== null) surface.set_input_region(new cairo.Region());
    };
    window.connect('realize', apply);
    window.connect('map', apply);
    apply();
    return apply;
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

export function createAppGrid(application, gdkMonitor, launcher, sourceBoundsOf) {
    useGnomeShellIcons();
    const { top, bottom, pageWidth, pageHeight } = appGridBox(gdkMonitor);
    const sideWidth = sideWidthOf(pageWidth);
    const layout = iconGridLayout({ pageWidth, pageHeight, sideWidth, modes: GNOME_GRID_MODES, fillsThePage: true });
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
    let view = null;
    let gridIsOpen = false;
    let openingAnimationTick = null;
    let openingAnimationGeneration = 0;
    let hideTilesTimer = null;
    let textureCaptureTimer = null;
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
        button.connect('clicked', () => launcher.activate(desktopId));
        runningDots.push({ desktopId, runningDot });
        showWhetherRunning({ desktopId, runningDot });
        return button;
    };
    const folder = folderDialog(application, gdkMonitor, (folderLayout) => {
        folderRunningDots = [];
        return (desktopId) => appTile(desktopId, folderLayout, folderRunningDots);
    });
    const folderTileParts = (item) => tile({
        icon: folderIcon(item.apps, layout.iconSize),
        name: item.name,
        tileSize: layout.tileSize,
        cssClasses: ['app-folder'],
    });
    const folderTileOf = (item) => {
        const { button } = folderTileParts(item);
        button.connect('clicked', () => folder.open(item));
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
    const refill = () => {
        folder.close();
        stopOpeningAnimation();
        cancelHideTilesTimer();
        cancelTextureCapture();
        animationTiles = [];
        gridRunningDots = [];
        pageViews = appGridPages(layout.columns * layout.rows).map((items) => gridPage(items, layout, tileOf));
        view = pagedView({ pages: pageViews.map(({ page }) => page), sideWidth });
        whenClickedOutside(view.pagesAndArrows, Gtk.Button, () => {
            if (openingAnimationTick === null) print(HIDE_APP_GRID_LINE);
        });
        replaceOnlyChild(content, view.widget);
        animationLayer.tiles = [];
        animationWindow.set_visible(false);
        if (gridIsOpen) showAllTiles();
        else {
            hideAllTiles();
            scheduleTextureCapture();
        }
    };
    refill();
    window.present();
    window.connect('map', () => {
        if (!gridIsOpen) scheduleTextureCapture();
    });
    return {
        refill,
        showRunning,
        opened() {
            gridIsOpen = true;
            cancelHideTilesTimer();
            cancelTextureCapture();
            folder.close();
            stopOpeningAnimation();
            animationLayer.tiles = [];
            view.showFirstPage();
            hideAllTiles();
            const firstPage = pageViews[0];
            if (firstPage === undefined || firstPage.tiles.length === 0) {
                showAllTiles();
                return;
            }
            if (animationTiles.length !== firstPage.tiles.length) captureAnimationTiles();
            if (animationTiles.length !== firstPage.tiles.length) {
                showAllTiles();
                return;
            }
            animationWindow.present();
            applyAnimationInputRegion();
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
            const animationGeneration = openingAnimationGeneration;
            animationLayer.tiles = clones;
            animationLayer.elapsedMicroseconds = 0;
            animationLayer.queue_draw();
            let startedAt = null;
            openingAnimationTick = animationLayer.add_tick_callback((_widget, frameClock) => {
                const frameTime = frameClock.get_frame_time();
                startedAt ??= frameTime;
                const elapsed = frameTime - startedAt;
                animationLayer.elapsedMicroseconds = elapsed;
                animationLayer.queue_draw();
                if (elapsed < totalDuration) return GLib.SOURCE_CONTINUE;
                openingAnimationTick = null;
                GLib.idle_add(GLib.PRIORITY_DEFAULT_IDLE, () => {
                    if (!gridIsOpen || animationGeneration !== openingAnimationGeneration) return GLib.SOURCE_REMOVE;
                    animationLayer.tiles = [];
                    showAllTiles();
                    animationWindow.set_visible(false);
                    window.queue_draw();
                    view.widget.queue_draw();
                    return GLib.SOURCE_REMOVE;
                });
                return GLib.SOURCE_REMOVE;
            });
        },
        closed() {
            gridIsOpen = false;
            folder.close();
            stopOpeningAnimation();
            scheduleHideTiles();
        },
        closeFolder: folder.close,
        destroy() {
            stopOpeningAnimation();
            cancelHideTilesTimer();
            cancelTextureCapture();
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
