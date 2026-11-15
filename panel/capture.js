import Astal from 'gi://Astal?version=4.0';
import Gio from 'gi://Gio?version=2.0';
import GioUnix from 'gi://GioUnix?version=2.0';
import GLib from 'gi://GLib?version=2.0';
import Gdk from 'gi://Gdk?version=4.0';
import Gtk from 'gi://Gtk?version=4.0';

const APPLICATION_ID = 'app.champdemars.capture';
const TOOLBAR_NAMESPACE = 'champ-de-mars-capture-chooser';
const RESULT_NAMESPACE = 'champ-de-mars-capture-result';
const TOOLBAR_BOTTOM_MARGIN_PIXELS = 24;
const RESULT_MARGIN_PIXELS = 24;
const RESULT_WIDTH_PIXELS = 216;
const RESULT_HEIGHT_PIXELS = 135;
const RESULT_SHOWN_MILLISECONDS = 6000;
const COPIED_BADGE_SHOWN_MILLISECONDS = 3000;
const FALLBACK_INDICATOR_TOP_MARGIN_PIXELS = 4;
const FALLBACK_INDICATOR_SIDE_MARGIN_PIXELS = 8;
const PANEL_BUS_NAME = 'app.champdemars.panel';
const RECORDING_BUS_NAME = 'app.champdemars.ScreenRecording';
const RECORDING_OBJECT_PATH = '/app/champdemars/ScreenRecording';
const RECORDING_INTERFACE = `<node><interface name="app.champdemars.ScreenRecording"><method name="Stop"/></interface></node>`;
const RECORDER_SIGNAL_INTERRUPT = 2;
const PANEL_DIRECTORY = GLib.path_get_dirname(import.meta.url.replace('file://', ''));
const STYLE_PATH = GLib.build_filenamev([PANEL_DIRECTORY, 'style.css']);
const SETTINGS_PATH = GLib.build_filenamev([GLib.get_user_config_dir(), 'champ-de-mars', 'capture.json']);

const ICON_RENDER_SCALE = 2;
const LIGHT_ICON_COLOR = '#f2f2f2';
const DIMMED_ICON_COLOR = '#a8a8a8';
const DARK_ICON_COLOR = '#1e1e1e';
const WHITE_ICON_COLOR = '#ffffff';
// Drawn on a 16 px grid with a 1.5 px stroke, like the overlay's design.
const ICON_SHAPES = {
    selection: '<rect x="2" y="3" width="12" height="10" rx="1" stroke-dasharray="2.2 2"/>',
    screen: '<rect x="1.5" y="2.5" width="13" height="8.5" rx="1.2"/><path d="M5.5 14h5M8 11v3"/>',
    window: '<rect x="1.5" y="2.5" width="13" height="11" rx="1.5"/><path d="M1.5 6h13"/>',
    pointer: '<path d="M3.5 2.5l8 5.2-3.6 1 2 4.3-1.7.8-2-4.4-2.7 2.3z" fill="currentColor"/>',
    audio: '<path d="M2 6h2.5L8 3v10l-3.5-3H2z" fill="currentColor"/><path d="M10.5 6a3 3 0 0 1 0 4M12.2 4.3a5.4 5.4 0 0 1 0 7.4"/>',
    microphone: '<rect x="6" y="1.5" width="4" height="8" rx="2"/><path d="M3.5 8a4.5 4.5 0 0 0 9 0M8 12.5v2"/>',
    microphoneOff: '<rect x="6" y="1.5" width="4" height="8" rx="2"/><path d="M3.5 8a4.5 4.5 0 0 0 9 0M8 12.5v2M2.5 2.5l11 11"/>',
    saveToDisk: '<path d="M8 2.5v7M5 7l3 3 3-3M3 13h10"/>',
    replay: '<path d="M2.5 8a5.5 5.5 0 1 0 1.7-4"/><path d="M2.5 2.5v3h3M8 5v3.2l2 1.3"/>',
    screenshot: '<path d="M2 5h2.6l1-1.5h4.8L11.4 5H14v7.5H2z"/><circle cx="8" cy="8.7" r="2.2"/>',
    recording: '<rect x="1.5" y="4" width="8.5" height="8" rx="1.5"/><path d="M10 7.2l4.5-2.2v6l-4.5-2.2z"/>',
    close: '<path d="M4 4l8 8M12 4l-8 8"/>',
    check: '<path d="M3.5 8.5l3 3 6-6.5"/>',
};

