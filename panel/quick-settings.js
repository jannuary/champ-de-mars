import Astal from 'gi://Astal?version=4.0';
import AstalPowerProfiles from 'gi://AstalPowerProfiles?version=0.1';
import Gio from 'gi://Gio?version=2.0';
import Gdk from 'gi://Gdk?version=4.0';
import GdkPixbuf from 'gi://GdkPixbuf?version=2.0';
import Soup from 'gi://Soup?version=3.0';
import GLib from 'gi://GLib?version=2.0';
import Gtk from 'gi://Gtk?version=4.0';

const MENU_WIDTH_PIXELS = 390;
const MENU_TOP_MARGIN_PIXELS = 40;
const REFRESH_SECONDS = 2;
const PERCENTAGE_MULTIPLIER = 100;
const AUDIO_SINK = '@DEFAULT_AUDIO_SINK@';
const MEDIA_FORMAT = '{{status}}\t{{title}}\t{{artist}}\t{{mpris:artUrl}}\t{{xesam:url}}';
const ALBUM_ART_SIZE_PIXELS = 56;
const SLIDER_HEIGHT_PIXELS = 40;
const SECTION_TRANSITION_MILLISECONDS = 180;
const MAXIMUM_SUMMARY_LINES = 2;
const ICON_SIZE_PIXELS = 16;

function run(argumentsList) {
    try {
        Gio.Subprocess.new(argumentsList, Gio.SubprocessFlags.STDOUT_SILENCE | Gio.SubprocessFlags.STDERR_SILENCE);
    } catch (error) {
        logError(error);
    }
}

