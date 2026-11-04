import Astal from 'gi://Astal?version=4.0';
import AstalPowerProfiles from 'gi://AstalPowerProfiles?version=0.1';
import AstalNetwork from 'gi://AstalNetwork?version=0.1';
import Gio from 'gi://Gio?version=2.0';
import Gdk from 'gi://Gdk?version=4.0';
import GdkPixbuf from 'gi://GdkPixbuf?version=2.0';
import Graphene from 'gi://Graphene?version=1.0';
import Gsk from 'gi://Gsk?version=4.0';
import Soup from 'gi://Soup?version=3.0';
import GLib from 'gi://GLib?version=2.0';
import Gtk from 'gi://Gtk?version=4.0';

const MENU_WIDTH_PIXELS = 390;
const MENU_CLOSE_DELAY_MILLISECONDS = 350;
const MENU_TRANSITION_MICROSECONDS = 180_000;
const MENU_INITIAL_SCALE = 0.92;
const MENU_TOP_MARGIN_PIXELS = 40;
const MENU_SIDE_MARGIN_PIXELS = 6;
const STATUS_HOVER_PADDING_PIXELS = 8;
const REFRESH_SECONDS = 2;
const PERCENTAGE_MULTIPLIER = 100;
const AUDIO_SINK = '@DEFAULT_AUDIO_SINK@';
const MEDIA_FORMAT = '{{status}}\t{{title}}\t{{artist}}\t{{mpris:artUrl}}\t{{xesam:url}}';
const ALBUM_ART_SIZE_PIXELS = 56;
const SLIDER_HEIGHT_PIXELS = 40;
const SECTION_TRANSITION_MILLISECONDS = 180;
const MAXIMUM_SUMMARY_LINES = 2;
const MAXIMUM_NOTIFICATION_LIST_HEIGHT_PIXELS = 420;
const MENU_HORIZONTAL_PADDING_PIXELS = 36;
const ICON_SIZE_PIXELS = 16;
const MAXIMUM_VISIBLE_NETWORKS = 8;

function run(argumentsList) {
    try {
        Gio.Subprocess.new(argumentsList, Gio.SubprocessFlags.STDOUT_SILENCE | Gio.SubprocessFlags.STDERR_SILENCE);
    } catch (error) {
        logError(error);
    }
}

function output(argumentsList) {
    return new Promise((resolve) => {
        try {
            const process = Gio.Subprocess.new(argumentsList, Gio.SubprocessFlags.STDOUT_PIPE | Gio.SubprocessFlags.STDERR_SILENCE);
            process.communicate_utf8_async(null, null, (_process, result) => {
                try {
                    const [, text] = process.communicate_utf8_finish(result);
                    resolve(process.get_successful() ? text.trim() : '');
                } catch (_) {
                    resolve('');
                }
            });
        } catch (_) {
            resolve('');
        }
    });
}

function airplaneModeIsOn(rfkillOutput) {
    return rfkillOutput.split('\n').some((state) => state.trim() === 'blocked');
}

function image(iconName) {
    return new Gtk.Image({ icon_name: iconName, pixel_size: ICON_SIZE_PIXELS });
}

function button(iconName, label, callback, cssClass = 'quick-action') {
    const content = new Gtk.Box({ spacing: 8, halign: label ? Gtk.Align.START : Gtk.Align.CENTER, valign: Gtk.Align.CENTER, hexpand: Boolean(label) });
    content.append(image(iconName));
    if (label) content.append(new Gtk.Label({ label, xalign: 0, hexpand: true }));
    const widget = new Gtk.Button({ child: content, css_classes: [cssClass] });
    widget.connect('clicked', callback);
    return widget;
}

function appendClass(widget, className, enabled) {
    if (enabled) widget.add_css_class(className);
    else widget.remove_css_class(className);
}

function textLabel(text, cssClass) {
    return new Gtk.Label({ label: text, xalign: 0, hexpand: true, ellipsize: 3, css_classes: [cssClass] });
}

