import Gio from 'gi://Gio?version=2.0';
import GLib from 'gi://GLib?version=2.0';

const NOTIFICATION_SERVICE = 'org.freedesktop.Notifications';
const NOTIFICATION_PATH = '/org/freedesktop/Notifications';
const MAXIMUM_NOTIFICATIONS = 100;
const NOTIFICATION_CLOSED_BY_USER = 2;
const NOTIFICATION_CLOSED_BY_APPLICATION = 3;
const notificationInterface = `<node>
<interface name="org.freedesktop.Notifications">
<method name="GetCapabilities"><arg type="as" direction="out"/></method>
<method name="GetServerInformation"><arg type="s" direction="out"/><arg type="s" direction="out"/><arg type="s" direction="out"/><arg type="s" direction="out"/></method>
<method name="Notify"><arg type="s" direction="in"/><arg type="u" direction="in"/><arg type="s" direction="in"/><arg type="s" direction="in"/><arg type="s" direction="in"/><arg type="as" direction="in"/><arg type="a{sv}" direction="in"/><arg type="i" direction="in"/><arg type="u" direction="out"/></method>
<method name="CloseNotification"><arg type="u" direction="in"/></method>
<signal name="NotificationClosed"><arg type="u"/><arg type="u"/></signal>
<signal name="ActionInvoked"><arg type="u"/><arg type="s"/></signal>
</interface>
</node>`;

export class Notifications {
    constructor() {
        this.items = [];
        this.listeners = new Set();
        this.arrivalListeners = new Set();
        this.nextId = 1;
        this.available = false;
        this.exported = Gio.DBusExportedObject.wrapJSObject(notificationInterface, this);
        this.owner = Gio.bus_own_name(Gio.BusType.SESSION, NOTIFICATION_SERVICE, Gio.BusNameOwnerFlags.NONE,
            (connection) => this.exported.export(connection, NOTIFICATION_PATH),
            () => { this.available = true; this.changed(); },
            () => { this.available = false; this.changed(); });
    }

    subscribe(listener) {
        this.listeners.add(listener);
        listener();
    }

    subscribeToArrivals(listener) {
        this.arrivalListeners.add(listener);
    }

    changed() {
        this.listeners.forEach((listener) => listener());
    }

    GetCapabilities() {
        return ['actions', 'body'];
    }

    GetServerInformation() {
        return ['Champ de Mars', 'Champ de Mars', '1.0', '1.2'];
    }

    Notify(applicationName, replacesId, icon, summary, body, actions, hints, expiry) {
        const existing = this.items.find((item) => item.id === replacesId);
        const id = existing?.id ?? this.nextId++;
        this.items = this.items.filter((item) => item.id !== id);
        const notification = { id, applicationName, icon, summary, body, actions, receivedAt: GLib.DateTime.new_now_local(), expiry, urgency: hints.urgency?.deep_unpack() ?? 1 };
        this.items.unshift(notification);
        this.items = this.items.slice(0, MAXIMUM_NOTIFICATIONS);
        this.changed();
        this.arrivalListeners.forEach((listener) => listener(notification));
        return id;
    }

    CloseNotification(id) {
        this.remove(id, NOTIFICATION_CLOSED_BY_APPLICATION);
    }

    remove(id, reason = NOTIFICATION_CLOSED_BY_USER) {
        if (!this.items.some((item) => item.id === id)) return;
        this.items = this.items.filter((item) => item.id !== id);
        this.exported.emit_signal('NotificationClosed', new GLib.Variant('(uu)', [id, reason]));
        this.changed();
    }

    invoke(id, action) {
        this.exported.emit_signal('ActionInvoked', new GLib.Variant('(us)', [id, action]));
        this.remove(id);
    }
}