const MODES = [
    { name: 'selection', label: 'Selection', key: Gdk.KEY_s },
    { name: 'screen', label: 'Screen', key: Gdk.KEY_c },
    { name: 'window', label: 'Window', key: Gdk.KEY_w },
];
const VIDEO_FORMATS = [{ value: 'webm', label: 'WEBM' }, { value: 'mp4', label: 'MP4' }];
const REPLAY_LENGTHS = [{ value: 30, label: '30 s' }, { value: 60, label: '1 min' }, { value: 300, label: '5 min' }];
const DEFAULT_SETTINGS = { mode: 'selection', kind: 'screenshot', pointer: true, saveToDisk: true, videoFormat: 'mp4' };

const application = new Gtk.Application({ application_id: APPLICATION_ID, flags: Gio.ApplicationFlags.NON_UNIQUE });
const settings = loadSettings();
// The replay buffer and its sound belong to the compositor, which says how they stand when the picker opens.
const replay = { on: false, length: 60, audio: true, microphone: false };
const refreshers = [];
let toolbar = null;
let result = null;
let recorder = null;
let recordingPath = null;
let stopRequested = false;
let recordingOwner = null;
let recordingExport = null;
let panelWatcher = null;
let fallbackIndicator = null;

function loadSettings() {
    try {
        const [, contents] = GLib.file_get_contents(SETTINGS_PATH);
        return { ...DEFAULT_SETTINGS, ...JSON.parse(new TextDecoder().decode(contents)) };
    } catch (_error) {
        return { ...DEFAULT_SETTINGS };
    }
}

function saveSettings() {
    try {
        GLib.mkdir_with_parents(GLib.path_get_dirname(SETTINGS_PATH), 0o755);
        GLib.file_set_contents(SETTINGS_PATH, JSON.stringify(settings));
    } catch (error) {
        console.warn(`could not keep the capture settings: ${error.message}`);
    }
}

function tellCompositor(line) {
    print(line);
}

function onOrOff(isOn) {
    return isOn ? 'on' : 'off';
}

function iconTexture(shape, color, size) {
    const pixels = size * ICON_RENDER_SCALE;
    const svg = `<svg xmlns="http://www.w3.org/2000/svg" width="${pixels}" height="${pixels}" viewBox="0 0 16 16" fill="none" color="${color}" stroke="${color}" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round">${ICON_SHAPES[shape]}</svg>`;
    return Gdk.Texture.new_from_bytes(new GLib.Bytes(new TextEncoder().encode(svg)));
}

function icon(shape, color, size) {
    const image = Gtk.Image.new_from_paintable(iconTexture(shape, color, size));
    image.set_pixel_size(size);
    return image;
}

function setActive(widget, isActive) {
    if (isActive) widget.add_css_class('active');
    else widget.remove_css_class('active');
}

function refreshToolbar() {
    for (const refresh of refreshers) refresh();
}

function notify(title, body) {
    const notification = new Gio.Notification();
    notification.set_title(title);
    notification.set_body(body);
    application.send_notification(null, notification);
}

function chooseMode(mode) {
    settings.mode = mode;
    saveSettings();
    tellCompositor(`mode ${mode}`);
    refreshToolbar();
}

function chooseKind(kind) {
    settings.kind = kind;
    saveSettings();
    refreshToolbar();
}

function shoot() {
    tellCompositor(`shoot ${settings.kind}`);
}

