import Astal from 'gi://Astal?version=4.0';
import Gio from 'gi://Gio?version=2.0';
import Gdk from 'gi://Gdk?version=4.0';
import GdkPixbuf from 'gi://GdkPixbuf?version=2.0';
import Graphene from 'gi://Graphene?version=1.0';
import Gsk from 'gi://Gsk?version=4.0';
import Soup from 'gi://Soup?version=3.0';
import GLib from 'gi://GLib?version=2.0';
import Gtk from 'gi://Gtk?version=4.0';
import Pango from 'gi://Pango?version=1.0';

import { POPUP_ANIMATION_MILLISECONDS, QuickSettingsGrid } from './quick-settings-widgets.js';
import {
    BluetoothToggle, BrightnessSlider, DarkModeToggle, NightLightToggle, NMWiredToggle, NMWirelessToggle,
    OutputStreamSlider, PowerProfilesToggle, ReplayBufferToggle, RfkillToggle, SystemItem, compactToggle, output, run,
} from './quick-settings-items.js';

const QUICK_SETTINGS_COLUMN_COUNT = 2;
const MENU_WIDTH_PIXELS = 402;
const MENU_CONTENT_WIDTH_PIXELS = 364;
const MENU_SPACING_PIXELS = 12;
const MENU_CLOSE_DELAY_MILLISECONDS = 350;
const MENU_TRANSITION_MICROSECONDS = 180_000;
const MENU_INITIAL_SCALE = 0.92;
const MENU_TOP_MARGIN_PIXELS = 40;
const MENU_SIDE_MARGIN_PIXELS = 6;
const MENU_BOTTOM_MARGIN_PIXELS = 6;
const STATUS_HOVER_PADDING_PIXELS = 8;
const REFRESH_SECONDS = 2;
const MEDIA_FORMAT = '{{status}}\t{{title}}\t{{artist}}\t{{mpris:artUrl}}\t{{xesam:url}}';
const ALBUM_ART_SIZE_PIXELS = 48;
const COMPACT_TOGGLE_SPACING_PIXELS = 8;
const NOTIFICATION_SPACING_PIXELS = 12;
const MESSAGE_SPACING_PIXELS = 6;
const MESSAGE_CONTENT_SPACING_PIXELS = 4;
const MAXIMUM_BODY_LINES = 2;
const ICON_SIZE_PIXELS = 16;
const COLLAPSED_NOTIFICATION_COUNT = 1;

function image(iconName) {
    return new Gtk.Image({ icon_name: iconName, pixel_size: ICON_SIZE_PIXELS });
}

function iconButton(iconName, callback, cssClasses = ['icon-button']) {
    const widget = new Gtk.Button({ icon_name: iconName, css_classes: cssClasses });
    widget.connect('clicked', callback);
    return widget;
}

function textLabel(text, cssClass) {
    return new Gtk.Label({ label: text, xalign: 0, hexpand: true, ellipsize: Pango.EllipsizeMode.END, css_classes: [cssClass] });
}

function naturalHeight(widget, width) {
    return widget.measure(Gtk.Orientation.VERTICAL, width)[1];
}

export function notificationCard(notification, notifications) {
    const card = new Gtk.Box({ orientation: Gtk.Orientation.VERTICAL, css_classes: ['message'] });
    const header = new Gtk.Box({ spacing: MESSAGE_SPACING_PIXELS, css_classes: ['message-header'] });
    const sourceIcon = image(notification.icon || 'dialog-information-symbolic');
    sourceIcon.add_css_class('message-source-icon');
    header.append(sourceIcon);
    const headerContent = new Gtk.Box({ spacing: MESSAGE_SPACING_PIXELS, hexpand: true, css_classes: ['message-header-content'] });
    const sourceTitle = new Gtk.Label({ label: notification.applicationName || 'Notification', ellipsize: Pango.EllipsizeMode.END, css_classes: ['message-source-title'] });
    headerContent.append(sourceTitle);
    headerContent.append(new Gtk.Label({ label: notification.receivedAt.format('%H:%M'), hexpand: true, xalign: 1, css_classes: ['event-time'] }));
    header.append(headerContent);
    header.append(iconButton('window-close-symbolic', () => notifications.remove(notification.id), ['message-close-button']));
    card.append(header);
    const content = new Gtk.Box({ orientation: Gtk.Orientation.VERTICAL, spacing: MESSAGE_CONTENT_SPACING_PIXELS, css_classes: ['message-box'] });
    content.append(textLabel(notification.summary, 'message-title'));
    if (notification.body) {
        const body = textLabel(notification.body, 'message-body');
        body.set_wrap(true);
        body.set_lines(MAXIMUM_BODY_LINES);
        content.append(body);
    }
    card.append(content);
    const actions = new Gtk.Box({ spacing: MESSAGE_SPACING_PIXELS, homogeneous: true, css_classes: ['message-action-bin'] });
    for (let index = 0; index + 1 < notification.actions.length; index += 2) {
        const actionId = notification.actions[index];
        if (actionId === 'default') continue;
        const action = new Gtk.Button({ label: notification.actions[index + 1], css_classes: ['message-action'] });
        action.connect('clicked', () => notifications.invoke(notification.id, actionId));
        actions.append(action);
    }
    if (actions.get_first_child()) card.append(actions);
    return card;
}