export function notificationCard(notification, notifications) {
    const card = new Gtk.Box({ orientation: Gtk.Orientation.VERTICAL, spacing: 5, css_classes: ['notification-card'] });
    const header = new Gtk.Box({ spacing: 7 });
    header.append(image(notification.icon || 'dialog-information-symbolic'));
    header.append(textLabel(notification.applicationName || 'Notification', 'notification-app'));
    const time = notification.receivedAt.format('%H:%M');
    header.append(new Gtk.Label({ label: time, css_classes: ['notification-time'] }));
    header.append(button('window-close-symbolic', null, () => notifications.remove(notification.id), 'notification-close'));
    card.append(header);
    card.append(textLabel(notification.summary, 'notification-title'));
    if (notification.body) {
        const body = textLabel(notification.body, 'notification-body');
        body.set_wrap(true);
        body.set_lines(MAXIMUM_SUMMARY_LINES);
        card.append(body);
    }
    const actions = new Gtk.Box({ spacing: 6 });
    for (let index = 0; index + 1 < notification.actions.length; index += 2) {
        const actionId = notification.actions[index];
        const actionLabel = notification.actions[index + 1];
        if (actionId === 'default') continue;
        const action = new Gtk.Button({ label: actionLabel, css_classes: ['notification-action'] });
        action.connect('clicked', () => notifications.invoke(notification.id, actionId));
        actions.append(action);
    }
    if (actions.get_first_child()) card.append(actions);
    return card;
}

function clear(box) {
    for (let child = box.get_first_child(); child; child = box.get_first_child()) box.remove(child);
}

