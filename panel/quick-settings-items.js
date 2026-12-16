import AstalBattery from 'gi://AstalBattery?version=0.1';
import AstalNetwork from 'gi://AstalNetwork?version=0.1';
import AstalPowerProfiles from 'gi://AstalPowerProfiles?version=0.1';
import Gdk from 'gi://Gdk?version=4.0';
import Gio from 'gi://Gio?version=2.0';
import GioUnix from 'gi://GioUnix?version=2.0';
import GLib from 'gi://GLib?version=2.0';
import GObject from 'gi://GObject?version=2.0';
import Gtk from 'gi://Gtk?version=4.0';

import {
    PopupMenuItem, QuickMenuToggle, QuickSlider, QuickToggle, QuickToggleMenu, popupSeparatorMenuItem,
} from './quick-settings-widgets.js';

const AUDIO_SINK = '@DEFAULT_AUDIO_SINK@';
const PERCENTAGE_MULTIPLIER = 100;
const BATTERY_FILL_STEP = 10;
const FULL_BATTERY_FILL_LEVEL = 100;
const MAXIMUM_VISIBLE_NETWORKS = 8;
const VOLUME_ICON_STEPS = 3;
const SYSTEM_ITEM_SPACING_PIXELS = 12;
const DEFAULT_SELECTED_POWER_PROFILE = 'power-saver';
const BALANCED_POWER_PROFILE = 'balanced';
const VOLUME_ICONS = ['audio-volume-muted-symbolic', 'audio-volume-low-symbolic', 'audio-volume-medium-symbolic', 'audio-volume-high-symbolic'];
const POWER_PROFILES = {
    'performance': { name: 'Performance', iconName: 'power-profile-performance-symbolic' },
    'balanced': { name: 'Balanced', iconName: 'power-profile-balanced-symbolic' },
    'power-saver': { name: 'Power Saver', iconName: 'power-profile-power-saver-symbolic' },
};
const CUSTOM_POWER_PROFILE = { name: 'Custom', iconName: 'power-profile-balanced-symbolic' };
const ON = 'on';
const OFF = 'off';
const INSTANT_REPLAY_ICON = 'document-open-recent-symbolic';
const INSTANT_REPLAY_LENGTH_SETTING = 'replay-length';
const INSTANT_REPLAY_SOUNDS = [{ setting: 'audio', name: 'Desktop Audio' }, { setting: 'microphone', name: 'Microphone' }];
const INSTANT_REPLAY_LENGTHS = [
    { seconds: 30, name: '30 Seconds', subtitle: 'Last 30 Seconds' },
    { seconds: 60, name: '1 Minute', subtitle: 'Last Minute' },
    { seconds: 300, name: '5 Minutes', subtitle: 'Last 5 Minutes' },
];

export function run(argumentsList) {
    try {
        Gio.Subprocess.new(argumentsList, Gio.SubprocessFlags.STDOUT_SILENCE | Gio.SubprocessFlags.STDERR_SILENCE);
    } catch (error) {
        logError(error);
    }
}

