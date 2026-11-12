import Adw from 'gi://Adw?version=1';
import Astal from 'gi://Astal?version=4.0';
import Gio from 'gi://Gio?version=2.0';
import GioUnix from 'gi://GioUnix?version=2.0';
import GLib from 'gi://GLib?version=2.0';
import Gtk from 'gi://Gtk?version=4.0';
import Pango from 'gi://Pango?version=1.0';

const NAMESPACE = 'champ-de-mars-app-grid';
const SHELL_SCHEMA = 'org.gnome.shell';
const LAYOUT_KEY = 'app-picker-layout';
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
const GAP_BELOW_THE_WORKSPACES_PIXELS = 24;
const OVERVIEW_BOTTOM_MARGIN_PIXELS = 112;
const SIDE_MARGIN_FRACTION = 0.1;
const PAGE_DOTS_HEIGHT_PIXELS = 32;
const GRID_ICON_SIZE_PIXELS = 64;
const GRID_ITEM_WIDTH_PIXELS = 120;
const GRID_ITEM_HEIGHT_PIXELS = 116;
const MINIATURE_ICON_SIZE_PIXELS = 20;
const MINIATURE_GRID_SIDE = 2;
const MINIATURE_ICON_COUNT = MINIATURE_GRID_SIDE * MINIATURE_GRID_SIDE;
const LABEL_WIDTH_CHARACTERS = 12;
const FOLDER_COLUMNS = 4;
export const HIDE_APP_GRID_LINE = 'hide app grid';
export const SHOW_APP_GRID_LINE = 'show app grid';

const shellSettings = new Gio.Settings({ schema_id: SHELL_SCHEMA });
const folderSettings = new Gio.Settings({ schema_id: FOLDERS_SCHEMA });

