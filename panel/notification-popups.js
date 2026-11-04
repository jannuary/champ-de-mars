import Astal from 'gi://Astal?version=4.0';
import GLib from 'gi://GLib?version=2.0';
import GObject from 'gi://GObject?version=2.0';
import Graphene from 'gi://Graphene?version=1.0';
import Gtk from 'gi://Gtk?version=4.0';

import { notificationCard } from './quick-settings.js';

const POPUP_WIDTH_PIXELS = 390;
const POPUP_TOP_MARGIN_PIXELS = 40;
const POPUP_SIDE_MARGIN_PIXELS = 8;
const DEFAULT_POPUP_DURATION_MILLISECONDS = 5000;
const POPUP_TRANSITION_MICROSECONDS = 180_000;
const POPUP_INITIAL_SCALE = 0.92;
const CRITICAL_URGENCY = 2;

const ScaledCardContainer = GObject.registerClass({ GTypeName: 'ChampDeMarsScaledCardContainer' }, class ScaledCardContainer extends Gtk.Widget {
    scale = 1;

    vfunc_measure(orientation, forSize) {
        const card = this.get_first_child();
        if (!card) return [0, 0, -1, -1];
        return card.measure(orientation, forSize);
    }

    vfunc_size_allocate(width, height, baseline) {
        const card = this.get_first_child();
        if (!card) return;
        card.allocate(width, height, baseline, null);
    }

    vfunc_snapshot(snapshot) {
        const card = this.get_first_child();
        if (!card) return;
        const offset = new Graphene.Point({ x: this.get_width() * (1 - this.scale), y: 0 });
        snapshot.save();
        snapshot.translate(offset);
        snapshot.scale(this.scale, this.scale);
        this.snapshot_child(card, snapshot);
        snapshot.restore();
    }
});

export function createNotificationPopups(application, monitor, notifications) {
    const container = new ScaledCardContainer();
    container.set_size_request(POPUP_WIDTH_PIXELS, -1);
    const popup = new Astal.Window({
        application,
        namespace: 'champ-de-mars-notification-popup',
        gdkmonitor: monitor,
        anchor: Astal.WindowAnchor.TOP | Astal.WindowAnchor.RIGHT,
        exclusivity: Astal.Exclusivity.IGNORE,
        layer: Astal.Layer.OVERLAY,
        margin_top: POPUP_TOP_MARGIN_PIXELS,
        margin_right: POPUP_SIDE_MARGIN_PIXELS,
        child: container,
    });
    let current = null;
    let card = null;
    let timeout = null;
    let tick = null;
    let progress = 0;
    let closing = false;
    let queue = [];

    function cancelTimeout() {
        if (timeout === null) return;
        GLib.source_remove(timeout);
        timeout = null;
    }

    function update(progressValue) {
        if (!card) return;
        container.scale = POPUP_INITIAL_SCALE + (1 - POPUP_INITIAL_SCALE) * progressValue;
        container.queue_draw();
        card.set_opacity(progressValue);
    }

    function animate(opening) {
        closing = !opening;
        if (tick !== null) container.remove_tick_callback(tick);
        const initial = progress;
        const target = opening ? 1 : 0;
        const duration = POPUP_TRANSITION_MICROSECONDS * Math.abs(target - initial);
        const start = GLib.get_monotonic_time();
        tick = container.add_tick_callback(() => {
            const elapsed = duration === 0 ? 1 : Math.min(1, (GLib.get_monotonic_time() - start) / duration);
            const eased = 1 - Math.pow(1 - elapsed, 3);
            progress = initial + (target - initial) * eased;
            update(progress);
            if (elapsed < 1) return GLib.SOURCE_CONTINUE;
            tick = null;
            if (!opening) {
                popup.set_visible(false);
                card.unparent();
                card = null;
                current = null;
                showNext();
            }
            return GLib.SOURCE_REMOVE;
        });
    }

    function closePopup() {
        cancelTimeout();
        if (current && !closing) animate(false);
    }

    function scheduleTimeout() {
        cancelTimeout();
        if (!current || current.expiry === 0 || current.urgency === CRITICAL_URGENCY) return;
        const duration = current.expiry > 0 ? current.expiry : DEFAULT_POPUP_DURATION_MILLISECONDS;
        timeout = GLib.timeout_add(GLib.PRIORITY_DEFAULT, duration, () => {
            timeout = null;
            closePopup();
            return GLib.SOURCE_REMOVE;
        });
    }

    function showNext() {
        if (current || queue.length === 0) return;
        current = queue.shift();
        card = notificationCard(current, notifications);
        card.set_size_request(POPUP_WIDTH_PIXELS, -1);
        const motion = new Gtk.EventControllerMotion();
        motion.connect('enter', cancelTimeout);
        motion.connect('leave', scheduleTimeout);
        card.add_controller(motion);
        const click = new Gtk.GestureClick();
        click.connect('released', () => {
            if (current?.actions.includes('default')) notifications.invoke(current.id, 'default');
        });
        card.add_controller(click);
        card.set_parent(container);
        progress = 0;
        update(progress);
        popup.present();
        animate(true);
        scheduleTimeout();
    }

    notifications.subscribeToArrivals((notification) => {
        queue = queue.filter((item) => item.id !== notification.id);
        if (current?.id === notification.id) {
            queue.unshift(notification);
            closePopup();
            return;
        }
        queue.push(notification);
        showNext();
    });
    notifications.subscribe(() => {
        queue = queue.filter((item) => notifications.items.some((notification) => notification.id === item.id));
        if (current && !notifications.items.some((notification) => notification.id === current.id)) closePopup();
    });
}