function modeButton(mode) {
    const content = new Gtk.Box({ orientation: Gtk.Orientation.VERTICAL, spacing: 5, valign: Gtk.Align.CENTER });
    content.append(icon(mode.name, LIGHT_ICON_COLOR, 20));
    content.append(new Gtk.Label({ label: mode.label }));
    const button = new Gtk.Button({ child: content, css_classes: ['capture-mode'], tooltip_text: mode.label });
    button.connect('clicked', () => chooseMode(mode.name));
    refreshers.push(() => setActive(button, settings.mode === mode.name));
    return button;
}

// Shows how the settings stand; clicking it opens them.
function settingsPreview(revealer) {
    const content = new Gtk.Box({ spacing: 2 });
    [
        () => ['pointer', settings.pointer],
        () => ['audio', replay.audio],
        () => [replay.microphone ? 'microphone' : 'microphoneOff', replay.microphone],
    ].forEach((describe) => {
        const slot = new Gtk.Image({ pixel_size: 16, css_classes: ['capture-preview-icon'], halign: Gtk.Align.CENTER, valign: Gtk.Align.CENTER });
        content.append(slot);
        refreshers.push(() => {
            const [shape, isOn] = describe();
            slot.set_from_paintable(iconTexture(shape, isOn ? LIGHT_ICON_COLOR : DIMMED_ICON_COLOR, 16));
        });
    });
    const button = new Gtk.Button({ child: content, css_classes: ['capture-preview'], tooltip_text: 'Settings', valign: Gtk.Align.CENTER });
    button.connect('clicked', () => {
        revealer.set_reveal_child(!revealer.get_reveal_child());
        setActive(button, revealer.get_reveal_child());
    });
    return button;
}

function shutterButton() {
    const button = new Gtk.Button({ child: new Gtk.Box({ css_classes: ['capture-shutter-disc'] }), css_classes: ['capture-shutter'], valign: Gtk.Align.CENTER });
    button.connect('clicked', shoot);
    refreshers.push(() => {
        const records = settings.kind === 'recording';
        button.set_tooltip_text(records ? 'Start recording' : 'Take screenshot');
        if (records) button.add_css_class('recording');
        else button.remove_css_class('recording');
    });
    return button;
}

function kindToggle() {
    const group = new Gtk.Box({ spacing: 2, css_classes: ['capture-segments', 'capture-kinds'], valign: Gtk.Align.CENTER });
    for (const [kind, label] of [['screenshot', 'Screenshot'], ['recording', 'Screen recording']]) {
        const image = new Gtk.Image({ pixel_size: 16, halign: Gtk.Align.CENTER, valign: Gtk.Align.CENTER });
        const button = new Gtk.Button({ child: image, css_classes: ['capture-segment'], tooltip_text: label });
        button.connect('clicked', () => chooseKind(kind));
        refreshers.push(() => {
            const isChosen = settings.kind === kind;
            image.set_from_paintable(iconTexture(kind, isChosen ? DARK_ICON_COLOR : LIGHT_ICON_COLOR, 16));
            setActive(button, isChosen);
        });
        group.append(button);
    }
    return group;
}

function optionButton(shape, label, isOn, toggle) {
    const content = new Gtk.Box({ spacing: 6 });
    content.append(icon(shape, WHITE_ICON_COLOR, 14));
    content.append(new Gtk.Label({ label }));
    const button = new Gtk.Button({ child: content, css_classes: ['capture-option'] });
    button.connect('clicked', () => {
        toggle(!isOn());
        refreshToolbar();
    });
    refreshers.push(() => setActive(button, isOn()));
    return button;
}

function segmentedRow(label, choices, chosen, choose) {
    const row = new Gtk.CenterBox({ css_classes: ['capture-row'] });
    row.set_start_widget(new Gtk.Label({ label, css_classes: ['capture-row-label'] }));
    const group = new Gtk.Box({ spacing: 2, css_classes: ['capture-segments'] });
    for (const choice of choices) {
        const button = new Gtk.Button({ label: choice.label, css_classes: ['capture-segment', 'capture-text-segment'] });
        button.connect('clicked', () => {
            choose(choice.value);
            refreshToolbar();
        });
        refreshers.push(() => setActive(button, chosen() === choice.value));
        group.append(button);
    }
    row.set_end_widget(group);
    return row;
}