function output(argumentsList) {
    try {
        const process = Gio.Subprocess.new(argumentsList, Gio.SubprocessFlags.STDOUT_PIPE | Gio.SubprocessFlags.STDERR_SILENCE);
        const [, text] = process.communicate_utf8(null, null);
        return process.get_successful() ? text.trim() : '';
    } catch (_) {
        return '';
    }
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

function notificationCard(notification, notifications) {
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

export function createQuickSettings(application, monitor, index, notifications, network, bluetooth, battery) {
    let notificationsExpanded = false;
    let volumeBeingChanged = false;
    const interfaceSettings = new Gio.Settings({ schema_id: 'org.gnome.desktop.interface' });
    const colorSettings = new Gio.Settings({ schema_id: 'org.gnome.settings-daemon.plugins.color' });
    const powerProfiles = AstalPowerProfiles.get_default();
    const brightnessAvailable = GLib.find_program_in_path('brightnessctl') !== null;
    const root = new Gtk.Box({ orientation: Gtk.Orientation.VERTICAL, spacing: 12, css_classes: ['quick-menu'] });
    root.set_size_request(MENU_WIDTH_PIXELS, -1);
    const menu = new Astal.Window({
        application,
        namespace: `champ-de-mars-quick-settings-${index}`,
        gdkmonitor: monitor,
        anchor: Astal.WindowAnchor.TOP | Astal.WindowAnchor.RIGHT,
        exclusivity: Astal.Exclusivity.IGNORE,
        layer: Astal.Layer.OVERLAY,
        margin_top: MENU_TOP_MARGIN_PIXELS,
        margin_right: 6,
        child: root,
    });

    const header = new Gtk.Box({ spacing: 8, css_classes: ['quick-header'] });
    const batteryLabel = new Gtk.Label({ label: '', css_classes: ['battery-label'], xalign: 0 });
    header.append(batteryLabel);
    header.append(new Gtk.Box({ hexpand: true }));
    header.append(button('preferences-system-symbolic', null, () => run(['gnome-control-center']), 'round-action'));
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
    const wifi = button('network-wireless-symbolic', 'Wi-Fi', () => run(['nmcli', 'radio', 'wifi', network.wifi?.enabled ? 'off' : 'on']));
    const bluetoothButton = button('bluetooth-active-symbolic', 'Bluetooth', () => run(['bluetoothctl', 'power', bluetooth.is_powered ? 'off' : 'on']));
    const dark = button('weather-clear-night-symbolic', 'Dark Style', () => interfaceSettings.set_string('color-scheme', interfaceSettings.get_string('color-scheme') === 'prefer-dark' ? 'default' : 'prefer-dark'));
    const night = button('display-brightness-symbolic', 'Night Light', () => colorSettings.set_boolean('night-light-enabled', !colorSettings.get_boolean('night-light-enabled')));
    const power = button('power-profile-balanced-symbolic', 'Power Mode', () => {
        const profiles = powerProfiles.get_profiles().map((profile) => profile.profile);
        const nextIndex = (profiles.indexOf(powerProfiles.active_profile) + 1) % profiles.length;
        if (profiles.length) powerProfiles.active_profile = profiles[nextIndex];
    });
    const airplane = button('airplane-mode-symbolic', 'Airplane Mode', () => {
        const isBlocked = output(['rfkill', '--noheadings', '--output', 'SOFT']).split('\n').some((state) => state.trim() === 'blocked');
        run(['rfkill', isBlocked ? 'unblock' : 'block', 'all']);
    });
    toggles.attach(wifi, 0, 0, 1, 1);
    toggles.attach(bluetoothButton, 1, 0, 1, 1);
    toggles.attach(power, 0, 1, 1, 1);
    toggles.attach(night, 1, 1, 1, 1);
    toggles.attach(dark, 0, 2, 1, 1);
    toggles.attach(airplane, 1, 2, 1, 1);
    settings.append(toggles);
    const settingsReveal = new Gtk.Revealer({ child: settings, reveal_child: true, transition_type: Gtk.RevealerTransitionType.SLIDE_DOWN, transition_duration: SECTION_TRANSITION_MILLISECONDS });
    root.append(settingsReveal);

    const compactToggles = new Gtk.Box({ spacing: 8, homogeneous: true });
    const compactWifi = button('network-wireless-symbolic', null, () => run(['nmcli', 'radio', 'wifi', network.wifi?.enabled ? 'off' : 'on']), 'round-action');
    const compactBluetooth = button('bluetooth-active-symbolic', null, () => run(['bluetoothctl', 'power', bluetooth.is_powered ? 'off' : 'on']), 'round-action');
    const compactPower = button('power-profile-balanced-symbolic', null, () => power.emit('clicked'), 'round-action');
    const compactAirplane = button('airplane-mode-symbolic', null, () => airplane.emit('clicked'), 'round-action');
    const compactDark = button('weather-clear-night-symbolic', null, () => interfaceSettings.set_string('color-scheme', interfaceSettings.get_string('color-scheme') === 'prefer-dark' ? 'default' : 'prefer-dark'), 'round-action');
    const compactNight = button('display-brightness-symbolic', null, () => colorSettings.set_boolean('night-light-enabled', !colorSettings.get_boolean('night-light-enabled')), 'round-action');
    [compactWifi, compactBluetooth, compactPower, compactNight, compactDark, compactAirplane].forEach((item) => compactToggles.append(item));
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
    const scroll = new Gtk.ScrolledWindow({ child: notificationList, hscrollbar_policy: Gtk.PolicyType.NEVER, vscrollbar_policy: Gtk.PolicyType.AUTOMATIC, max_content_height: 420, propagate_natural_height: true });
    root.append(scroll);
    const expandNotifications = new Gtk.Button({ halign: Gtk.Align.CENTER, css_classes: ['expand-button'] });
    expandNotifications.connect('clicked', () => { notificationsExpanded = true; refreshNotifications(); });
    root.append(expandNotifications);

    function refreshNotifications() {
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
    }
    notifications.subscribe(refreshNotifications);

    const refresh = () => {
        if (!menu.get_visible()) return GLib.SOURCE_CONTINUE;
        batteryLabel.set_visible(battery.is_present);
        if (battery.is_present) batteryLabel.set_label(`▣  ${Math.round(battery.percentage * PERCENTAGE_MULTIPLIER)}%`);
        appendClass(wifi, 'quick-active', Boolean(network.wifi?.enabled));
        appendClass(compactWifi, 'quick-active', Boolean(network.wifi?.enabled));
        appendClass(bluetoothButton, 'quick-active', bluetooth.is_powered);
        appendClass(compactBluetooth, 'quick-active', bluetooth.is_powered);
        appendClass(dark, 'quick-active', interfaceSettings.get_string('color-scheme') === 'prefer-dark');
        appendClass(compactDark, 'quick-active', interfaceSettings.get_string('color-scheme') === 'prefer-dark');
        appendClass(night, 'quick-active', colorSettings.get_boolean('night-light-enabled'));
        const airplaneActive = output(['rfkill', '--noheadings', '--output', 'SOFT']).split('\n').some((state) => state.trim() === 'blocked');
        appendClass(airplane, 'quick-active', airplaneActive);
        appendClass(compactAirplane, 'quick-active', airplaneActive);
        if (brightnessAvailable) {
            const current = Number(output(['brightnessctl', 'get']));
            const maximum = Number(output(['brightnessctl', 'max']));
            brightnessBeingChanged = true;
            if (maximum > 0) brightness.set_value(current / maximum);
            brightnessBeingChanged = false;
        }
        appendClass(compactNight, 'quick-active', colorSettings.get_boolean('night-light-enabled'));
        const volumeOutput = output(['wpctl', 'get-volume', AUDIO_SINK]);
        const level = Number(volumeOutput.match(/Volume:\s*([\d.]+)/)?.[1] ?? 0);
        volumeBeingChanged = true;
        volume.set_value(Math.min(1, level));
        volumeBeingChanged = false;
        const metadata = output(['playerctl', 'metadata', '--format', MEDIA_FORMAT]).split('\t');
        media.set_visible(Boolean(metadata[1]));
        mediaTitle.set_label(metadata[1] ?? '');
        mediaArtist.set_label(metadata[2] ?? '');
        playIcon.set_from_icon_name(metadata[0] === 'Playing' ? 'media-playback-pause-symbolic' : 'media-playback-start-symbolic');
        updateCover(metadata[3] ?? '', metadata[4] ?? '');
        return GLib.SOURCE_CONTINUE;
    };
    menu.connect('notify::visible', refresh);
    refresh();
    GLib.timeout_add_seconds(GLib.PRIORITY_DEFAULT, REFRESH_SECONDS, refresh);
    return menu;
}
