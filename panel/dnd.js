import Astal from 'gi://Astal?version=4.0';
import GioUnix from 'gi://GioUnix?version=2.0';
import Gtk from 'gi://Gtk?version=4.0';
import cairo from 'cairo';

const DRAG_ACTOR_SIZE_PIXELS = 48;
const MINIATURE_ICON_SIZE_PIXELS = 20;
const MINIATURE_GRID_SIDE = 2;
const MINIATURE_ICON_COUNT = MINIATURE_GRID_SIDE * MINIATURE_GRID_SIDE;

export function makeInputTransparent(window) {
    const apply = () => {
        const surface = window.get_surface();
        if (surface !== null) surface.set_input_region(new cairo.Region());
    };
    window.connect('realize', apply);
    window.connect('map', apply);
    apply();
    return apply;
}

function dragActorFor(item) {
    if (item.kind === 'folder') {
        const grid = new Gtk.Grid({
            css_classes: ['app-folder-icon'],
            halign: Gtk.Align.CENTER,
            valign: Gtk.Align.CENTER,
            row_homogeneous: true,
            column_homogeneous: true,
        });
        grid.set_size_request(DRAG_ACTOR_SIZE_PIXELS, DRAG_ACTOR_SIZE_PIXELS);
        (item.apps ?? []).slice(0, MINIATURE_ICON_COUNT).forEach((desktopId, index) => {
            const appInfo = GioUnix.DesktopAppInfo.new(desktopId);
            const image = new Gtk.Image({ gicon: appInfo?.get_icon() ?? null, pixel_size: MINIATURE_ICON_SIZE_PIXELS });
            grid.attach(image, index % MINIATURE_GRID_SIDE, Math.floor(index / MINIATURE_GRID_SIDE), 1, 1);
        });
        return grid;
    }
    const appInfo = GioUnix.DesktopAppInfo.new(item.id);
    return new Gtk.Image({ gicon: appInfo?.get_icon() ?? null, pixel_size: DRAG_ACTOR_SIZE_PIXELS });
}

export function createDragOverlay(application, gdkMonitor) {
    const layer = new Gtk.Fixed({ hexpand: true, vexpand: true, can_target: false });
    const window = new Astal.Window({
        application,
        namespace: 'champ-de-mars-drag-overlay',
        gdkmonitor: gdkMonitor,
        anchor: Astal.WindowAnchor.TOP | Astal.WindowAnchor.BOTTOM | Astal.WindowAnchor.LEFT | Astal.WindowAnchor.RIGHT,
        exclusivity: Astal.Exclusivity.IGNORE,
        layer: Astal.Layer.OVERLAY,
        child: layer,
    });
    makeInputTransparent(window);
    window.present();
    let actor = null;
    return {
        window,
        show(item, localLocation) {
            if (actor === null) {
                actor = dragActorFor(item);
                layer.put(actor, 0, 0);
            }
            const x = Math.round(localLocation.x - DRAG_ACTOR_SIZE_PIXELS / 2);
            const y = Math.round(localLocation.y - DRAG_ACTOR_SIZE_PIXELS / 2);
            layer.move(actor, x, y);
            layer.queue_draw();
        },
        hide() {
            if (actor === null) return;
            layer.remove(actor);
            layer.queue_draw();
            actor = null;
        },
    };
}

export class DragManager {
    constructor({ onSettled, onDragStateChange }) {
        this.monitors = [];
        this.active = null;
        this.onSettled = onSettled;
        this.onDragStateChange = onDragStateChange;
    }

    addMonitor(monitor, { overlay, targets }) {
        this.monitors.push({
            gdkMonitor: monitor,
            getGeometry: () => monitor.get_geometry(),
            overlay,
            targets,
        });
    }

    removeMonitor(monitor) {
        this.monitors = this.monitors.filter((candidate) => candidate.gdkMonitor !== monitor);
    }

    isDragging() {
        return this.active !== null;
    }

    monitorAt(location) {
        return this.monitors.find(({ getGeometry }) => {
            const { x, y, width, height } = getGeometry();
            return location.x >= x && location.x < x + width && location.y >= y && location.y < y + height;
        }) ?? this.active?.monitor ?? null;
    }

    toLocal(globalLocation, monitor) {
        const { x, y } = monitor.getGeometry();
        return { x: globalLocation.x - x, y: globalLocation.y - y };
    }

    start(context, globalLocation, callbacks, sourceMonitor) {
        if (this.active !== null) return false;
        const monitor = this.monitors.find((candidate) => candidate.gdkMonitor === sourceMonitor) ?? this.monitorAt(globalLocation);
        if (monitor === undefined) return false;
        this.active = {
            context,
            callbacks,
            monitor,
            target: null,
            targetMonitor: null,
        };
        printerr(`dnd start ${context.sourceType} ${context.item?.id ?? ''}`);
        this.onDragStateChange?.(true);
        this.update(globalLocation);
        return true;
    }

    update(globalLocation) {
        const active = this.active;
        if (active === null) return;
        const monitor = this.monitorAt(globalLocation);
        if (monitor === null) {
            if (active.target !== null) {
                active.target.dragLeave(active.context);
                active.target = null;
                active.targetMonitor = null;
            }
            active.monitor.overlay.hide();
            return;
        }
        const localLocation = this.toLocal(globalLocation, monitor);
        const target = monitor.targets().find((candidate) => candidate.hitTest(localLocation, active.context)) ?? null;
        if (target !== active.target) {
            active.target?.dragLeave(active.context);
            active.target = target;
            active.targetMonitor = target === null ? null : monitor;
        }
        if (target !== null) target.dragOver(active.context, localLocation);
        if (active.monitor !== monitor) {
            active.monitor.overlay.hide();
            active.monitor = monitor;
        }
        active.monitor.overlay.show(active.context.item, localLocation);
    }

    end(globalLocation) {
        const active = this.active;
        if (active === null) return;
        this.update(globalLocation);
        let accepted = false;
        if (active.target !== null) {
            accepted = active.target.acceptDrop(active.context, this.toLocal(globalLocation, active.targetMonitor));
            active.target.dragLeave(active.context);
        }
        printerr(`dnd end accepted=${accepted} target=${active.target !== null}`);
        this.finish(accepted);
    }

    cancel() {
        const active = this.active;
        if (active === null) return;
        printerr('dnd cancel');
        active.target?.dragLeave(active.context);
        this.finish(false);
    }

    finish(accepted) {
        const active = this.active;
        this.active = null;
        printerr(`dnd finish accepted=${accepted}`);
        for (const monitor of this.monitors) monitor.overlay.hide();
        active.callbacks.onEnd(accepted, active.context);
        this.onDragStateChange?.(false);
        this.onSettled?.();
    }
}