function expandedSettings() {
    const options = new Gtk.Grid({ column_spacing: 6, row_spacing: 6, column_homogeneous: true });
    options.attach(optionButton('pointer', 'Show Pointer', () => settings.pointer, (isOn) => {
        settings.pointer = isOn;
        saveSettings();
        tellCompositor(`pointer ${onOrOff(isOn)}`);
    }), 0, 0, 1, 1);
    options.attach(optionButton('audio', 'Audio Output', () => replay.audio, (isOn) => {
        replay.audio = isOn;
        tellCompositor(`audio ${onOrOff(isOn)}`);
    }), 1, 0, 1, 1);
    options.attach(optionButton('microphoneOff', 'Microphone', () => replay.microphone, (isOn) => {
        replay.microphone = isOn;
        tellCompositor(`microphone ${onOrOff(isOn)}`);
    }), 0, 1, 1, 1);
    options.attach(optionButton('saveToDisk', 'Save to Disk', () => settings.saveToDisk, (isOn) => {
        settings.saveToDisk = isOn;
        saveSettings();
        tellCompositor(`save ${onOrOff(isOn)}`);
    }), 1, 1, 1, 1);
    options.attach(optionButton('replay', 'Replay Buffer', () => replay.on, (isOn) => {
        replay.on = isOn;
        tellCompositor(`replay ${onOrOff(isOn)}`);
    }), 0, 2, 2, 1);

    const content = new Gtk.Box({ orientation: Gtk.Orientation.VERTICAL, spacing: 6, css_classes: ['capture-expanded'] });
    content.append(options);
    content.append(segmentedRow('Video Format', VIDEO_FORMATS, () => settings.videoFormat, (format) => {
        settings.videoFormat = format;
        saveSettings();
    }));
    content.append(segmentedRow('Replay Length', REPLAY_LENGTHS, () => replay.length, (seconds) => {
        replay.length = seconds;
        tellCompositor(`replay-length ${seconds}`);
    }));
    return new Gtk.Revealer({ child: content, transition_type: Gtk.RevealerTransitionType.SLIDE_UP, reveal_child: false });
}

function toolbarContent() {
    const modes = new Gtk.Box({ spacing: 4, homogeneous: true });
    for (const mode of MODES) modes.append(modeButton(mode));
    const expanded = expandedSettings();
    const controls = new Gtk.CenterBox({ css_classes: ['capture-controls'] });
    controls.set_start_widget(settingsPreview(expanded));
    controls.set_center_widget(shutterButton());
    controls.set_end_widget(kindToggle());

    const panel = new Gtk.Box({ orientation: Gtk.Orientation.VERTICAL, css_classes: ['capture-toolbar'] });
    panel.append(modes);
    panel.append(expanded);
    panel.append(controls);

    const close = new Gtk.Button({ child: icon('close', WHITE_ICON_COLOR, 10), css_classes: ['capture-close'], halign: Gtk.Align.END, valign: Gtk.Align.START, tooltip_text: 'Close' });
    close.connect('clicked', () => application.quit());
    const overlay = new Gtk.Overlay({ child: panel });
    overlay.add_overlay(close);
    return overlay;
}

function showToolbar() {
    toolbar = new Astal.Window({
        application,
        namespace: TOOLBAR_NAMESPACE,
        anchor: Astal.WindowAnchor.BOTTOM,
        exclusivity: Astal.Exclusivity.IGNORE,
        layer: Astal.Layer.OVERLAY,
        keymode: Astal.Keymode.EXCLUSIVE,
        margin_bottom: TOOLBAR_BOTTOM_MARGIN_PIXELS,
        css_classes: ['capture-window'],
        child: toolbarContent(),
    });
    // Seen before the focused button, so Return takes the capture instead of pressing that button.
    const keyboard = new Gtk.EventControllerKey({ propagation_phase: Gtk.PropagationPhase.CAPTURE });
    keyboard.connect('key-pressed', (_controller, keyval) => {
        const mode = MODES.find((candidate) => candidate.key === keyval);
        if (keyval === Gdk.KEY_Escape) application.quit();
        else if ([Gdk.KEY_Return, Gdk.KEY_KP_Enter, Gdk.KEY_space].includes(keyval)) shoot();
        else if (mode) chooseMode(mode.name);
        else if (keyval === Gdk.KEY_v) chooseKind(settings.kind === 'recording' ? 'screenshot' : 'recording');
        else return false;
        return true;
    });
    toolbar.add_controller(keyboard);
    refreshToolbar();
    toolbar.present();
}

