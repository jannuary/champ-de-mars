import Astal from 'gi://Astal?version=4.0';
import Gio from 'gi://Gio?version=2.0';
import GLib from 'gi://GLib?version=2.0';
import Gdk from 'gi://Gdk?version=4.0';
import Gtk from 'gi://Gtk?version=4.0';

const APPLICATION_ID = 'app.champdemars.capture';
const BOTTOM_MARGIN_PIXELS = 48;
const RECORDING_TOP_MARGIN_PIXELS = 40;
const RECORDING_SIDE_MARGIN_PIXELS = 8;
const RECORDER_SIGNAL_INTERRUPT = 2;
const STYLE_PATH = GLib.build_filenamev([GLib.path_get_dirname(import.meta.url.replace('file://', '')), 'style.css']);

const application = new Gtk.Application({ application_id: APPLICATION_ID, flags: Gio.ApplicationFlags.NON_UNIQUE });
let window = null;
let recorder = null;
let recordingPath = null;
let stopRequested = false;

function button(iconName, label, callback) {
    const content = new Gtk.Box({ spacing: 8, halign: Gtk.Align.CENTER });
    content.append(new Gtk.Image({ icon_name: iconName, pixel_size: 18 }));
    content.append(new Gtk.Label({ label }));
    const action = new Gtk.Button({ child: content, css_classes: ['quick-action'] });
    action.connect('clicked', callback);
    return action;
}

function notify(title, body) {
    const notification = new Gio.Notification();
    notification.set_title(title);
    notification.set_body(body);
    application.send_notification(null, notification);
}

function showIndicator() {
    const content = new Gtk.Box({ spacing: 8, css_classes: ['capture-indicator'] });
    const indicator = new Gtk.Label({ label: '●', css_classes: ['capture-recording-dot'] });
    const elapsed = new Gtk.Label({ label: '00:00', css_classes: ['panel-text'] });
    const startedAt = GLib.get_monotonic_time();
    GLib.timeout_add_seconds(GLib.PRIORITY_DEFAULT, 1, () => {
        if (!recorder) return GLib.SOURCE_REMOVE;
        const seconds = Math.floor((GLib.get_monotonic_time() - startedAt) / GLib.USEC_PER_SEC);
        elapsed.set_label(`${String(Math.floor(seconds / 60)).padStart(2, '0')}:${String(seconds % 60).padStart(2, '0')}`);
        return GLib.SOURCE_CONTINUE;
    });
    content.append(indicator);
    content.append(elapsed);
    const stop = button('media-playback-stop-symbolic', 'Stop', () => {
        if (!recorder || stopRequested) return;
        stopRequested = true;
        recorder.send_signal(RECORDER_SIGNAL_INTERRUPT);
        stop.set_sensitive(false);
    });
    content.append(stop);
    const chooser = window;
    window = new Astal.Window({
        application,
        namespace: 'champ-de-mars-recording-indicator',
        anchor: Astal.WindowAnchor.TOP | Astal.WindowAnchor.RIGHT,
        exclusivity: Astal.Exclusivity.IGNORE,
        layer: Astal.Layer.OVERLAY,
        margin_top: RECORDING_TOP_MARGIN_PIXELS,
        margin_right: RECORDING_SIDE_MARGIN_PIXELS,
        child: content,
    });
    window.present();
    chooser.destroy();
}

function recordingFile() {
    const baseDirectory = GLib.get_user_special_dir(GLib.UserDirectory.DIRECTORY_VIDEOS) ?? GLib.build_filenamev([GLib.get_home_dir(), 'Videos']);
    const directory = GLib.build_filenamev([baseDirectory, 'Screencasts']);
    GLib.mkdir_with_parents(directory, 0o755);
    const timestamp = GLib.DateTime.new_now_local().format('%Y-%m-%d %H-%M-%S');
    const milliseconds = String(Math.floor(GLib.get_real_time() / 1000) % 1000).padStart(3, '0');
    return GLib.build_filenamev([directory, `Screencast ${timestamp}.${milliseconds}.mp4`]);
}

function startRecording(geometry) {
    recordingPath = recordingFile();
    const localRecorder = GLib.build_filenamev([GLib.get_home_dir(), '.local', 'bin', 'wf-recorder']);
    const program = GLib.find_program_in_path('wf-recorder') ?? (GLib.file_test(localRecorder, GLib.FileTest.IS_EXECUTABLE) ? localRecorder : null);
    if (!program) {
        notify('Screen recording unavailable', 'Install wf-recorder to record the screen.');
        application.quit();
        return;
    }
    try {
        const recorderScript = GLib.build_filenamev([GLib.path_get_dirname(import.meta.url.replace('file://', '')), 'record-screen.sh']);
        recorder = Gio.Subprocess.new([recorderScript, geometry, recordingPath, program], Gio.SubprocessFlags.STDOUT_SILENCE | Gio.SubprocessFlags.STDERR_SILENCE);
    } catch (error) {
        notify('Screen recording failed', error.message);
        application.quit();
        return;
    }
    recorder.wait_async(null, (process, result) => {
        try {
            process.wait_finish(result);
            if (process.get_successful() && stopRequested) notify('Screen recording saved', recordingPath);
            else notify('Screen recording stopped', 'The recording could not be completed.');
        } catch (error) {
            notify('Screen recording failed', error.message);
        }
        recorder = null;
        application.quit();
    });
    showIndicator();
}

function chooseRecordingRegion() {
    window.set_visible(false);
    let selector;
    try {
        selector = Gio.Subprocess.new(['slurp'], Gio.SubprocessFlags.STDOUT_PIPE | Gio.SubprocessFlags.STDERR_SILENCE);
    } catch (error) {
        notify('Screen recording unavailable', error.message);
        application.quit();
        return;
    }
    selector.communicate_utf8_async(null, null, (process, result) => {
        try {
            const [, output] = process.communicate_utf8_finish(result);
            const geometry = output.trim();
            if (process.get_successful() && geometry) startRecording(geometry);
            else application.quit();
        } catch (error) {
            notify('Screen recording failed', error.message);
            application.quit();
        }
    });
}

application.connect('activate', () => {
    const provider = new Gtk.CssProvider();
    provider.load_from_path(STYLE_PATH);
    Gtk.StyleContext.add_provider_for_display(Gdk.Display.get_default(), provider, Gtk.STYLE_PROVIDER_PRIORITY_APPLICATION);
    const content = new Gtk.Box({ spacing: 10, css_classes: ['capture-chooser'] });
    content.append(button('camera-photo-symbolic', 'Screenshot', () => {
        print('screenshot');
        application.quit();
    }));
    content.append(button('camera-video-symbolic', 'Record', chooseRecordingRegion));
    content.append(button('window-close-symbolic', 'Cancel', () => application.quit()));
    window = new Astal.Window({
        application,
        namespace: 'champ-de-mars-capture-chooser',
        anchor: Astal.WindowAnchor.BOTTOM,
        exclusivity: Astal.Exclusivity.IGNORE,
        layer: Astal.Layer.OVERLAY,
        keymode: Astal.Keymode.EXCLUSIVE,
        margin_bottom: BOTTOM_MARGIN_PIXELS,
        child: content,
    });
    const keyboard = new Gtk.EventControllerKey();
    keyboard.connect('key-pressed', (_controller, keyval) => {
        if (keyval !== Gdk.KEY_Escape) return false;
        application.quit();
        return true;
    });
    window.add_controller(keyboard);
    window.present();
});

application.run([]);