export function createQuickSettings(application, monitor, index, anchor, notifications, network, bluetooth, battery) {
    let notificationsExpanded = false;
    let volumeBeingChanged = false;
    const interfaceSettings = new Gio.Settings({ schema_id: 'org.gnome.desktop.interface' });
    const colorSettings = new Gio.Settings({ schema_id: 'org.gnome.settings-daemon.plugins.color' });
    const powerProfiles = AstalPowerProfiles.get_default();
    const brightnessAvailable = GLib.find_program_in_path('brightnessctl') !== null;
    const root = new Gtk.Box({ orientation: Gtk.Orientation.VERTICAL, spacing: 12, css_classes: ['quick-menu'] });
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
        if (menuIsOpening) animateMenu(false);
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
    function pointerIsOverMenu(x, y) {
        const [available, bounds] = root.compute_bounds(overlay);
        return available && bounds.contains_point(new Graphene.Point({ x, y }));
    }
    function updateHover(_controller, x, y) {
        const width = overlay.get_allocated_width();
        const overMenu = pointerIsOverMenu(x, y);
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
        if (available && !pointerIsOverMenu(point.x, point.y)) closeMenu();
    });
    animationContainer.add_controller(outsideMenuClick);

    const header = new Gtk.Box({ spacing: 8, css_classes: ['quick-header'] });
    const batteryLabel = new Gtk.Label({ label: '', css_classes: ['battery-label'], xalign: 0 });
    header.append(batteryLabel);
    header.append(new Gtk.Box({ hexpand: true }));
    header.append(button('preferences-system-symbolic', null, () => { closeMenu(); run(['gnome-control-center']); }, 'round-action'));
    const powerConfirmation = new Gtk.Box({ spacing: 8, homogeneous: true });
    const confirmPowerOff = new Gtk.Button({ label: 'Power Off', css_classes: ['notification-action'] });
    confirmPowerOff.connect('clicked', () => run(['systemctl', 'poweroff']));
    const cancelPowerOff = new Gtk.Button({ label: 'Cancel', css_classes: ['notification-action'] });
    cancelPowerOff.connect('clicked', () => powerConfirmation.set_visible(false));
    powerConfirmation.append(confirmPowerOff);
    powerConfirmation.append(cancelPowerOff);
    header.append(button('system-shutdown-symbolic', null, () => powerConfirmation.set_visible(!powerConfirmation.get_visible()), 'round-action'));
    root.append(header);
    root.append(powerConfirmation);
    powerConfirmation.set_visible(false);

    const settings = new Gtk.Box({ orientation: Gtk.Orientation.VERTICAL, spacing: 10 });
    function sliderRow(iconName, initialIconAction, changed) {
        const overlay = new Gtk.Overlay({ css_classes: ['quick-slider'] });
        const scale = Gtk.Scale.new_with_range(Gtk.Orientation.HORIZONTAL, 0, 1, 0.01);
        scale.set_draw_value(false);
        scale.set_hexpand(true);
        scale.set_size_request(-1, SLIDER_HEIGHT_PIXELS);
        scale.connect('value-changed', changed);
        overlay.set_child(scale);
        const icon = button(iconName, null, initialIconAction, 'slider-icon');
        icon.set_halign(Gtk.Align.START);
        icon.set_valign(Gtk.Align.CENTER);
        overlay.add_overlay(icon);
        return { overlay, scale };
    }
    const volumeControl = sliderRow('audio-volume-high-symbolic',
        () => run(['wpctl', 'set-mute', AUDIO_SINK, 'toggle']),
        (scale) => {
            if (!volumeBeingChanged) run(['wpctl', 'set-volume', AUDIO_SINK, String(scale.get_value())]);
        });
    const volume = volumeControl.scale;
    settings.append(volumeControl.overlay);
    let brightnessBeingChanged = false;
    let brightness = null;
    if (brightnessAvailable) {
        const brightnessControl = sliderRow('display-brightness-symbolic', () => {}, (scale) => {
            if (!brightnessBeingChanged) run(['brightnessctl', 'set', `${Math.round(scale.get_value() * PERCENTAGE_MULTIPLIER)}%`]);
        });
        brightness = brightnessControl.scale;
        settings.append(brightnessControl.overlay);
    }

    const toggles = new Gtk.Grid({ column_spacing: 10, row_spacing: 10, column_homogeneous: true });
    const networkDetails = new Gtk.Box({ orientation: Gtk.Orientation.VERTICAL, spacing: 4, css_classes: ['network-details'] });
    const networkDetailsReveal = new Gtk.Revealer({ child: networkDetails, reveal_child: false, transition_type: Gtk.RevealerTransitionType.SLIDE_DOWN, transition_duration: SECTION_TRANSITION_MILLISECONDS });
    let openNetwork = null;
    let networkDetailsSignature = null;
    function toggleWifi() {
        if (network.wifi) network.wifi.enabled = !network.wifi.enabled;
    }
    function toggleWired() {
        const device = network.wired?.device;
        if (!device) return;
        const operation = network.wired.state === AstalNetwork.DeviceState.ACTIVATED ? 'disconnect' : 'connect';
        run(['nmcli', 'device', operation, device.get_iface()]);
    }
    function openNetworkDetails(kind) {
        openNetwork = openNetwork === kind ? null : kind;
        networkDetailsSignature = null;
        if (openNetwork === 'wifi' && network.wifi?.enabled) network.wifi.scan();
        updateNetworkDetails();
    }
    function networkToggle(iconName, title, activate, kind) {
        const container = new Gtk.Box({ css_classes: ['network-toggle'] });
        container.set_overflow(Gtk.Overflow.HIDDEN);
        const content = new Gtk.Box({ spacing: 8, hexpand: true });
        const icon = image(iconName);
        icon.set_valign(Gtk.Align.CENTER);
        content.append(icon);
        const labels = new Gtk.Box({ orientation: Gtk.Orientation.VERTICAL, hexpand: true, valign: Gtk.Align.CENTER });
        labels.append(textLabel(title, 'network-title'));
        const subtitle = textLabel('', 'network-subtitle');
        labels.append(subtitle);
        content.append(labels);
        const main = new Gtk.Button({ child: content, hexpand: true, css_classes: ['network-main'] });
        main.connect('clicked', activate);
        container.append(main);
        const more = button('pan-end-symbolic', null, () => openNetworkDetails(kind), 'network-more');
        container.append(more);
        return { widget: container, icon, subtitle };
    }
    const wired = networkToggle('network-wired-symbolic', 'Wired', toggleWired, 'wired');
    const wifi = networkToggle('network-wireless-symbolic', 'Wi-Fi', toggleWifi, 'wifi');
    const bluetoothButton = button('bluetooth-active-symbolic', 'Bluetooth', () => run(['bluetoothctl', 'power', bluetooth.is_powered ? 'off' : 'on']));
    const dark = button('weather-clear-night-symbolic', 'Dark Style', () => interfaceSettings.set_string('color-scheme', interfaceSettings.get_string('color-scheme') === 'prefer-dark' ? 'default' : 'prefer-dark'));
    const night = button('display-brightness-symbolic', 'Night Light', () => colorSettings.set_boolean('night-light-enabled', !colorSettings.get_boolean('night-light-enabled')));
    const power = button('power-profile-balanced-symbolic', 'Power Mode', () => {
        const profiles = powerProfiles.get_profiles().map((profile) => profile.profile);
        const nextIndex = (profiles.indexOf(powerProfiles.active_profile) + 1) % profiles.length;
        if (profiles.length) powerProfiles.active_profile = profiles[nextIndex];
    });
    const airplane = button('airplane-mode-symbolic', 'Airplane Mode', async () => {
        const isBlocked = airplaneModeIsOn(await output(['rfkill', '--noheadings', '--output', 'SOFT']));
        run(['rfkill', isBlocked ? 'unblock' : 'block', 'all']);
    });
    const expandedToggleButtons = [wired.widget, wifi.widget, bluetoothButton, power, night, dark, airplane];
    let previousNetworkDevices = null;
    function arrangeToggles() {
        const wifiAvailable = Boolean(network.wifi) && network.wifi.state !== AstalNetwork.DeviceState.UNMANAGED;
        const wiredAvailable = Boolean(network.wired?.device?.get_carrier())
            && network.wired.state !== AstalNetwork.DeviceState.UNMANAGED
            && network.wired.state !== AstalNetwork.DeviceState.UNAVAILABLE;
        const devices = `${wifiAvailable}:${wiredAvailable}`;
        if (devices === previousNetworkDevices) return;
        previousNetworkDevices = devices;
        for (const toggle of expandedToggleButtons) {
            if (toggle.get_parent() === toggles) toggles.remove(toggle);
        }
        const availableButtons = expandedToggleButtons.filter((toggle) =>
            (toggle !== wifi.widget || wifiAvailable) && (toggle !== wired.widget || wiredAvailable));
        availableButtons.forEach((toggle, index) => toggles.attach(toggle, index % 2, Math.floor(index / 2), 1, 1));
        compactWifi.set_visible(wifiAvailable);
        compactWired.set_visible(wiredAvailable);
        if ((openNetwork === 'wifi' && !wifiAvailable) || (openNetwork === 'wired' && !wiredAvailable)) {
            openNetwork = null;
            updateNetworkDetails();
        }
    }
    settings.append(toggles);
    settings.append(networkDetailsReveal);
    const settingsReveal = new Gtk.Revealer({ child: settings, reveal_child: true, transition_type: Gtk.RevealerTransitionType.SLIDE_DOWN, transition_duration: SECTION_TRANSITION_MILLISECONDS });
    root.append(settingsReveal);

    function updateNetworkDetails() {
        networkDetailsReveal.set_reveal_child(openNetwork !== null);
        if (!openNetwork) return;
        const isWifi = openNetwork === 'wifi';
        const accessPoints = isWifi && network.wifi?.enabled ? [...(network.wifi.get_access_points() ?? [])] : [];
        accessPoints.sort((first, second) => {
            const connectedFirst = Number(second.ssid === network.wifi.ssid) - Number(first.ssid === network.wifi.ssid);
            return connectedFirst || second.strength - first.strength;
        });
        const distinctAccessPoints = [];
        const seenNames = new Set();
        for (const accessPoint of accessPoints) {
            if (!accessPoint.ssid || seenNames.has(accessPoint.ssid)) continue;
            seenNames.add(accessPoint.ssid);
            distinctAccessPoints.push(accessPoint);
            if (distinctAccessPoints.length >= MAXIMUM_VISIBLE_NETWORKS) break;
        }
        const wiredDevice = network.wired?.device;
        const activeWired = wiredDevice?.get_active_connection();
        const wiredConnected = network.wired?.state === AstalNetwork.DeviceState.ACTIVATED;
        const wiredProfiles = wiredDevice?.get_available_connections() ?? [];
        const signature = JSON.stringify([openNetwork, activeWired?.get_uuid(), wiredConnected,
            wiredProfiles.map((profile) => [profile.get_uuid(), profile.get_id()]),
            network.wifi?.enabled, network.wifi?.ssid, distinctAccessPoints.map((point) => point.ssid)]);
        if (signature === networkDetailsSignature) return;
        networkDetailsSignature = signature;
        clear(networkDetails);
        networkDetails.append(textLabel(isWifi ? 'Wi-Fi' : 'Wired Connections', 'network-details-title'));
        if (isWifi) {
            if (!network.wifi?.enabled) {
                networkDetails.append(textLabel('Wi-Fi is off', 'network-details-status'));
            } else if (distinctAccessPoints.length === 0) {
                networkDetails.append(textLabel('No networks found', 'network-details-status'));
            }
            for (const accessPoint of distinctAccessPoints) {
                const isConnected = accessPoint.ssid === network.wifi.ssid;
                const row = button(accessPoint.icon_name || 'network-wireless-symbolic', accessPoint.ssid, () => {
                    if (isConnected) return;
                    if (accessPoint.requires_password && (accessPoint.get_connections() ?? []).length === 0) {
                        closeMenu();
                        run(['gnome-control-center', 'wifi']);
                        return;
                    }
                    accessPoint.activate(null, null, (point, result) => {
                        try { point.activate_finish(result); } catch (error) { logError(error); }
                    });
                }, 'network-detail-button');
                if (isConnected) row.add_css_class('network-detail-active');
                networkDetails.append(row);
            }
        } else {
            if (wiredProfiles.length === 0) {
                networkDetails.append(button('network-wired-symbolic', 'Connect', toggleWired, 'network-detail-button'));
            }
            for (const profile of wiredProfiles) {
                const isConnected = wiredConnected && activeWired?.get_uuid() === profile.get_uuid();
                const connection = button('network-wired-symbolic', profile.get_id(), () => {
                    if (isConnected) toggleWired();
                    else run(['nmcli', 'connection', 'up', 'uuid', profile.get_uuid(), 'ifname', wiredDevice.get_iface()]);
                }, 'network-detail-button');
                if (isConnected) connection.add_css_class('network-detail-active');
                networkDetails.append(connection);
            }
        }
        const settingsButton = button('emblem-system-symbolic', isWifi ? 'Wi-Fi Settings' : 'Wired Settings', () => {
            closeMenu();
            run(['gnome-control-center', isWifi ? 'wifi' : 'network']);
        }, 'network-detail-button');
        networkDetails.append(settingsButton);
    }

    const compactToggles = new Gtk.Box({ spacing: 8, homogeneous: true });
    const compactWired = button('network-wired-symbolic', null, toggleWired, 'round-action');
    const compactWifi = button('network-wireless-symbolic', null, toggleWifi, 'round-action');
    const compactBluetooth = button('bluetooth-active-symbolic', null, () => run(['bluetoothctl', 'power', bluetooth.is_powered ? 'off' : 'on']), 'round-action');
    const compactPower = button('power-profile-balanced-symbolic', null, () => power.emit('clicked'), 'round-action');
    const compactAirplane = button('airplane-mode-symbolic', null, () => airplane.emit('clicked'), 'round-action');
    const compactDark = button('weather-clear-night-symbolic', null, () => interfaceSettings.set_string('color-scheme', interfaceSettings.get_string('color-scheme') === 'prefer-dark' ? 'default' : 'prefer-dark'), 'round-action');
    const compactNight = button('display-brightness-symbolic', null, () => colorSettings.set_boolean('night-light-enabled', !colorSettings.get_boolean('night-light-enabled')), 'round-action');
    [compactWired, compactWifi, compactBluetooth, compactPower, compactNight, compactDark, compactAirplane].forEach((item) => compactToggles.append(item));
    arrangeToggles();
    const compactReveal = new Gtk.Revealer({ child: compactToggles, reveal_child: false, transition_type: Gtk.RevealerTransitionType.SLIDE_DOWN, transition_duration: SECTION_TRANSITION_MILLISECONDS });
    root.append(compactReveal);

    const media = new Gtk.Box({ spacing: 10, css_classes: ['media-card'] });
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
    const mediaTitle = textLabel('', 'media-title');
    const mediaArtist = textLabel('', 'media-artist');
    mediaText.append(mediaTitle);
    mediaText.append(mediaArtist);
    media.append(mediaText);
    const playIcon = image('media-playback-start-symbolic');
    const playButton = new Gtk.Button({ child: playIcon, css_classes: ['round-action'] });
    playButton.connect('clicked', () => run(['playerctl', 'play-pause']));
    media.append(playButton);
    media.append(button('media-skip-forward-symbolic', null, () => run(['playerctl', 'next']), 'round-action'));
    root.append(media);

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

    const expandSettings = new Gtk.Button({ label: 'Expand Settings  ›', halign: Gtk.Align.CENTER, css_classes: ['expand-button'] });
    expandSettings.connect('clicked', () => { notificationsExpanded = false; refreshNotifications(); });
    root.append(expandSettings);
    const notificationList = new Gtk.Box({ orientation: Gtk.Orientation.VERTICAL, spacing: 10 });
    const scroll = new Gtk.ScrolledWindow({ child: notificationList, hscrollbar_policy: Gtk.PolicyType.NEVER, vscrollbar_policy: Gtk.PolicyType.AUTOMATIC, max_content_height: MAXIMUM_NOTIFICATION_LIST_HEIGHT_PIXELS, propagate_natural_height: true });
    root.append(scroll);
    const expandNotifications = new Gtk.Button({ halign: Gtk.Align.CENTER, css_classes: ['expand-button'] });
    expandNotifications.connect('clicked', () => { notificationsExpanded = true; refreshNotifications(); });
    root.append(expandNotifications);

    function refreshNotifications() {
        scroll.set_policy(Gtk.PolicyType.NEVER, notificationsExpanded ? Gtk.PolicyType.AUTOMATIC : Gtk.PolicyType.NEVER);
        settingsReveal.set_reveal_child(!notificationsExpanded);
        compactReveal.set_reveal_child(notificationsExpanded);
        expandSettings.set_visible(notificationsExpanded);
        expandNotifications.set_visible(!notificationsExpanded && notifications.items.length > 1);
        expandNotifications.set_label(`${notifications.items.length - 1} More Notifications  ›`);
        clear(notificationList);
        const visibleItems = notificationsExpanded ? notifications.items : notifications.items.slice(0, 1);
        visibleItems.forEach((item) => notificationList.append(notificationCard(item, notifications)));
        if (visibleItems.length === 0) {
            notificationList.append(new Gtk.Label({ label: notifications.available ? 'No notifications' : 'Notifications unavailable', css_classes: ['empty-notifications'] }));
        }
        const contentWidth = Math.max(1, (root.get_allocated_width() || MENU_WIDTH_PIXELS) - MENU_HORIZONTAL_PADDING_PIXELS);
        const [, naturalHeight] = notificationList.measure(Gtk.Orientation.VERTICAL, contentWidth);
        scroll.set_min_content_height(Math.min(naturalHeight, MAXIMUM_NOTIFICATION_LIST_HEIGHT_PIXELS));
    }
    notifications.subscribe(refreshNotifications);

    let commandStateBeingRead = false;
    async function readCommandState() {
        if (commandStateBeingRead) return;
        commandStateBeingRead = true;
        try {
            const [rfkillOutput, currentBrightness, maximumBrightness, volumeOutput, mediaOutput] = await Promise.all([
                output(['rfkill', '--noheadings', '--output', 'SOFT']),
                brightnessAvailable ? output(['brightnessctl', 'get']) : '',
                brightnessAvailable ? output(['brightnessctl', 'max']) : '',
                output(['wpctl', 'get-volume', AUDIO_SINK]),
                output(['playerctl', 'metadata', '--format', MEDIA_FORMAT]),
            ]);
            const airplaneActive = airplaneModeIsOn(rfkillOutput);
            appendClass(airplane, 'quick-active', airplaneActive);
            appendClass(compactAirplane, 'quick-active', airplaneActive);
            const maximum = Number(maximumBrightness);
            if (brightnessAvailable && maximum > 0) {
                brightnessBeingChanged = true;
                brightness.set_value(Number(currentBrightness) / maximum);
                brightnessBeingChanged = false;
            }
            const level = Number(volumeOutput.match(/Volume:\s*([\d.]+)/)?.[1] ?? 0);
            volumeBeingChanged = true;
            volume.set_value(Math.min(1, level));
            volumeBeingChanged = false;
            const metadata = mediaOutput.split('\t');
            media.set_visible(Boolean(metadata[1]));
            mediaTitle.set_label(metadata[1] ?? '');
            mediaArtist.set_label(metadata[2] ?? '');
            playIcon.set_from_icon_name(metadata[0] === 'Playing' ? 'media-playback-pause-symbolic' : 'media-playback-start-symbolic');
            updateCover(metadata[3] ?? '', metadata[4] ?? '');
        } catch (error) {
            logError(error);
        } finally {
            commandStateBeingRead = false;
        }
    }
    const refresh = () => {
        if (!menu.get_visible()) return GLib.SOURCE_CONTINUE;
        arrangeToggles();
        batteryLabel.set_visible(battery.is_present);
        if (battery.is_present) batteryLabel.set_label(`▣  ${Math.round(battery.percentage * PERCENTAGE_MULTIPLIER)}%`);
        const wiredConnected = network.wired?.state === AstalNetwork.DeviceState.ACTIVATED;
        const wiredName = network.wired?.device?.get_active_connection()?.get_id() ?? '';
        wired.subtitle.set_label(wiredConnected ? wiredName : 'Disconnected');
        wired.icon.set_from_icon_name(network.wired?.icon_name ?? 'network-wired-symbolic');
        wifi.subtitle.set_label(network.wifi?.enabled ? (network.wifi.ssid || 'Not Connected') : 'Off');
        wifi.icon.set_from_icon_name(network.wifi?.icon_name ?? 'network-wireless-symbolic');
        appendClass(wired.widget, 'quick-active', wiredConnected);
        appendClass(compactWired, 'quick-active', wiredConnected);
        appendClass(wifi.widget, 'quick-active', Boolean(network.wifi?.enabled));
        updateNetworkDetails();
        appendClass(compactWifi, 'quick-active', Boolean(network.wifi?.enabled));
        appendClass(bluetoothButton, 'quick-active', bluetooth.is_powered);
        appendClass(compactBluetooth, 'quick-active', bluetooth.is_powered);
        appendClass(dark, 'quick-active', interfaceSettings.get_string('color-scheme') === 'prefer-dark');
        appendClass(compactDark, 'quick-active', interfaceSettings.get_string('color-scheme') === 'prefer-dark');
        appendClass(night, 'quick-active', colorSettings.get_boolean('night-light-enabled'));
        appendClass(compactNight, 'quick-active', colorSettings.get_boolean('night-light-enabled'));
        // Starting the helper processes still costs the main loop a few milliseconds
        // each, so it waits until the menu has finished opening.
        if (animationProgress >= 1) readCommandState();
        return GLib.SOURCE_CONTINUE;
    };
    whenMenuFinishesOpening = readCommandState;
    menu.connect('notify::visible', refresh);
    refresh();
    GLib.timeout_add_seconds(GLib.PRIORITY_DEFAULT, REFRESH_SECONDS, refresh);
    return {
        toggle() {
            if (menuIsOpening) closeMenu();
            else openMenu();
        },
    };
}