function closeToolbar() {
    if (!toolbar) return;
    toolbar.destroy();
    toolbar = null;
}

function showInFileManager(path) {
    const uri = GLib.filename_to_uri(path, null);
    Gio.DBus.session.call('org.freedesktop.FileManager1', '/org/freedesktop/FileManager1', 'org.freedesktop.FileManager1',
        'ShowItems', new GLib.Variant('(ass)', [[uri], '']), null, Gio.DBusCallFlags.NONE, -1, null, (connection, shown) => {
            try {
                connection.call_finish(shown);
            } catch (_error) {
                Gio.AppInfo.launch_default_for_uri(GLib.filename_to_uri(GLib.path_get_dirname(path), null), null);
            }
        });
}

function closeResult(path, isOnlyCopied) {
    if (!result) return;
    result.destroy();
    result = null;
    if (isOnlyCopied) GLib.unlink(path);
    application.release();
    application.quit();
}

// The screenshot as a thumbnail in the corner, which opens it; it leaves by itself.
function showResult(path, isOnlyCopied) {
    closeToolbar();
    application.hold();
    const picture = Gtk.Picture.new_for_filename(path);
    picture.set_content_fit(Gtk.ContentFit.COVER);
    picture.set_can_shrink(true);
    const thumbnail = new Gtk.Button({ child: picture, css_classes: ['capture-result-thumbnail'], tooltip_text: 'Open' });
    thumbnail.connect('clicked', () => {
        if (!isOnlyCopied) Gio.AppInfo.launch_default_for_uri(GLib.filename_to_uri(path, null), null);
        closeResult(path, isOnlyCopied);
    });

    const badgeContent = new Gtk.Box({ spacing: 5 });
    badgeContent.append(icon('check', WHITE_ICON_COLOR, 12));
    badgeContent.append(new Gtk.Label({ label: 'Copied to Clipboard' }));
    const badge = new Gtk.Revealer({
        child: new Gtk.Box({ css_classes: ['capture-result-badge'], halign: Gtk.Align.CENTER }),
        transition_type: Gtk.RevealerTransitionType.CROSSFADE, reveal_child: true,
        halign: Gtk.Align.CENTER, valign: Gtk.Align.CENTER, can_target: false,
    });
    badge.get_child().append(badgeContent);

    const dismiss = new Gtk.Button({ child: icon('close', WHITE_ICON_COLOR, 10), css_classes: ['capture-result-dismiss'], halign: Gtk.Align.END, valign: Gtk.Align.START, tooltip_text: 'Dismiss' });
    dismiss.connect('clicked', () => closeResult(path, isOnlyCopied));

    // Only the frame gives the thumbnail its size; the picture inside would ask for the screenshot's own.
    const frame = new Gtk.Box();
    frame.set_size_request(RESULT_WIDTH_PIXELS, RESULT_HEIGHT_PIXELS);
    const content = new Gtk.Overlay({ child: frame, css_classes: ['capture-result'], overflow: Gtk.Overflow.HIDDEN });
    content.add_overlay(thumbnail);
    content.add_overlay(badge);
    content.add_overlay(dismiss);
    if (!isOnlyCopied) {
        const openFolder = new Gtk.Button({ label: 'Open Folder', css_classes: ['capture-result-action'], halign: Gtk.Align.END, valign: Gtk.Align.END });
        openFolder.connect('clicked', () => {
            showInFileManager(path);
            closeResult(path, isOnlyCopied);
        });
        content.add_overlay(openFolder);
    }

    result = new Astal.Window({
        application,
        namespace: RESULT_NAMESPACE,
        anchor: Astal.WindowAnchor.BOTTOM | Astal.WindowAnchor.RIGHT,
        exclusivity: Astal.Exclusivity.IGNORE,
        layer: Astal.Layer.OVERLAY,
        margin_bottom: RESULT_MARGIN_PIXELS,
        margin_right: RESULT_MARGIN_PIXELS,
        css_classes: ['capture-window'],
        child: content,
    });
    result.present();
    GLib.timeout_add(GLib.PRIORITY_DEFAULT, COPIED_BADGE_SHOWN_MILLISECONDS, () => {
        badge.set_reveal_child(false);
        return GLib.SOURCE_REMOVE;
    });
    GLib.timeout_add(GLib.PRIORITY_DEFAULT, RESULT_SHOWN_MILLISECONDS, () => {
        closeResult(path, isOnlyCopied);
        return GLib.SOURCE_REMOVE;
    });
}