function revealSection(revealer, reveal) {
    if (reveal) revealer.set_visible(true);
    revealer.set_reveal_child(reveal);
}

function sectionRevealer(child, revealed) {
    const revealer = new Gtk.Revealer({ child, reveal_child: revealed, visible: revealed, transition_type: Gtk.RevealerTransitionType.SLIDE_DOWN, transition_duration: POPUP_ANIMATION_MILLISECONDS / 2 });
    revealer.connect('notify::child-revealed', () => {
        if (!revealer.reveal_child && !revealer.child_revealed) revealer.set_visible(false);
    });
    return revealer;
}

function mediaCard() {
    const media = new Gtk.Box({ spacing: MESSAGE_SPACING_PIXELS, css_classes: ['message', 'media-message'], visible: false });
    const albumArt = new Gtk.Stack({ css_classes: ['album-art'], valign: Gtk.Align.CENTER });
    albumArt.set_size_request(ALBUM_ART_SIZE_PIXELS, ALBUM_ART_SIZE_PIXELS);
    albumArt.set_overflow(Gtk.Overflow.HIDDEN);
    const albumFallback = image('audio-x-generic-symbolic');
    albumFallback.set_halign(Gtk.Align.CENTER);
    albumFallback.set_valign(Gtk.Align.CENTER);
    const albumPicture = new Gtk.Picture({ can_shrink: true, content_fit: Gtk.ContentFit.COVER });
    albumPicture.set_size_request(ALBUM_ART_SIZE_PIXELS, ALBUM_ART_SIZE_PIXELS);
    albumArt.add_named(albumFallback, 'fallback');
    albumArt.add_named(albumPicture, 'cover');
    albumArt.set_visible_child_name('fallback');
    media.append(albumArt);
    const mediaText = new Gtk.Box({ orientation: Gtk.Orientation.VERTICAL, hexpand: true, valign: Gtk.Align.CENTER });
    const mediaTitle = textLabel('', 'message-title');
    const mediaArtist = textLabel('', 'message-body');
    mediaText.append(mediaTitle);
    mediaText.append(mediaArtist);
    media.append(mediaText);
    const playButton = iconButton('media-playback-start-symbolic', () => run(['playerctl', 'play-pause']), ['icon-button', 'flat']);
    playButton.set_valign(Gtk.Align.CENTER);
    media.append(playButton);
    const nextButton = iconButton('media-skip-forward-symbolic', () => run(['playerctl', 'next']), ['icon-button', 'flat']);
    nextButton.set_valign(Gtk.Align.CENTER);
    media.append(nextButton);

    const coverSession = new Soup.Session();
    let currentCoverUrl = null;
    function updateCover(url, trackUrl) {
        const coverKey = url || trackUrl;
        if (coverKey === currentCoverUrl) return;
        currentCoverUrl = coverKey;
        albumArt.set_visible_child_name('fallback');
        if (!coverKey) return;
        const showCover = (bytes) => {
            if (currentCoverUrl !== coverKey) return;
            try {
                const stream = Gio.MemoryInputStream.new_from_bytes(bytes);
                const pixbuf = GdkPixbuf.Pixbuf.new_from_stream_at_scale(
                    stream, ALBUM_ART_SIZE_PIXELS, ALBUM_ART_SIZE_PIXELS, true, null,
                );
                albumPicture.set_paintable(Gdk.Texture.new_for_pixbuf(pixbuf));
                albumArt.set_visible_child_name('cover');
            } catch (_) {
                albumArt.set_visible_child_name('fallback');
            }
        };
        if (!url && trackUrl?.startsWith('file://') && GLib.find_program_in_path('ffmpeg')) {
            try {
                const path = Gio.File.new_for_uri(trackUrl).get_path();
                const extractor = Gio.Subprocess.new(
                    ['ffmpeg', '-v', 'error', '-i', path, '-an', '-frames:v', '1', '-f', 'image2pipe', '-'],
                    Gio.SubprocessFlags.STDOUT_PIPE | Gio.SubprocessFlags.STDERR_SILENCE,
                );
                extractor.communicate_async(null, null, (process, result) => {
                    try {
                        const [, bytes] = process.communicate_finish(result);
                        if (process.get_successful() && bytes.get_size() > 0) showCover(bytes);
                    } catch (_) {}
                });
            } catch (_) {}
        } else if (url.startsWith('file://')) {
            const file = Gio.File.new_for_uri(url);
            file.load_bytes_async(null, (source, result) => {
                try { showCover(source.load_bytes_finish(result)[0]); } catch (_) {}
            });
        } else if (url.startsWith('https://') || url.startsWith('http://')) {
            const request = Soup.Message.new('GET', url);
            if (!request) return;
            coverSession.send_and_read_async(request, GLib.PRIORITY_DEFAULT, null, (session, result) => {
                try {
                    const bytes = session.send_and_read_finish(result);
                    if (request.get_status() === Soup.Status.OK) showCover(bytes);
                } catch (_) {}
            });
        }
    }

    async function syncFromCommands() {
        const metadata = (await output(['playerctl', 'metadata', '--format', MEDIA_FORMAT])).split('\t');
        media.set_visible(Boolean(metadata[1]));
        mediaTitle.set_label(metadata[1] ?? '');
        mediaArtist.set_label(metadata[2] ?? '');
        playButton.set_icon_name(metadata[0] === 'Playing' ? 'media-playback-pause-symbolic' : 'media-playback-start-symbolic');
        updateCover(metadata[3] ?? '', metadata[4] ?? '');
    }

    return { widget: media, syncFromCommands };
}

