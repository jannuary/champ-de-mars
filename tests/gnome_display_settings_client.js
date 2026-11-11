const Gio = imports.gi.Gio;
const GLib = imports.gi.GLib;

const SERVICE = 'org.gnome.Mutter.DisplayConfig';
const OBJECT_PATH = '/org/gnome/Mutter/DisplayConfig';
const PERSISTENT_METHOD = 2;
const SAVE_POLL_MICROSECONDS = 200000;
const SAVE_POLL_COUNT = 50;

function call(method, parameters) {
    return Gio.DBus.session.call_sync(
        SERVICE, OBJECT_PATH, SERVICE, method, parameters, null, Gio.DBusCallFlags.NONE, -1, null);
}

function savedArrangement() {
    const path = GLib.build_filenamev([GLib.get_user_config_dir(), 'monitors.xml']);
    if (!GLib.file_test(path, GLib.FileTest.EXISTS)) return '';
    return new TextDecoder().decode(GLib.file_get_contents(path)[1]);
}

const wantedScale = Number(ARGV[0]);
const [serial, monitors, logicalMonitors] = call('GetCurrentState', null).recursiveUnpack();
const currentModeOf = connector => monitors
    .find(([spec]) => spec[0] === connector)[1]
    .find(mode => mode[6]['is-current'])[0];
const arrangement = logicalMonitors.map(([x, y, , transform, isPrimary, specs]) => [
    x, y, wantedScale, transform, isPrimary, specs.map(([connector]) => [connector, currentModeOf(connector), {}]),
]);
call('ApplyMonitorsConfig', new GLib.Variant('(uua(iiduba(ssa{sv}))a{sv})', [serial, PERSISTENT_METHOD, arrangement, {}]));

for (let poll = 0; poll < SAVE_POLL_COUNT; poll++) {
    const saved = savedArrangement();
    const otherArrangementCount = saved.split('<configuration>').length - 2;
    if (saved.includes(`<scale>${wantedScale}</scale><primary>`)) {
        print(`GNOME display settings saved scale ${wantedScale} and kept ${otherArrangementCount} other arrangement`);
        break;
    }
    GLib.usleep(SAVE_POLL_MICROSECONDS);
}