function stopRecording() {
    if (!recorder || stopRequested) return;
    stopRequested = true;
    recorder.send_signal(RECORDER_SIGNAL_INTERRUPT);
}

function showFallbackIndicator() {
    if (!recorder || fallbackIndicator) return;
    const stop = new Gtk.Button({ label: '●  Stop recording', css_classes: ['recording-pill'] });
    stop.connect('clicked', () => { stopRecording(); stop.set_sensitive(false); });
    fallbackIndicator = new Astal.Window({
        application,
        namespace: 'champ-de-mars-recording-fallback',
        anchor: Astal.WindowAnchor.TOP | Astal.WindowAnchor.RIGHT,
        exclusivity: Astal.Exclusivity.IGNORE,
        layer: Astal.Layer.OVERLAY,
        margin_top: FALLBACK_INDICATOR_TOP_MARGIN_PIXELS,
        margin_right: FALLBACK_INDICATOR_SIDE_MARGIN_PIXELS,
        child: stop,
    });
    fallbackIndicator.present();
}

function registerRecording() {
    application.hold();
    panelWatcher = Gio.bus_watch_name(Gio.BusType.SESSION, PANEL_BUS_NAME, Gio.BusNameWatcherFlags.NONE,
        () => {
            if (fallbackIndicator) fallbackIndicator.destroy();
            fallbackIndicator = null;
        },
        showFallbackIndicator);
    recordingExport = Gio.DBusExportedObject.wrapJSObject(RECORDING_INTERFACE, { Stop: stopRecording });
    recordingOwner = Gio.bus_own_name(Gio.BusType.SESSION, RECORDING_BUS_NAME, Gio.BusNameOwnerFlags.NONE,
        (connection) => recordingExport.export(connection, RECORDING_OBJECT_PATH),
        null,
        () => {
            if (recorder && !stopRequested) {
                notify('Screen recording stopped', 'The recording indicator is unavailable.');
                stopRecording();
            }
        });
    closeToolbar();
}

function recordingFile() {
    const baseDirectory = GLib.get_user_special_dir(GLib.UserDirectory.DIRECTORY_VIDEOS) ?? GLib.build_filenamev([GLib.get_home_dir(), 'Videos']);
    const directory = GLib.build_filenamev([baseDirectory, 'Screencasts']);
    GLib.mkdir_with_parents(directory, 0o755);
    const timestamp = GLib.DateTime.new_now_local().format('%Y-%m-%d %H-%M-%S');
    const milliseconds = String(Math.floor(GLib.get_real_time() / 1000) % 1000).padStart(3, '0');
    return GLib.build_filenamev([directory, `Screencast ${timestamp}.${milliseconds}.${settings.videoFormat}`]);
}

