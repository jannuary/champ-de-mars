import Astal from 'gi://Astal?version=4.0';
import AstalPowerProfiles from 'gi://AstalPowerProfiles?version=0.1';
import Gio from 'gi://Gio?version=2.0';
import GLib from 'gi://GLib?version=2.0';
import Gtk from 'gi://Gtk?version=4.0';

const MENU_WIDTH_PIXELS = 390;
const MENU_TOP_MARGIN_PIXELS = 40;
const REFRESH_SECONDS = 2;
const PERCENTAGE_MULTIPLIER = 100;
const AUDIO_SINK = '@DEFAULT_AUDIO_SINK@';
const MEDIA_FORMAT = '{{status}}\t{{title}}\t{{artist}}';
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
    const content = new Gtk.Box({ spacing: 8, halign: Gtk.Align.CENTER, valign: Gtk.Align.CENTER });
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
    const batteryLabel = new Gtk.Label({ label: '', css_classes: ['battery-label'], hexpand: true, xalign: 0 });
    header.append(batteryLabel);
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
    const volumeRow = new Gtk.Box({ spacing: 10, css_classes: ['quick-slider'] });
    const volumeButton = button('audio-volume-high-symbolic', null, () => run(['wpctl', 'set-mute', AUDIO_SINK, 'toggle']), 'slider-icon');
    volumeRow.append(volumeButton);
    const volume = Gtk.Scale.new_with_range(Gtk.Orientation.HORIZONTAL, 0, 1, 0.01);
    volume.set_draw_value(false);
    volume.set_hexpand(true);
    volume.connect('value-changed', () => {
        if (volumeBeingChanged) return;
        run(['wpctl', 'set-volume', AUDIO_SINK, String(volume.get_value())]);
    });
    volumeRow.append(volume);
    settings.append(volumeRow);
    const brightness = Gtk.Scale.new_with_range(Gtk.Orientation.HORIZONTAL, 0, 1, 0.01);
    let brightnessBeingChanged = false;
    if (brightnessAvailable) {
        const brightnessRow = new Gtk.Box({ spacing: 10, css_classes: ['quick-slider'] });
        brightnessRow.append(image('display-brightness-symbolic'));
        brightness.set_draw_value(false);
        brightness.set_hexpand(true);
        brightness.connect('value-changed', () => {
            if (!brightnessBeingChanged) run(['brightnessctl', 'set', `${Math.round(brightness.get_value() * PERCENTAGE_MULTIPLIER)}%`]);
        });
        brightnessRow.append(brightness);
        settings.append(brightnessRow);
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
    root.append(settings);

    const compactToggles = new Gtk.Box({ spacing: 8, homogeneous: true });
    const compactWifi = button('network-wireless-symbolic', null, () => run(['nmcli', 'radio', 'wifi', network.wifi?.enabled ? 'off' : 'on']), 'round-action');
    const compactBluetooth = button('bluetooth-active-symbolic', null, () => run(['bluetoothctl', 'power', bluetooth.is_powered ? 'off' : 'on']), 'round-action');
    const compactPower = button('power-profile-balanced-symbolic', null, () => power.emit('clicked'), 'round-action');
    const compactAirplane = button('airplane-mode-symbolic', null, () => airplane.emit('clicked'), 'round-action');
    const compactDark = button('weather-clear-night-symbolic', null, () => interfaceSettings.set_string('color-scheme', interfaceSettings.get_string('color-scheme') === 'prefer-dark' ? 'default' : 'prefer-dark'), 'round-action');
    const compactNight = button('display-brightness-symbolic', null, () => colorSettings.set_boolean('night-light-enabled', !colorSettings.get_boolean('night-light-enabled')), 'round-action');
    [compactWifi, compactBluetooth, compactPower, compactNight, compactDark, compactAirplane].forEach((item) => compactToggles.append(item));
    root.append(compactToggles);

    const media = new Gtk.Box({ spacing: 10, css_classes: ['media-card'] });
    media.append(image('audio-x-generic-symbolic'));
    const mediaText = new Gtk.Box({ orientation: Gtk.Orientation.VERTICAL, hexpand: true, valign: Gtk.Align.CENTER });
    const mediaTitle = textLabel('', 'media-title');
    const mediaArtist = textLabel('', 'media-artist');
    mediaText.append(mediaTitle);
    mediaText.append(mediaArtist);
    media.append(mediaText);
    media.append(button('media-playback-start-symbolic', null, () => run(['playerctl', 'play-pause']), 'round-action'));
    media.append(button('media-skip-forward-symbolic', null, () => run(['playerctl', 'next']), 'round-action'));
    root.append(media);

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
        settings.set_visible(!notificationsExpanded);
        compactToggles.set_visible(notificationsExpanded);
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
        batteryLabel.set_label(battery.is_present ? `▣  ${Math.round(battery.percentage * PERCENTAGE_MULTIPLIER)}%` : 'Quick Settings');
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
        return GLib.SOURCE_CONTINUE;
    };
    menu.connect('notify::visible', refresh);
    refresh();
    GLib.timeout_add_seconds(GLib.PRIORITY_DEFAULT, REFRESH_SECONDS, refresh);
    return menu;
}