export function output(argumentsList) {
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

function compositorFile(suffix) {
    return Gio.File.new_for_path(GLib.build_filenamev([GLib.get_user_runtime_dir(), `champ-de-mars-${GLib.getenv('WAYLAND_DISPLAY')}.${suffix}`]));
}

export function askCompositor(request) {
    compositorFile('requests').append_to_async(Gio.FileCreateFlags.NONE, GLib.PRIORITY_DEFAULT, null, (file, opened) => {
        try {
            const stream = file.append_to_finish(opened);
            stream.write_all(new TextEncoder().encode(`${request}\n`), null);
            stream.close(null);
        } catch (error) {
            logError(error);
        }
    });
}

function clear(box) {
    for (let child = box.get_first_child(); child; child = box.get_first_child()) box.remove(child);
}

function iconButton(iconName, accessibleName, callback) {
    const button = new Gtk.Button({ icon_name: iconName, css_classes: ['icon-button'] });
    button.update_property([Gtk.AccessibleProperty.LABEL], [accessibleName]);
    button.connect('clicked', callback);
    return button;
}

function settingsLauncher(panel) {
    return () => run(['gnome-control-center', panel]);
}

function batteryIconName(battery) {
    const fillLevel = BATTERY_FILL_STEP * Math.floor(battery.percentage * PERCENTAGE_MULTIPLIER / BATTERY_FILL_STEP);
    const charging = battery.state === AstalBattery.State.CHARGING;
    const charged = battery.state === AstalBattery.State.FULLY_CHARGED || (charging && fillLevel === FULL_BATTERY_FILL_LEVEL);
    if (charged) return 'battery-level-100-charged-symbolic';
    return `battery-level-${fillLevel}${charging ? '-charging' : ''}-symbolic`;
}

const PowerToggle = GObject.registerClass(class PowerToggle extends QuickToggle {
    constructor(battery, closeQuickSettings) {
        super({ css_classes: ['quick-toggle', 'power-item'] });
        this._battery = battery;
        this.connect('clicked', () => {
            closeQuickSettings();
            run(['gnome-control-center', 'power']);
        });
    }

    sync() {
        this.visible = this._battery.is_present;
        if (!this.visible) return;
        this.title = `${Math.round(this._battery.percentage * PERCENTAGE_MULTIPLIER)}%`;
        this.icon_name = batteryIconName(this._battery);
    }
});

function shutdownItem(closeQuickSettings) {
    const button = iconButton('system-shutdown-symbolic', 'Power Off Menu', () => button.menu.open());
    button.menu = new QuickToggleMenu(closeQuickSettings);
    button.menu.setHeader('system-shutdown-symbolic', 'Power Off');
    const systemAction = (label, command) => button.menu.addAction(label, () => {
        closeQuickSettings();
        run(command);
    });
    systemAction('Suspend', ['systemctl', 'suspend']);
    systemAction('Restart', ['systemctl', 'reboot']);
    systemAction('Power Off', ['systemctl', 'poweroff']);
    const sessionId = GLib.getenv('XDG_SESSION_ID');
    if (sessionId) {
        button.menu.addMenuItem(popupSeparatorMenuItem());
        systemAction('Log Out', ['loginctl', 'terminate-session', sessionId]);
    }
    return button;
}

export const SystemItem = GObject.registerClass(class SystemItem extends Gtk.Box {
    constructor(battery, closeQuickSettings, hideQuickSettingsAtOnce) {
        super({ css_classes: ['quick-settings-system-item'], spacing: SYSTEM_ITEM_SPACING_PIXELS });
        this._powerToggle = new PowerToggle(battery, closeQuickSettings);
        this.append(this._powerToggle);
        const laptopSpacer = new Gtk.Box({ hexpand: true });
        this._powerToggle.bind_property('visible', laptopSpacer, 'visible', GObject.BindingFlags.SYNC_CREATE);
        this.append(laptopSpacer);
        if (compositorFile('requests').query_exists(null)) {
            this.append(iconButton('applets-screenshooter-symbolic', 'Take Screenshot', () => {
                hideQuickSettingsAtOnce();
                askCompositor('screenshot');
            }));
        }
        const settingsApplication = GioUnix.DesktopAppInfo.new('org.gnome.Settings.desktop');
        if (settingsApplication) {
            const settingsItem = new Gtk.Button({ child: Gtk.Image.new_from_gicon(settingsApplication.get_icon()), css_classes: ['icon-button'] });
            settingsItem.update_property([Gtk.AccessibleProperty.LABEL], [settingsApplication.get_name()]);
            settingsItem.connect('clicked', () => {
                closeQuickSettings();
                settingsApplication.launch([], Gdk.Display.get_default().get_app_launch_context());
            });
            this.append(settingsItem);
        }
        const desktopSpacer = new Gtk.Box({ hexpand: true });
        this._powerToggle.bind_property('visible', desktopSpacer, 'visible', GObject.BindingFlags.SYNC_CREATE | GObject.BindingFlags.INVERT_BOOLEAN);
        this.append(desktopSpacer);
        this.append(iconButton('system-lock-screen-symbolic', 'Lock Screen', () => {
            closeQuickSettings();
            run(['loginctl', 'lock-session']);
        }));
        const shutdown = shutdownItem(closeQuickSettings);
        this.append(shutdown);
        this.menu = shutdown.menu;
    }

    sync() {
        this._powerToggle.sync();
    }
});

export const OutputStreamSlider = GObject.registerClass(class OutputStreamSlider extends QuickSlider {
    constructor() {
        super({ iconName: VOLUME_ICONS.at(-1), iconReactive: true, iconLabel: 'Mute', accessibleName: 'Volume' });
        this._volumeBeingRead = false;
        this.connect('icon-clicked', () => run(['wpctl', 'set-mute', AUDIO_SINK, 'toggle']));
        this.slider.connect('value-changed', (scale) => {
            if (!this._volumeBeingRead) run(['wpctl', 'set-volume', AUDIO_SINK, String(scale.get_value())]);
        });
    }

    async syncFromCommands() {
        const volumeOutput = await output(['wpctl', 'get-volume', AUDIO_SINK]);
        const level = Math.min(1, Number(volumeOutput.match(/Volume:\s*([\d.]+)/)?.[1] ?? 0));
        const muted = volumeOutput.includes('[MUTED]');
        this._volumeBeingRead = true;
        this.slider.set_value(level);
        this._volumeBeingRead = false;
        const iconIndex = muted || level <= 0 ? 0 : Math.min(VOLUME_ICON_STEPS, Math.max(1, Math.ceil(VOLUME_ICON_STEPS * level)));
        this.iconName = VOLUME_ICONS[iconIndex];
        this.iconLabel = muted ? 'Unmute' : 'Mute';
    }
});

export const BrightnessSlider = GObject.registerClass(class BrightnessSlider extends QuickSlider {
    constructor() {
        super({ iconName: 'display-brightness-symbolic', accessibleName: 'Brightness' });
        this._brightnessBeingRead = false;
        this.visible = GLib.find_program_in_path('brightnessctl') !== null;
        this.slider.connect('value-changed', (scale) => {
            if (!this._brightnessBeingRead) run(['brightnessctl', 'set', `${Math.round(scale.get_value() * PERCENTAGE_MULTIPLIER)}%`]);
        });
    }

    async syncFromCommands() {
        if (!this.visible) return;
        const [current, maximum] = await Promise.all([output(['brightnessctl', 'get']), output(['brightnessctl', 'max'])]);
        if (!(Number(maximum) > 0)) return;
        this._brightnessBeingRead = true;
        this.slider.set_value(Number(current) / Number(maximum));
        this._brightnessBeingRead = false;
    }
});

function toggleWired(network) {
    const device = network.wired?.device;
    if (!device) return;
    const operation = network.wired.state === AstalNetwork.DeviceState.ACTIVATED ? 'disconnect' : 'connect';
    run(['nmcli', 'device', operation, device.get_iface()]);
}

export const NMWiredToggle = GObject.registerClass(class NMWiredToggle extends QuickMenuToggle {
    constructor(network, closeQuickSettings) {
        super({ title: 'Wired', iconName: 'network-wired-symbolic', menuButtonAccessibleName: 'Open wired connections menu', closeQuickSettings });
        this._network = network;
        this._sectionSignature = null;
        this.menu.setHeader('network-wired-symbolic', 'Wired Connections');
        this._section = new Gtk.Box({ orientation: Gtk.Orientation.VERTICAL });
        this.menu.addMenuItem(this._section);
        this.menu.addMenuItem(popupSeparatorMenuItem());
        this.menu.addSettingsAction('Wired Settings', settingsLauncher('network'));
        this.connect('clicked', () => toggleWired(network));
    }

    sync() {
        const wired = this._network.wired;
        this.visible = Boolean(wired?.device?.get_carrier())
            && wired.state !== AstalNetwork.DeviceState.UNMANAGED
            && wired.state !== AstalNetwork.DeviceState.UNAVAILABLE;
        if (!this.visible) return;
        const connected = wired.state === AstalNetwork.DeviceState.ACTIVATED;
        const activeConnection = wired.device.get_active_connection();
        this.checked = connected;
        this.subtitle = connected ? activeConnection?.get_id() ?? '' : '';
        this.icon_name = wired.icon_name ?? 'network-wired-symbolic';
        this._syncSection(connected, activeConnection);
    }

    _syncSection(connected, activeConnection) {
        const device = this._network.wired.device;
        const profiles = device.get_available_connections() ?? [];
        const signature = JSON.stringify([connected, activeConnection?.get_uuid(), profiles.map((profile) => [profile.get_uuid(), profile.get_id()])]);
        if (signature === this._sectionSignature) return;
        this._sectionSignature = signature;
        clear(this._section);
        if (profiles.length === 0) {
            const connect = new PopupMenuItem('Connect', 'network-wired-symbolic');
            connect.connect('clicked', () => toggleWired(this._network));
            this._section.append(connect);
        }
        for (const profile of profiles) {
            const isActive = connected && activeConnection?.get_uuid() === profile.get_uuid();
            const item = new PopupMenuItem(profile.get_id(), 'network-wired-symbolic');
            item.setOrnamentChecked(isActive);
            item.connect('clicked', () => {
                if (isActive) toggleWired(this._network);
                else run(['nmcli', 'connection', 'up', 'uuid', profile.get_uuid(), 'ifname', device.get_iface()]);
            });
            this._section.append(item);
        }
    }
});

export const NMWirelessToggle = GObject.registerClass(class NMWirelessToggle extends QuickMenuToggle {
    constructor(network, closeQuickSettings) {
        super({ title: 'Wi–Fi', iconName: 'network-wireless-symbolic', menuButtonAccessibleName: 'Open Wi–Fi menu', closeQuickSettings });
        this._network = network;
        this._closeQuickSettings = closeQuickSettings;
        this._sectionSignature = null;
        this.menu.setHeader('network-wireless-symbolic', 'Wi–Fi');
        this._section = new Gtk.Box({ orientation: Gtk.Orientation.VERTICAL });
        this.menu.addMenuItem(this._section);
        this.menu.addMenuItem(popupSeparatorMenuItem());
        this.menu.addSettingsAction('All Networks', settingsLauncher('wifi'));
        this.menu.connect('open-state-changed', (_menu, isOpen) => {
            if (isOpen && network.wifi?.enabled) network.wifi.scan();
        });
        this.connect('clicked', () => {
            if (network.wifi) network.wifi.enabled = !network.wifi.enabled;
        });
    }

    sync() {
        const wifi = this._network.wifi;
        this.visible = Boolean(wifi) && wifi.state !== AstalNetwork.DeviceState.UNMANAGED;
        if (!this.visible) return;
        this.checked = wifi.enabled;
        this.subtitle = wifi.enabled ? wifi.ssid ?? '' : '';
        this.icon_name = wifi.icon_name ?? 'network-wireless-symbolic';
        this._syncSection();
    }

    _distinctAccessPoints() {
        const wifi = this._network.wifi;
        if (!wifi.enabled) return [];
        const accessPoints = [...(wifi.get_access_points() ?? [])];
        accessPoints.sort((first, second) => {
            const connectedFirst = Number(second.ssid === wifi.ssid) - Number(first.ssid === wifi.ssid);
            return connectedFirst || second.strength - first.strength;
        });
        const seenNames = new Set();
        return accessPoints.filter((accessPoint) => {
            if (!accessPoint.ssid || seenNames.has(accessPoint.ssid)) return false;
            seenNames.add(accessPoint.ssid);
            return true;
        }).slice(0, MAXIMUM_VISIBLE_NETWORKS);
    }

    _syncSection() {
        const wifi = this._network.wifi;
        const accessPoints = this._distinctAccessPoints();
        const signature = JSON.stringify([wifi.enabled, wifi.ssid, accessPoints.map((accessPoint) => [accessPoint.ssid, accessPoint.icon_name])]);
        if (signature === this._sectionSignature) return;
        this._sectionSignature = signature;
        clear(this._section);
        if (!wifi.enabled || accessPoints.length === 0) {
            const placeholder = new Gtk.Label({ label: wifi.enabled ? 'No networks found' : 'Wi–Fi is off', xalign: 0, css_classes: ['popup-menu-placeholder'] });
            this._section.append(placeholder);
        }
        for (const accessPoint of accessPoints) {
            const isConnected = accessPoint.ssid === wifi.ssid;
            const item = new PopupMenuItem(accessPoint.ssid, accessPoint.icon_name || 'network-wireless-symbolic');
            item.setOrnamentChecked(isConnected);
            item.connect('clicked', () => {
                if (isConnected) return;
                if (accessPoint.requires_password && (accessPoint.get_connections() ?? []).length === 0) {
                    this._closeQuickSettings();
                    run(['gnome-control-center', 'wifi']);
                    return;
                }
                accessPoint.activate(null, null, (point, result) => {
                    try { point.activate_finish(result); } catch (error) { logError(error); }
                });
            });
            this._section.append(item);
        }
    }
});

function connectedDeviceSubtitle(connectedDevices) {
    if (connectedDevices.length > 1) return `${connectedDevices.length} Connected`;
    return connectedDevices[0]?.alias ?? '';
}

export const BluetoothToggle = GObject.registerClass(class BluetoothToggle extends QuickMenuToggle {
    constructor(bluetooth, closeQuickSettings) {
        super({ title: 'Bluetooth', iconName: 'bluetooth-active-symbolic', menuButtonAccessibleName: 'Open Bluetooth menu', closeQuickSettings });
        this._bluetooth = bluetooth;
        this._sectionSignature = null;
        this.menu.setHeader('bluetooth-active-symbolic', 'Bluetooth');
        this._section = new Gtk.Box({ orientation: Gtk.Orientation.VERTICAL });
        this.menu.addMenuItem(this._section);
        this.menu.addMenuItem(popupSeparatorMenuItem());
        this.menu.addSettingsAction('Bluetooth Settings', settingsLauncher('bluetooth'));
        this.connect('clicked', () => run(['bluetoothctl', 'power', bluetooth.is_powered ? 'off' : 'on']));
    }

    sync() {
        this.visible = this._bluetooth.adapter !== null;
        if (!this.visible) return;
        const pairedDevices = this._bluetooth.is_powered ? this._bluetooth.get_devices().filter((device) => device.paired) : [];
        const connectedDevices = pairedDevices.filter((device) => device.connected);
        this.checked = this._bluetooth.is_powered;
        this.subtitle = connectedDeviceSubtitle(connectedDevices);
        this._syncSection(pairedDevices);
    }

    _syncSection(pairedDevices) {
        const signature = JSON.stringify([this._bluetooth.is_powered, pairedDevices.map((device) => [device.address, device.alias, device.connected, device.connecting])]);
        if (signature === this._sectionSignature) return;
        this._sectionSignature = signature;
        clear(this._section);
        if (pairedDevices.length === 0) {
            const placeholderText = this._bluetooth.is_powered ? 'No available or connected devices' : 'Turn on Bluetooth to connect to devices';
            this._section.append(new Gtk.Label({ label: placeholderText, xalign: 0, wrap: true, css_classes: ['popup-menu-placeholder'] }));
        }
        for (const device of pairedDevices) {
            const item = new PopupMenuItem(device.alias, device.icon || 'bluetooth-active-symbolic', device.connected ? 'Disconnect' : 'Connect');
            item.set_sensitive(!device.connecting);
            item.connect('clicked', () => {
                const finish = (connectedDevice, result) => {
                    try {
                        if (device.connected) connectedDevice.disconnect_device_finish(result);
                        else connectedDevice.connect_device_finish(result);
                    } catch (error) {
                        logError(error);
                    }
                };
                if (device.connected) device.disconnect_device(finish);
                else device.connect_device(finish);
            });
            this._section.append(item);
        }
    }
});

export const PowerProfilesToggle = GObject.registerClass(class PowerProfilesToggle extends QuickMenuToggle {
    constructor(closeQuickSettings) {
        super({ title: 'Power Mode', menuButtonAccessibleName: 'Open power profiles menu', closeQuickSettings });
        this._powerProfiles = AstalPowerProfiles.get_default();
        this._lastSelectedProfile = DEFAULT_SELECTED_POWER_PROFILE;
        this._profileItems = new Map();
        this.menu.setHeader('power-profile-balanced-symbolic', 'Power Mode');
        this._section = new Gtk.Box({ orientation: Gtk.Orientation.VERTICAL });
        this.menu.addMenuItem(this._section);
        this.menu.addMenuItem(popupSeparatorMenuItem());
        this.menu.addSettingsAction('Power Settings', settingsLauncher('power'));
        this.connect('clicked', () => {
            this._powerProfiles.active_profile = this.checked ? BALANCED_POWER_PROFILE : this._lastSelectedProfile;
        });
        this._powerProfiles.connect('notify::profiles', () => this._syncProfiles());
        this._syncProfiles();
    }

    _syncProfiles() {
        clear(this._section);
        this._profileItems.clear();
        const profiles = this._powerProfiles.get_profiles().map(({ profile }) => profile).reverse();
        for (const profile of profiles) {
            if (!POWER_PROFILES[profile]) continue;
            const { name, iconName } = POWER_PROFILES[profile];
            const item = new PopupMenuItem(name, iconName);
            item.connect('clicked', () => (this._powerProfiles.active_profile = profile));
            this._profileItems.set(profile, item);
            this._section.append(item);
        }
        this.menu_enabled = this._profileItems.size > 2;
    }

    sync() {
        this.visible = this._profileItems.size > 0;
        if (!this.visible) return;
        const activeProfile = this._powerProfiles.active_profile;
        for (const [profile, item] of this._profileItems) item.setOrnamentChecked(profile === activeProfile);
        const { name, iconName } = POWER_PROFILES[activeProfile] ?? CUSTOM_POWER_PROFILE;
        this.subtitle = name;
        this.icon_name = iconName;
        this.checked = activeProfile !== BALANCED_POWER_PROFILE;
        if (this.checked) this._lastSelectedProfile = activeProfile;
    }
});

export const NightLightToggle = GObject.registerClass(class NightLightToggle extends QuickToggle {
    constructor() {
        super({ title: 'Night Light', iconName: 'night-light-symbolic' });
        this._settings = new Gio.Settings({ schema_id: 'org.gnome.settings-daemon.plugins.color' });
        this.connect('clicked', () => this._settings.set_boolean('night-light-enabled', !this.checked));
    }

    sync() {
        this.checked = this._settings.get_boolean('night-light-enabled');
    }
});

export const DarkModeToggle = GObject.registerClass(class DarkModeToggle extends QuickToggle {
    constructor() {
        super({ title: 'Dark Style', iconName: 'weather-clear-night-symbolic' });
        this._settings = new Gio.Settings({ schema_id: 'org.gnome.desktop.interface' });
        this.connect('clicked', () => this._settings.set_string('color-scheme', this.checked ? 'default' : 'prefer-dark'));
    }

    sync() {
        this.checked = this._settings.get_string('color-scheme') === 'prefer-dark';
    }
});

function airplaneModeIsOn(rfkillOutput) {
    return rfkillOutput.split('\n').some((state) => state.trim() === 'blocked');
}

export const RfkillToggle = GObject.registerClass(class RfkillToggle extends QuickToggle {
    constructor() {
        super({ title: 'Airplane Mode', iconName: 'airplane-mode-symbolic' });
        this.connect('clicked', () => run(['rfkill', this.checked ? 'unblock' : 'block', 'all']));
    }

    async syncFromCommands() {
        this.checked = airplaneModeIsOn(await output(['rfkill', '--noheadings', '--output', 'SOFT']));
    }
});

export const ReplayBufferToggle = GObject.registerClass(class ReplayBufferToggle extends QuickMenuToggle {
    constructor(closeQuickSettings) {
        super({ title: 'Instant Replay', iconName: INSTANT_REPLAY_ICON, menuButtonAccessibleName: 'Open Instant Replay menu', closeQuickSettings });
        this._state = {};
        this.menu.setHeader(INSTANT_REPLAY_ICON, 'Instant Replay');
        this._soundItems = INSTANT_REPLAY_SOUNDS.map(({ setting, name }) => {
            const item = this.menu.addAction(name, () => askCompositor(`${setting} ${this._state[setting] === ON ? OFF : ON}`));
            return { setting, item };
        });
        this.menu.addMenuItem(popupSeparatorMenuItem());
        this._lengthItems = INSTANT_REPLAY_LENGTHS.map(({ seconds, name }) => {
            const item = this.menu.addAction(name, () => askCompositor(`${INSTANT_REPLAY_LENGTH_SETTING} ${seconds}`));
            return { seconds, item };
        });
        this._stateFile = compositorFile('replay-buffer');
        this._stateMonitor = this._stateFile.monitor_file(Gio.FileMonitorFlags.NONE, null);
        this._stateMonitor.connect('changed', () => this.sync());
        this.connect('clicked', () => askCompositor(`replay ${this.checked ? OFF : ON}`));
    }

    sync() {
        this.visible = this._stateFile.query_exists(null);
        if (!this.visible) return;
        const [, contents] = this._stateFile.load_contents(null);
        this._state = Object.fromEntries(new TextDecoder().decode(contents).split('\n').filter(Boolean).map((line) => line.split(' ')));
        this.checked = this._state.replay === ON;
        for (const { setting, item } of this._soundItems) item.setOrnamentChecked(this._state[setting] === ON);
        const length = INSTANT_REPLAY_LENGTHS.find(({ seconds }) => String(seconds) === this._state[INSTANT_REPLAY_LENGTH_SETTING]);
        for (const { seconds, item } of this._lengthItems) item.setOrnamentChecked(seconds === length?.seconds);
        this.subtitle = length?.subtitle ?? '';
    }
});

export function compactToggle(toggle) {
    const button = new Gtk.Button({ css_classes: ['icon-button'] });
    toggle.bind_property('icon-name', button, 'icon-name', GObject.BindingFlags.SYNC_CREATE);
    toggle.bind_property('visible', button, 'visible', GObject.BindingFlags.SYNC_CREATE);
    toggle.connect('notify::checked', () => {
        if (toggle.checked) button.set_state_flags(Gtk.StateFlags.CHECKED, false);
        else button.unset_state_flags(Gtk.StateFlags.CHECKED);
    });
    button.update_property([Gtk.AccessibleProperty.LABEL], [toggle.title]);
    button.connect('clicked', () => toggle.emit('clicked'));
    return button;
}