function startRecording(geometry) {
    const [alreadyRecording] = Gio.DBus.session.call_sync('org.freedesktop.DBus', '/org/freedesktop/DBus',
        'org.freedesktop.DBus', 'NameHasOwner', new GLib.Variant('(s)', [RECORDING_BUS_NAME]),
        new GLib.VariantType('(b)'), Gio.DBusCallFlags.NONE, -1, null).deep_unpack();
    if (alreadyRecording) {
        notify('Screen recording in progress', 'Stop the current recording before starting another.');
        application.quit();
        return;
    }
    recordingPath = recordingFile();
    const localRecorder = GLib.build_filenamev([GLib.get_home_dir(), '.local', 'bin', 'wf-recorder']);
    const program = GLib.find_program_in_path('wf-recorder') ?? (GLib.file_test(localRecorder, GLib.FileTest.IS_EXECUTABLE) ? localRecorder : null);
    if (!program) {
        notify('Screen recording unavailable', 'Install wf-recorder to record the screen.');
        application.quit();
        return;
    }
    try {
        const recorderScript = GLib.build_filenamev([PANEL_DIRECTORY, 'record-screen.sh']);
        recorder = Gio.Subprocess.new([recorderScript, geometry, recordingPath, program, onOrOff(replay.audio), onOrOff(replay.microphone)],
            Gio.SubprocessFlags.STDOUT_SILENCE | Gio.SubprocessFlags.STDERR_SILENCE);
    } catch (error) {
        notify('Screen recording failed', error.message);
        application.quit();
        return;
    }
    recorder.wait_async(null, (process, waited) => {
        try {
            process.wait_finish(waited);
            if (process.get_successful() && stopRequested) notify('Screen recording saved', recordingPath);
            else notify('Screen recording stopped', 'The recording could not be completed.');
        } catch (error) {
            notify('Screen recording failed', error.message);
        }
        recorder = null;
        if (recordingOwner !== null) Gio.bus_unown_name(recordingOwner);
        if (panelWatcher !== null) Gio.bus_unwatch_name(panelWatcher);
        if (fallbackIndicator) fallbackIndicator.destroy();
        application.release();
        application.quit();
    });
    registerRecording();
}

function doWhatCompositorSaid(line) {
    const separator = line.indexOf(' ');
    const word = separator < 0 ? line : line.slice(0, separator);
    const rest = separator < 0 ? '' : line.slice(separator + 1);
    if (word === 'replay') replay.on = rest === 'on';
    else if (word === 'replay-length') replay.length = Number(rest);
    else if (word === 'audio') replay.audio = rest === 'on';
    else if (word === 'microphone') replay.microphone = rest === 'on';
    else if (word === 'saved') showResult(rest, false);
    else if (word === 'copied') showResult(rest, true);
    else if (word === 'record') startRecording(rest);
    else if (word === 'failed') application.quit();
    refreshToolbar();
}

function listenToCompositor() {
    const reader = new Gio.DataInputStream({ base_stream: new GioUnix.InputStream({ fd: 0, close_fd: false }) });
    const readNextLine = () => reader.read_line_async(GLib.PRIORITY_DEFAULT, null, (stream, read) => {
        let line = null;
        try {
            [line] = stream.read_line_finish_utf8(read);
        } catch (_error) {
            line = null;
        }
        if (line === null) {
            // The compositor stops talking once the capture is taken; before that, it means it is gone.
            if (toolbar) application.quit();
            return;
        }
        doWhatCompositorSaid(line);
        readNextLine();
    });
    readNextLine();
}

application.connect('activate', () => {
    const provider = new Gtk.CssProvider();
    provider.load_from_path(STYLE_PATH);
    Gtk.StyleContext.add_provider_for_display(Gdk.Display.get_default(), provider, Gtk.STYLE_PROVIDER_PRIORITY_APPLICATION);
    tellCompositor(`mode ${settings.mode}`);
    tellCompositor(`pointer ${onOrOff(settings.pointer)}`);
    tellCompositor(`save ${onOrOff(settings.saveToDisk)}`);
    showToolbar();
    listenToCompositor();
});

application.run([]);