export function createQuickSettings(application, monitor, index, anchor, notifications, network, bluetooth, battery) {
    let notificationsExpanded = false;
    const root = new Gtk.Box({ orientation: Gtk.Orientation.VERTICAL, spacing: MENU_SPACING_PIXELS, css_classes: ['quick-settings'] });
    root.set_size_request(MENU_WIDTH_PIXELS, -1);
    const background = new Gtk.Box({ hexpand: true, vexpand: true });
    const overlay = new Gtk.Overlay({ child: background });
    const animationContainer = new Gtk.Fixed({ halign: Gtk.Align.FILL, valign: Gtk.Align.START, hexpand: true });
    animationContainer.set_margin_top(MENU_TOP_MARGIN_PIXELS);
    animationContainer.set_overflow(Gtk.Overflow.VISIBLE);
    animationContainer.put(root, 0, 0);
    overlay.add_overlay(animationContainer);
    const menu = new Astal.Window({
        application,
        namespace: `champ-de-mars-quick-settings-${index}`,
        gdkmonitor: monitor,
        anchor: Astal.WindowAnchor.TOP | Astal.WindowAnchor.BOTTOM | Astal.WindowAnchor.LEFT | Astal.WindowAnchor.RIGHT,
        exclusivity: Astal.Exclusivity.IGNORE,
        layer: Astal.Layer.OVERLAY,
        child: overlay,
    });
    let closeTimer = null;
    let animationTick = null;
    let animationProgress = 0;
    let menuIsOpening = false;
    let activeMenu = null;
    let whenMenuFinishesOpening = () => {};
    function cancelClose() {
        if (closeTimer === null) return;
        GLib.source_remove(closeTimer);
        closeTimer = null;
    }
    function updateAnimation(progress) {
        const scale = MENU_INITIAL_SCALE + (1 - MENU_INITIAL_SCALE) * progress;
        const width = overlay.get_allocated_width() || monitor.get_geometry().width;
        const menuWidth = root.get_allocated_width() || MENU_WIDTH_PIXELS;
        const offset = new Graphene.Point({ x: width - MENU_SIDE_MARGIN_PIXELS - menuWidth * scale, y: 0 });
        const transform = Gsk.Transform.new().translate(offset).scale(scale, scale);
        animationContainer.set_child_transform(root, transform);
        root.set_opacity(progress);
    }
    function animateMenu(opening) {
        menuIsOpening = opening;
        if (animationTick !== null) {
            animationContainer.remove_tick_callback(animationTick);
            animationTick = null;
        }
        if (opening && !menu.get_visible()) {
            animationProgress = 0;
            updateAnimation(animationProgress);
            menu.present();
        }
        if (!menu.get_visible()) return;
        const startProgress = animationProgress;
        const targetProgress = opening ? 1 : 0;
        const duration = MENU_TRANSITION_MICROSECONDS * Math.abs(targetProgress - startProgress);
        if (duration === 0) {
            if (!opening) menu.set_visible(false);
            return;
        }
        // The clock starts at the first frame that is drawn, not when the menu is asked to
        // open, so mapping the surface and laying out the menu don't eat into the animation.
        let startedAt = null;
        animationTick = animationContainer.add_tick_callback((_widget, frameClock) => {
            const frameTime = frameClock.get_frame_time();
            startedAt ??= frameTime;
            const elapsed = Math.min(1, (frameTime - startedAt) / duration);
            const eased = 1 - Math.pow(1 - elapsed, 3);
            animationProgress = startProgress + (targetProgress - startProgress) * eased;
            updateAnimation(animationProgress);
            if (elapsed < 1) return GLib.SOURCE_CONTINUE;
            animationTick = null;
            if (opening) whenMenuFinishesOpening();
            else menu.set_visible(false);
            return GLib.SOURCE_REMOVE;
        });
    }
    function openMenu() {
        cancelClose();
        if (!menuIsOpening || !menu.get_visible()) animateMenu(true);
    }
    function closeMenu() {
        cancelClose();
        activeMenu?.close();
        if (menuIsOpening) animateMenu(false);
    }
    function hideMenuAtOnce() {
        cancelClose();
        activeMenu?.close();
        if (animationTick !== null) {
            animationContainer.remove_tick_callback(animationTick);
            animationTick = null;
        }
        menuIsOpening = false;
        animationProgress = 0;
        menu.set_visible(false);
    }
    function scheduleClose() {
        if (closeTimer !== null) return;
        closeTimer = GLib.timeout_add(GLib.PRIORITY_DEFAULT, MENU_CLOSE_DELAY_MILLISECONDS, () => {
            closeTimer = null;
            closeMenu();
            return GLib.SOURCE_REMOVE;
        });
    }
    const anchorMotion = new Gtk.EventControllerMotion();
    anchorMotion.connect('enter', openMenu);
    anchorMotion.connect('leave', scheduleClose);
    anchor.add_controller(anchorMotion);
    const overlayMotion = new Gtk.EventControllerMotion();
    function pointerIsOver(widget, coordinateSpace, x, y) {
        const [available, bounds] = widget.compute_bounds(coordinateSpace);
        return available && bounds.contains_point(new Graphene.Point({ x, y }));
    }
    function updateHover(_controller, x, y) {
        const width = overlay.get_allocated_width();
        const overMenu = pointerIsOver(root, overlay, x, y);
        const overAnchor = x >= width - anchor.get_allocated_width() - STATUS_HOVER_PADDING_PIXELS * 2
            && y < MENU_TOP_MARGIN_PIXELS;
        if (overMenu || overAnchor) cancelClose();
        else scheduleClose();
    }
    overlayMotion.connect('enter', updateHover);
    overlayMotion.connect('motion', updateHover);
    overlayMotion.connect('leave', scheduleClose);
    overlay.add_controller(overlayMotion);
    const backgroundClick = new Gtk.GestureClick();
    backgroundClick.connect('pressed', closeMenu);
    background.add_controller(backgroundClick);
    const outsideMenuClick = new Gtk.GestureClick();
    outsideMenuClick.connect('pressed', (_gesture, _pressCount, x, y) => {
        const [available, point] = animationContainer.compute_point(overlay, new Graphene.Point({ x, y }));
        if (available && !pointerIsOver(root, overlay, point.x, point.y)) closeMenu();
    });
    animationContainer.add_controller(outsideMenuClick);
    const outsideToggleMenuClick = new Gtk.GestureClick();
    outsideToggleMenuClick.connect('pressed', (_gesture, _pressCount, x, y) => {
        if (activeMenu && !pointerIsOver(activeMenu, root, x, y)) activeMenu.close();
    });
    root.add_controller(outsideToggleMenuClick);

    const systemGrid = new QuickSettingsGrid();
    const systemItem = new SystemItem(battery, closeMenu, hideMenuAtOnce);
    systemGrid.addItem(systemItem, QUICK_SETTINGS_COLUMN_COUNT);
    root.append(systemGrid);

    const settingsGrid = new QuickSettingsGrid();
    const outputSlider = new OutputStreamSlider();
    const brightnessSlider = new BrightnessSlider();
    settingsGrid.addItem(outputSlider, QUICK_SETTINGS_COLUMN_COUNT);
    settingsGrid.addItem(brightnessSlider, QUICK_SETTINGS_COLUMN_COUNT);
    const syncedToggles = [
        new NMWiredToggle(network, closeMenu),
        new NMWirelessToggle(network, closeMenu),
        new BluetoothToggle(bluetooth, closeMenu),
        new PowerProfilesToggle(closeMenu),
        new NightLightToggle(),
        new DarkModeToggle(),
    ];
    const rfkillToggle = new RfkillToggle();
    const replayBufferToggle = new ReplayBufferToggle(closeMenu);
    const toggles = [...syncedToggles, rfkillToggle, replayBufferToggle];
    toggles.forEach((toggle) => settingsGrid.addItem(toggle));
    const settingsReveal = sectionRevealer(settingsGrid, true);
    root.append(settingsReveal);

    const compactToggles = new Gtk.Box({ spacing: COMPACT_TOGGLE_SPACING_PIXELS, homogeneous: true });
    toggles.forEach((toggle) => compactToggles.append(compactToggle(toggle)));
    const compactReveal = sectionRevealer(compactToggles, false);
    root.append(compactReveal);

    const media = mediaCard();
    root.append(media.widget);

    const expandSettings = new Gtk.Button({ label: 'Expand Settings', halign: Gtk.Align.CENTER, css_classes: ['message-list-button'] });
    expandSettings.connect('clicked', () => { notificationsExpanded = false; fitNotifications(); });
    root.append(expandSettings);
    const notificationList = new Gtk.Box({ orientation: Gtk.Orientation.VERTICAL, spacing: NOTIFICATION_SPACING_PIXELS });
    const scroll = new Gtk.ScrolledWindow({ child: notificationList, hscrollbar_policy: Gtk.PolicyType.NEVER, vscrollbar_policy: Gtk.PolicyType.AUTOMATIC, propagate_natural_height: true });
    root.append(scroll);
    const expandNotifications = new Gtk.Button({ halign: Gtk.Align.CENTER, css_classes: ['message-list-button'] });
    expandNotifications.connect('clicked', () => { notificationsExpanded = true; fitNotifications(); });
    root.append(expandNotifications);

    const dimmedWidgets = new Set();
    function dimOutside(container, menuToKeep) {
        for (let child = container.get_first_child(); child; child = child.get_next_sibling()) {
            if (child === menuToKeep) continue;
            if (menuToKeep.is_ancestor(child)) {
                dimOutside(child, menuToKeep);
                continue;
            }
            child.add_css_class('dimmed');
            child.set_can_target(false);
            dimmedWidgets.add(child);
        }
    }
    function setDimmed(menuToKeep) {
        dimmedWidgets.forEach((widget) => {
            widget.remove_css_class('dimmed');
            widget.set_can_target(true);
        });
        dimmedWidgets.clear();
        if (menuToKeep) dimOutside(root, menuToKeep);
    }
    for (const toggleMenu of [...systemGrid.menus, ...settingsGrid.menus]) {
        toggleMenu.connect('open-state-changed', (openedMenu, isOpen) => {
            if (isOpen) {
                if (activeMenu !== openedMenu) activeMenu?.close();
                activeMenu = openedMenu;
                setDimmed(openedMenu);
                return;
            }
            if (activeMenu !== openedMenu) return;
            activeMenu = null;
            setDimmed(null);
        });
        toggleMenu.connect('notify::child-revealed', () => fitNotifications());
    }

    function availableMenuHeight() {
        return monitor.get_geometry().height - MENU_TOP_MARGIN_PIXELS - MENU_BOTTOM_MARGIN_PIXELS;
    }
    function heightOutsideSectionsAndList() {
        const sectionsHeight = [settingsReveal, compactReveal, expandSettings, expandNotifications]
            .filter((section) => section.get_visible())
            .reduce((total, section) => total + naturalHeight(section, MENU_CONTENT_WIDTH_PIXELS) + MENU_SPACING_PIXELS, 0);
        return naturalHeight(root, MENU_WIDTH_PIXELS) - sectionsHeight - naturalHeight(scroll, MENU_CONTENT_WIDTH_PIXELS);
    }
    function fitNotifications() {
        const cards = [];
        for (let card = notificationList.get_first_child(); card; card = card.get_next_sibling()) cards.push(card);
        cards.forEach((card) => card.set_visible(true));
        scroll.set_min_content_height(-1);
        scroll.set_max_content_height(-1);
        const allNotificationsHeight = naturalHeight(notificationList, MENU_CONTENT_WIDTH_PIXELS);
        const fixedHeight = heightOutsideSectionsAndList();
        const settingsHeight = naturalHeight(settingsGrid, MENU_CONTENT_WIDTH_PIXELS) + MENU_SPACING_PIXELS;
        const compactHeight = naturalHeight(compactToggles, MENU_CONTENT_WIDTH_PIXELS) + MENU_SPACING_PIXELS;
        const everythingFits = fixedHeight + settingsHeight + allNotificationsHeight <= availableMenuHeight();
        if (everythingFits) notificationsExpanded = false;
        const showsEveryNotification = everythingFits || notificationsExpanded;
        cards.forEach((card, cardIndex) => card.set_visible(showsEveryNotification || cardIndex < COLLAPSED_NOTIFICATION_COUNT));
        const hiddenCount = cards.length - COLLAPSED_NOTIFICATION_COUNT;
        expandNotifications.set_visible(!showsEveryNotification);
        expandNotifications.set_label(`${hiddenCount} More ${hiddenCount === 1 ? 'Notification' : 'Notifications'}`);
        expandSettings.set_visible(notificationsExpanded);
        revealSection(settingsReveal, !notificationsExpanded);
        revealSection(compactReveal, notificationsExpanded);
        const expandButton = notificationsExpanded ? expandSettings : expandNotifications;
        const expandButtonHeight = expandButton.get_visible() ? naturalHeight(expandButton, MENU_CONTENT_WIDTH_PIXELS) + MENU_SPACING_PIXELS : 0;
        const sectionHeight = notificationsExpanded ? compactHeight : settingsHeight;
        const listMaximumHeight = Math.max(0, availableMenuHeight() - fixedHeight - sectionHeight - expandButtonHeight);
        scroll.set_max_content_height(listMaximumHeight);
        scroll.set_min_content_height(Math.min(naturalHeight(notificationList, MENU_CONTENT_WIDTH_PIXELS), listMaximumHeight));
    }
    function refreshNotifications() {
        for (let card = notificationList.get_first_child(); card; card = notificationList.get_first_child()) notificationList.remove(card);
        notifications.items.forEach((item) => notificationList.append(notificationCard(item, notifications)));
        if (notifications.items.length === 0) {
            notificationList.append(new Gtk.Label({ label: notifications.available ? 'No Notifications' : 'Notifications Unavailable', css_classes: ['message-list-placeholder'] }));
        }
        fitNotifications();
    }
    notifications.subscribe(refreshNotifications);

    const commandItems = [outputSlider, brightnessSlider, rfkillToggle, media];
    let commandStateBeingRead = false;
    async function readCommandState() {
        if (commandStateBeingRead) return;
        commandStateBeingRead = true;
        try {
            await Promise.all(commandItems.map((item) => item.syncFromCommands()));
            fitNotifications();
        } catch (error) {
            logError(error);
        } finally {
            commandStateBeingRead = false;
        }
    }
    const syncedItems = [systemItem, ...syncedToggles, replayBufferToggle];
    const refresh = () => {
        if (!menu.get_visible()) return GLib.SOURCE_CONTINUE;
        syncedItems.forEach((item) => item.sync());
        // Starting the helper processes still costs the main loop a few milliseconds
        // each, so it waits until the menu has finished opening.
        if (animationProgress >= 1) readCommandState();
        return GLib.SOURCE_CONTINUE;
    };
    whenMenuFinishesOpening = readCommandState;
    menu.connect('notify::visible', () => {
        refresh();
        if (menu.get_visible()) fitNotifications();
    });
    syncedItems.forEach((item) => item.sync());
    GLib.timeout_add_seconds(GLib.PRIORITY_DEFAULT, REFRESH_SECONDS, refresh);
    return {
        toggle() {
            if (menuIsOpening) closeMenu();
            else openMenu();
        },
    };
}