function installedApps() {
    const shown = Gio.AppInfo.get_all().filter((appInfo) => appInfo.should_show() && appInfo.get_id() !== null);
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

export function appGridPages(itemsPerPage) {
    const apps = installedApps();
    const folders = new Map(folderSettings.get_strv(FOLDER_CHILDREN_KEY)
        .map((folderId) => folderOf(folderId, apps))
        .filter((folder) => folder.apps.length > 0)
        .map((folder) => [folder.id, folder]));
    const inFolders = new Set([...folders.values()].flatMap((folder) => folder.apps));
    const itemOf = (id) => folders.get(id) ?? (apps.has(id) && !inFolders.has(id) ? { kind: 'app', id } : null);
    const laidOut = layoutPages().map((page) => page.map(itemOf).filter((item) => item !== null));
    const placed = new Set(laidOut.flat().map((item) => item.id));
    const unplaced = [...folders.values(), ...[...apps.keys()].filter((id) => !inFolders.has(id)).map((id) => ({ kind: 'app', id }))]
        .filter((item) => !placed.has(item.id))
        .sort((first, second) => nameOf(first, apps).localeCompare(nameOf(second, apps)));
    const pages = laidOut.filter((page) => page.length > 0);
    const lastPage = pages.pop() ?? [];
    return [...pages, [...lastPage, ...unplaced]].flatMap((page) => pagesOf(page, itemsPerPage));
}

function nameOf(item, apps) {
    return item.kind === 'folder' ? item.name : apps.get(item.id).get_display_name();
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

function labelled(child, text) {
    const content = new Gtk.Box({ orientation: Gtk.Orientation.VERTICAL });
    content.append(child);
    content.append(new Gtk.Label({ label: text, max_width_chars: LABEL_WIDTH_CHARACTERS, ellipsize: Pango.EllipsizeMode.END, css_classes: ['app-grid-label'] }));
    return content;
}

function gridGeometry(gdkMonitor) {
    const { width, height } = gdkMonitor.get_geometry();
    const top = OVERVIEW_TOP_MARGIN_PIXELS + Math.round(height * WORKSPACE_STRIP_HEIGHT_FRACTION) + GAP_BELOW_THE_WORKSPACES_PIXELS;
    const side = Math.round(width * SIDE_MARGIN_FRACTION);
    const columns = Math.max(1, Math.floor((width - 2 * side) / GRID_ITEM_WIDTH_PIXELS));
    const rows = Math.max(1, Math.floor((height - top - OVERVIEW_BOTTOM_MARGIN_PIXELS - PAGE_DOTS_HEIGHT_PIXELS) / GRID_ITEM_HEIGHT_PIXELS));
    return { top, side, columns, rows };
}

function pickedIsInside(widget, x, y, type) {
    for (let picked = widget.pick(x, y, Gtk.PickFlags.DEFAULT); picked !== null; picked = picked.get_parent()) {
        if (picked instanceof type) return true;
        if (picked === widget) return false;
    }
    return false;
}

function hideWhenClickedOutside(widget, keeps, hide) {
    const click = new Gtk.GestureClick();
    click.connect('released', (_gesture, _presses, x, y) => {
        if (!pickedIsInside(widget, x, y, keeps)) hide();
    });
    widget.add_controller(click);
}

export function createAppGrid(application, gdkMonitor, appButtonFor) {
    const { top, side, columns, rows } = gridGeometry(gdkMonitor);
    const carousel = new Adw.Carousel({ hexpand: true, vexpand: true, allow_scroll_wheel: true });
    const dots = new Adw.CarouselIndicatorDots({ carousel, css_classes: ['app-grid-dots'] });
    const pageArea = new Gtk.Box({ orientation: Gtk.Orientation.VERTICAL });
    pageArea.append(carousel);
    pageArea.append(dots);
    const folderTitle = new Gtk.Label({ css_classes: ['battery-label'] });
    const folderApps = new Gtk.FlowBox({ max_children_per_line: FOLDER_COLUMNS, min_children_per_line: FOLDER_COLUMNS, selection_mode: Gtk.SelectionMode.NONE, homogeneous: true });
    const folderBox = new Gtk.Box({ orientation: Gtk.Orientation.VERTICAL, css_classes: ['quick-menu'], halign: Gtk.Align.CENTER, valign: Gtk.Align.CENTER, spacing: 12 });
    folderBox.append(folderTitle);
    folderBox.append(folderApps);
    const folderBackdrop = new Gtk.Box({ visible: false });
    folderBackdrop.append(folderBox);
    folderBox.set_hexpand(true);
    folderBox.set_vexpand(true);
    const content = new Gtk.Overlay({ child: pageArea });
    content.add_overlay(folderBackdrop);
    const window = new Astal.Window({
        application,
        namespace: NAMESPACE,
        gdkmonitor: gdkMonitor,
        anchor: Astal.WindowAnchor.TOP | Astal.WindowAnchor.BOTTOM | Astal.WindowAnchor.LEFT | Astal.WindowAnchor.RIGHT,
        exclusivity: Astal.Exclusivity.IGNORE,
        layer: Astal.Layer.OVERLAY,
        margin_top: top,
        margin_bottom: OVERVIEW_BOTTOM_MARGIN_PIXELS,
        margin_left: side,
        margin_right: side,
        child: content,
    });

    const closeFolder = () => folderBackdrop.set_visible(false);
    const openFolder = (folder) => {
        folderTitle.set_label(folder.name);
        folderApps.remove_all();
        folder.apps.forEach((desktopId) => folderApps.append(appButtonFor(desktopId, { iconSize: GRID_ICON_SIZE_PIXELS, labelled })));
        folderBackdrop.set_visible(true);
    };
    const buttonFor = (item) => {
        if (item.kind === 'app') return appButtonFor(item.id, { iconSize: GRID_ICON_SIZE_PIXELS, labelled });
        const button = new Gtk.Button({ child: labelled(miniatureTile(item.apps, GRID_ICON_SIZE_PIXELS), item.name), css_classes: ['dash-app'] });
        button.connect('clicked', () => openFolder(item));
        return button;
    };
    const refill = () => {
        while (carousel.get_n_pages() > 0) carousel.remove(carousel.get_nth_page(0));
        appGridPages(columns * rows).forEach((items) => {
            const page = new Gtk.Grid({ column_homogeneous: true, row_homogeneous: true, halign: Gtk.Align.FILL, valign: Gtk.Align.START, hexpand: true });
            items.forEach((item, index) => page.attach(buttonFor(item), index % columns, Math.floor(index / columns), 1, 1));
            carousel.append(page);
        });
    };
    hideWhenClickedOutside(pageArea, Gtk.Button, () => print(HIDE_APP_GRID_LINE));
    hideWhenClickedOutside(folderBackdrop, Gtk.Button, closeFolder);
    refill();
    window.present();
    return {
        refill,
        opened() {
            closeFolder();
            if (carousel.get_n_pages() > 0) carousel.scroll_to(carousel.get_nth_page(0), false);
        },
        closed: closeFolder,
    };
}

export function watchAppGridSources(onChange) {
    shellSettings.connect(`changed::${LAYOUT_KEY}`, onChange);
    folderSettings.connect(`changed::${FOLDER_CHILDREN_KEY}`, onChange);
    Gio.AppInfoMonitor.get().connect('changed', onChange);
}
