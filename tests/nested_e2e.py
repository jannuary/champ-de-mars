#!/usr/bin/env python3
import json
import os
import re
import shutil
import signal
import site
import subprocess
import sys
import tempfile
import time
from pathlib import Path

sys.dont_write_bytecode = True

from PIL import Image, ImageChops

from session_e2e import BACKGROUND_PIXEL, write_wallpaper_wider_than_display
from wayland_wire import (
    PRIVILEGED_INTERFACES,
    IdleNotificationClient,
    InputMethodClient,
    WaylandConnection,
    WireWindowClient,
    copy_with_data_control,
    globals_of_a_sandboxed_client,
    paste_with_data_control,
    try_to_unlock_with_a_refused_lock,
)

REPOSITORY_ROOT = Path(__file__).resolve().parent.parent
COMPOSITOR_BINARY = REPOSITORY_ROOT / "target" / "release" / "champ-de-mars"
ARTIFACTS_DIRECTORY = REPOSITORY_ROOT / "target" / "nested-e2e"
PRIVATE_WORK_DIRECTORY_VARIABLE = "CHAMP_DE_MARS_E2E_WORK_DIRECTORY"
HOST_WAYLAND_DISPLAY = "champ-de-mars-e2e-host"
EDITOR_COMMAND = "gnome-text-editor --standalone"
NEVER_SHOW_WELCOME_DIALOG_VERSION = "999"
PRIVATE_RUNTIME_DIRECTORY_MODE = 0o700
MONITOR_COUNT = 2
HOST_WIDTH = 1600
HOST_HEIGHT = 800
MONITOR_WIDTH = HOST_WIDTH // MONITOR_COUNT
LEFT_MONITOR = (0, 0, MONITOR_WIDTH, HOST_HEIGHT)
RIGHT_MONITOR = (MONITOR_WIDTH, 0, HOST_WIDTH, HOST_HEIGHT)
LEFT_MONITOR_CENTER = (MONITOR_WIDTH // 2, HOST_HEIGHT // 2)
RIGHT_MONITOR_CENTER = (MONITOR_WIDTH + MONITOR_WIDTH // 2, HOST_HEIGHT // 2)
PANEL_BAR_HEIGHT_PIXELS = 32
RIGHT_MONITOR_BELOW_PANEL_BAR = (MONITOR_WIDTH, PANEL_BAR_HEIGHT_PIXELS, HOST_WIDTH, HOST_HEIGHT)
RIGHT_MONITOR_WALLPAPER_ABOVE_THE_EDITOR = (MONITOR_WIDTH + MONITOR_WIDTH // 2, 60)
RIGHT_MONITOR_LEFT_HALF = (MONITOR_WIDTH, 0, MONITOR_WIDTH + MONITOR_WIDTH // 2, HOST_HEIGHT)
RIGHT_MONITOR_RIGHT_HALF = (MONITOR_WIDTH + MONITOR_WIDTH // 2, 0, HOST_WIDTH, HOST_HEIGHT)
EMPTY_HEADER_BAR_SPOT_OF_TILED_CALCULATOR = (MONITOR_WIDTH + 120, 30)
RIGHT_EDGE_OF_RIGHT_MONITOR = (HOST_WIDTH - 4, HOST_HEIGHT // 2)
EMPTY_HEADER_BAR_SPOT_OF_MOSAIC_CALCULATOR = (1340, 115)
CENTER_OF_MOSAIC_EDITOR = (1016, 400)
DRAG_STEP_COUNT = 8

WALLPAPER_COLOR_TOLERANCE = 1
WINDOW_BODY_DIFFERENCE_FROM_WALLPAPER = 40
SAME_LENGTH_TOLERANCE_PIXELS = 6
EDITOR_BODY_STRIP_INSET_PIXELS = 20
EDITOR_HEADER_HEIGHT_PIXELS = 46
DIALOG_HEADER_CENTER_OFFSET_PIXELS = 22
DIALOG_BLANK_HEADER_OFFSET_PIXELS = 100
DIALOG_DRAG_DISTANCE_PIXELS = 20
DIALOG_TOP_EDGE_SAMPLE_OFFSET_PIXELS = 3
BLACK_HOLE_MAXIMUM_CHANNEL = 40
SAME_ROW_TOLERANCE_PIXELS = 2
DIALOG_BODY_SAMPLE_RADIUS_PIXELS = 60
DIALOG_RESIZE_DISTANCE_PIXELS = 40
SELECTION_COLOR_TOLERANCE = 3
SCREENSHOT_DIMMING_OPACITY = 0.5
LIVE_RESIZE_DISTANCE_PIXELS = 40
CALCULATOR_EQUALS_BUTTON_SAMPLE_INSET = (32, 80)
DIALOG_REACTION_SETTLE_SECONDS = 1.0
DOUBLE_CLICK_PRESS_COUNT = 2
REGION_SCREENSHOT_ON_RIGHT_MONITOR = (MONITOR_WIDTH + 20, 690, MONITOR_WIDTH + 220, 790)
EDITOR_BODY_STRIP_TOP_PIXELS = 480
EDITOR_BODY_STRIP_HEIGHT_PIXELS = 20
FLOATING_DIALOG_MAXIMUM_EDITOR_CHANGE_RATIO = 0.01
CURSOR_CROP_RADIUS = 28
CURSOR_DARK_CHANNEL_MAXIMUM = 40
CURSOR_LIGHT_CHANNEL_MINIMUM = 215
CURSOR_MINIMUM_DARK_PIXELS = 20
CURSOR_MINIMUM_LIGHT_PIXELS = 20
CURSOR_ARTIFACT_SCALE = 4
MODIFIER_DRAG_OFFSET = (150, 60)
MODIFIER_RESIZE_GROWTH = (90, 70)
CLIENT_EDGE_RESIZE_GROWTH = 60
DIVIDER_MOVE = 120
WINDOW_SPACING = 8
CARRIED_DRAG_DISTANCE = 100
DRAGGED_WINDOW_MARGIN = 30
JUST_OUTSIDE_WINDOW_EDGE = 3
EDITOR_MINIMUM_WIDTH_PIXELS = 360
RUBBER_BAND_DRAG_WIDTH_PIXELS = 100
RUBBER_BAND_RESISTANCE = 0.55
SPAWN_SAMPLE_SECONDS = 1.2
CANCELLED_DRAG_DISTANCE_PIXELS = 120
CANCELLED_DRAG_SAMPLE_COUNT = 6
DROP_BOUNCE_SAMPLE_COUNT = 10
DROP_BOUNCE_MINIMUM_OVERSHOOT_PIXELS = 5
SPAWN_SMALLEST_FRACTION_OF_FINAL_WIDTH = 0.5
CLOSING_SAMPLE_SECONDS = 0.6
CLOSING_SHRUNK_WIDTH_TOLERANCE_PIXELS = 20
FILLED_CONTENT_MINIMUM_CHANNEL = 200
FILLED_CONTENT_SAMPLE_INSET_PIXELS = 20
WALLPAPER_SPOT_ON_LEFT_MONITOR = (60, 60)
GRIM_REGION_IN_RIGHT_MONITOR = (1250, 120, 1550, 620)
GRIM_CAPTURE_MAXIMUM_DIFFERENCE_RATIO = 0.01
VISIBLE_COLOR_DIFFERENCE = 9
WALLPAPER_SPOT_BELOW_THE_RIGHT_MOSAIC = (1200, 770)
WALLPAPER_MINIMUM_RATIO = 0.97
WINDOW_MAXIMUM_WALLPAPER_RATIO = 0.05
SAME_WINDOW_ALLOWING_DIMMED_HEADER_MAXIMUM_DIFFERENCE_RATIO = 0.10
SETTLED_ALLOWING_TEXT_CURSOR_BLINK_MAXIMUM_DIFFERENCE_RATIO = 0.001

MEDIA_KEYS_SCHEMA = "org.gnome.settings-daemon.plugins.media-keys"
CUSTOM_SHORTCUT_PATH = "/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/e2e/"
EDITOR_SHORTCUT_PATH = "/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/editor/"
CUSTOM_SHORTCUT_MARKER_NAME = "custom-shortcut-ran"
CLIPBOARD_MANAGER_TEXT = "copied through data control"
IDLE_NOTIFICATION_TIMEOUT_SECONDS = 1.0
IDLE_NOTIFICATION_SETTLE_SECONDS = 4.0
IDLE_RESUME_MOTION_DISTANCE_PIXELS = 10
CLIENT_SIDE_DECORATION_MODE = 1
KEY_ESCAPE = 1
SHORTCUT_INHIBIT_SETTLE_SECONDS = 1.0
POINTER_LOCK_WINDOW_SIZE = 200
POINTER_LOCK_WINDOW_COLOR = (0, 0, 255)
POINTER_LOCK_WINDOW_ARGB = bytes([255, 0, 0, 255])
POINTER_LOCK_TEST_DISTANCE_PIXELS = 40
POINTER_LOCK_RELEASED_TEST_DISTANCE_PIXELS = 20
POINTER_LOCK_DISTANCE_TOLERANCE_PIXELS = 4
POINTER_LOCK_COLOR_TOLERANCE = 8
POINTER_LOCK_HINT_OFFSET_PIXELS = (10, 10)
FULLSCREEN_SCALING_WINDOW_SIZE = 200
FULLSCREEN_SCALING_POINTER_TOLERANCE_PIXELS = 8.0
FULLSCREEN_SCALING_POINTER_MOVE_PIXELS = 40
INPUT_METHOD_TEXT = "héllo"
INPUT_METHOD_POPUP_WIDTH = 120
INPUT_METHOD_POPUP_HEIGHT = 40
INPUT_METHOD_POPUP_COLOR = (255, 0, 0)
INPUT_METHOD_POPUP_ARGB = bytes([0, 0, 255, 255])
INPUT_METHOD_POPUP_MINIMUM_PIXELS = 1000
MEDIA_COMMAND_LOG_NAME = "media-commands.log"
FAKE_MEDIA_COMMANDS_DIRECTORY_NAME = "fake-media-commands"
FAKE_MEDIA_COMMANDS = ("wpctl", "playerctl", "canberra-gtk-play")
KEY_MUTE = 113
KEY_VOLUME_DOWN = 114
KEY_VOLUME_UP = 115
KEY_PLAY_PAUSE = 164
EXPECTED_MEDIA_COMMANDS = {
    KEY_VOLUME_UP: "wpctl set-volume -l 1.0 @DEFAULT_AUDIO_SINK@ 5%+",
    KEY_VOLUME_DOWN: "wpctl set-volume @DEFAULT_AUDIO_SINK@ 5%-",
    KEY_MUTE: "wpctl set-mute @DEFAULT_AUDIO_SINK@ toggle",
    KEY_PLAY_PAUSE: "playerctl play-pause",
}

STEP_TIMEOUT_SECONDS = 20
DBUS_INHIBIT_SETTLE_SECONDS = 2.0
DBUS_IDLE_INHIBITING_APP = """
const Gio = imports.gi.Gio;
const GLib = imports.gi.GLib;
Gio.DBus.session.call_sync(
    'org.freedesktop.ScreenSaver', '/org/freedesktop/ScreenSaver', 'org.freedesktop.ScreenSaver', 'Inhibit',
    new GLib.Variant('(ss)', ['champ-de-mars-e2e', 'checking that idle is held off']),
    null, Gio.DBusCallFlags.NONE, -1, null);
new GLib.MainLoop(null, false).run();
"""
POLL_INTERVAL_SECONDS = 0.2
NO_WORKSPACE_CHANGE_SETTLE_SECONDS = 1.0
KEY_EVENT_GAP_SECONDS = 0.05
POINTER_MOTIONS_UNTIL_HOST_APPLIES_BOTH_AXES = 2
CAPTURE_KIND_SCREENSHOT = "screenshot"
CAPTURE_KIND_RECORDING = "recording"
CAPTURE_SETTINGS_BELOW_HOME = ".config/champ-de-mars/capture.json"
CAPTURE_CONTROLS_MARKER_HORIZONTAL_OFFSET = -120
CAPTURE_CONTROLS_MARKER_BOTTOM_OFFSET = 100
RECORDING_INDICATOR_TOP = 12
RECORDING_INDICATOR_MINIMUM_RED = 200
RECORDING_INDICATOR_MINIMUM_GREEN = 150
RECORDING_INDICATOR_MAXIMUM_BLUE = 100
RECORDING_SAMPLE_SECONDS = 2

KEY_RETURN = 28
KEY_LEFT_CTRL = 29
KEY_LEFT = 105
KEY_UP = 103
KEY_DOWN = 108
CLUTTER_PRIMARY_BUTTON = 1
CLUTTER_SECONDARY_BUTTON = 3
KEY_LEFT_SHIFT = 42
KEY_LEFT_ALT = 56
KEY_TAB = 15
KEY_SPACE = 57
KEY_O = 24
KEY_S = 31
KEY_ESCAPE = 1
KEY_Q = 16
KEY_E = 18
KEY_PAGE_UP = 104
KEY_RIGHT = 106
KEY_PAGE_DOWN = 109
KEY_L = 38
KEY_X = 45
KEY_1 = 2
KEY_A = 30
KEY_C = 46
KEY_LEFT_META = 125
TEXT_TYPED_AFTER_SUPER_CHORD = "12"
SUPER_HOLD_SECONDS = 0.5
PASSWORD_FILE_VARIABLE = "CHAMP_DE_MARS_E2E_PASSWORD_FILE"
LOCKER_PROGRAM = "swaylock"
HIDDEN_DESKTOP_MAXIMUM_CHANNEL = 8
HIDDEN_DESKTOP_MINIMUM_RATIO = 0.98
LOCK_HOLD_CHECK_SECONDS = 1.5
FAILED_PASSWORD_SETTLE_SECONDS = 5.0
IDLE_DELAY_FOR_TEST_SECONDS = 2
NEVER_IDLE_SECONDS = 0
LOCK_DELAY_FOR_TEST_SECONDS = 2
WRONG_PASSWORD = "definitely-not-the-password"
US_UNSHIFTED_KEYS = {
    **{character: 2 + offset for offset, character in enumerate("1234567890-=")},
    **{character: 16 + offset for offset, character in enumerate("qwertyuiop[]")},
    **{character: 30 + offset for offset, character in enumerate("asdfghjkl;'`")},
    "\\": 43,
    **{character: 44 + offset for offset, character in enumerate("zxcvbnm,./")},
    " ": 57,
}
US_SHIFTED_CHARACTERS = dict(zip('!@#$%^&*()_+{}:"~|<>?', "1234567890-=[];'`\\,./"))


def call_shell(object_path: str, method: str, *arguments: str) -> str:
    completed = subprocess.run(
        ["gdbus", "call", "--session", "--dest", "org.gnome.Shell", "--object-path", object_path, "--method", method, *arguments],
        capture_output=True,
        text=True,
    )
    if completed.returncode != 0 or not completed.stdout.startswith("(true"):
        raise RuntimeError(f"{method} failed: {completed.stdout}{completed.stderr}")
    return completed.stdout


def shell_eval(javascript: str) -> str:
    return call_shell("/org/gnome/Shell", "org.gnome.Shell.Eval", javascript)


def wait_for_host_shell() -> None:
    deadline = time.monotonic() + STEP_TIMEOUT_SECONDS
    while True:
        try:
            # Hiding the overview during the startup animation stops it from finishing,
            # which leaves the shell's invisible input-blocking cover over the whole stage.
            if shell_eval("!Main.layoutManager._startingUp").endswith("'true')\n"):
                shell_eval("Main.overview.hide()")
                break
            if time.monotonic() > deadline:
                raise RuntimeError("the host shell never finished starting up")
            time.sleep(POLL_INTERVAL_SECONDS)
        except RuntimeError:
            if time.monotonic() > deadline:
                raise
            time.sleep(POLL_INTERVAL_SECONDS)
    shell_eval(
        """
        const seat = global.stage.context.get_backend().get_default_seat();
        globalThis.e2eClutter = imports.gi.Clutter;
        globalThis.e2eKeyboard = seat.create_virtual_device(e2eClutter.InputDeviceType.KEYBOARD_DEVICE);
        globalThis.e2ePointer = seat.create_virtual_device(e2eClutter.InputDeviceType.POINTER_DEVICE);
        """
    )


def send_key(key_code: int, state: str) -> None:
    shell_eval(f"e2eKeyboard.notify_key(e2eClutter.CURRENT_TIME, {key_code}, e2eClutter.KeyState.{state})")
    time.sleep(KEY_EVENT_GAP_SECONDS)


def press_keys(*key_codes: int) -> None:
    for key_code in key_codes:
        send_key(key_code, "PRESSED")
    for key_code in reversed(key_codes):
        send_key(key_code, "RELEASED")


def type_text(text: str) -> None:
    for character in text:
        unshifted = US_SHIFTED_CHARACTERS.get(character, character.lower())
        needs_shift = character in US_SHIFTED_CHARACTERS or character.isupper()
        keys = [KEY_LEFT_SHIFT, US_UNSHIFTED_KEYS[unshifted]] if needs_shift else [US_UNSHIFTED_KEYS[unshifted]]
        press_keys(*keys)


def scroll_with_alt_held(direction: str) -> None:
    send_key(KEY_LEFT_ALT, "PRESSED")
    shell_eval(
        f"""
        e2ePointer.notify_discrete_scroll(
            e2eClutter.CURRENT_TIME, e2eClutter.ScrollDirection.{direction}, e2eClutter.ScrollSource.WHEEL);
        """
    )
    time.sleep(KEY_EVENT_GAP_SECONDS)
    send_key(KEY_LEFT_ALT, "RELEASED")


def move_pointer(position: tuple[int, int]) -> None:
    x, y = position
    for _ in range(POINTER_MOTIONS_UNTIL_HOST_APPLIES_BOTH_AXES):
        shell_eval(f"e2ePointer.notify_absolute_motion(e2eClutter.CURRENT_TIME, {x}, {y})")
        time.sleep(KEY_EVENT_GAP_SECONDS)


def send_pointer_button(state: str, button: int = CLUTTER_PRIMARY_BUTTON) -> None:
    shell_eval(f"e2ePointer.notify_button(e2eClutter.CURRENT_TIME, {button}, e2eClutter.ButtonState.{state})")
    time.sleep(KEY_EVENT_GAP_SECONDS)


def move_pointer_in_steps(start: tuple[int, int], end: tuple[int, int]) -> None:
    for step in range(1, DRAG_STEP_COUNT + 1):
        x = start[0] + (end[0] - start[0]) * step // DRAG_STEP_COUNT
        y = start[1] + (end[1] - start[1]) * step // DRAG_STEP_COUNT
        shell_eval(f"e2ePointer.notify_absolute_motion(e2eClutter.CURRENT_TIME, {x}, {y})")
        time.sleep(KEY_EVENT_GAP_SECONDS)


def scroll(direction: str) -> None:
    shell_eval(
        f"""
        e2ePointer.notify_discrete_scroll(
            e2eClutter.CURRENT_TIME, e2eClutter.ScrollDirection.{direction}, e2eClutter.ScrollSource.WHEEL);
        """
    )
    time.sleep(KEY_EVENT_GAP_SECONDS)


def drag_pointer(start: tuple[int, int], end: tuple[int, int]) -> None:
    move_pointer(start)
    send_pointer_button("PRESSED")
    move_pointer_in_steps(start, end)
    send_pointer_button("RELEASED")


def capture_screen(work_directory: Path) -> Image.Image:
    screenshot_path = work_directory / "screen.png"
    call_shell(
        "/org/gnome/Shell/Screenshot",
        "org.gnome.Shell.Screenshot.Screenshot",
        "false",
        "false",
        str(screenshot_path),
    )
    with Image.open(screenshot_path) as screenshot:
        return screenshot.convert("RGB")


def wallpaper_ratio(screen: Image.Image, monitor: tuple[int, int, int, int]) -> float:
    pixels = screen.crop(monitor).get_flattened_data()
    wallpaper_pixel_count = sum(
        1
        for pixel in pixels
        if all(abs(pixel[channel] - BACKGROUND_PIXEL[channel]) <= WALLPAPER_COLOR_TOLERANCE for channel in range(3))
    )
    return wallpaper_pixel_count / len(pixels)


def shows_wallpaper(screen: Image.Image, monitor: tuple[int, int, int, int]) -> bool:
    return wallpaper_ratio(screen, monitor) >= WALLPAPER_MINIMUM_RATIO


def shows_window(screen: Image.Image, monitor: tuple[int, int, int, int]) -> bool:
    return wallpaper_ratio(screen, monitor) < WALLPAPER_MINIMUM_RATIO


def window_bounds(screen: Image.Image, monitor: tuple[int, int, int, int]) -> tuple[int, int, int, int] | None:
    wallpaper = Image.new("RGB", (monitor[2] - monitor[0], monitor[3] - monitor[1]), tuple(BACKGROUND_PIXEL))
    difference = ImageChops.difference(screen.crop(monitor), wallpaper).convert("L")
    bounds = difference.point(lambda value: 255 if value > WINDOW_BODY_DIFFERENCE_FROM_WALLPAPER else 0).getbbox()
    if bounds is None:
        return None
    return (bounds[0] + monitor[0], bounds[1] + monitor[1], bounds[2] + monitor[0], bounds[3] + monitor[1])


def gap_between_windows(screen: Image.Image, monitor: tuple[int, int, int, int], row: int) -> tuple[int, int] | None:
    bounds = window_bounds(screen, monitor)
    wallpaper = tuple(BACKGROUND_PIXEL)
    is_wallpaper = [
        sum(abs(screen.getpixel((x, row))[channel] - wallpaper[channel]) for channel in range(3)) <= WINDOW_BODY_DIFFERENCE_FROM_WALLPAPER
        for x in range(bounds[0], bounds[2])
    ]
    if True not in is_wallpaper:
        return None
    gap_start = is_wallpaper.index(True)
    gap_end = gap_start
    while gap_end < len(is_wallpaper) and is_wallpaper[gap_end]:
        gap_end += 1
    return (bounds[0] + gap_start, bounds[0] + gap_end)


def size_of(bounds: tuple[int, int, int, int]) -> tuple[int, int]:
    return (bounds[2] - bounds[0], bounds[3] - bounds[1])


def center_of(bounds: tuple[int, int, int, int]) -> tuple[int, int]:
    return ((bounds[0] + bounds[2]) // 2, (bounds[1] + bounds[3]) // 2)


def nearly_equal(first: int, second: int) -> bool:
    return abs(first - second) <= SAME_LENGTH_TOLERANCE_PIXELS


def cursor_crop(screen: Image.Image, pointer: tuple[int, int]) -> Image.Image:
    x, y = pointer
    return screen.crop((x - CURSOR_CROP_RADIUS, y - CURSOR_CROP_RADIUS, x + CURSOR_CROP_RADIUS, y + CURSOR_CROP_RADIUS))


def looks_like_theme_cursor(crop: Image.Image) -> bool:
    pixels = crop.get_flattened_data()
    dark_pixel_count = sum(1 for pixel in pixels if max(pixel) <= CURSOR_DARK_CHANNEL_MAXIMUM)
    light_pixel_count = sum(1 for pixel in pixels if min(pixel) >= CURSOR_LIGHT_CHANNEL_MINIMUM)
    return dark_pixel_count >= CURSOR_MINIMUM_DARK_PIXELS and light_pixel_count >= CURSOR_MINIMUM_LIGHT_PIXELS


def save_cursor_artifact(crop: Image.Image, name: str) -> None:
    enlarged = crop.resize((crop.width * CURSOR_ARTIFACT_SCALE, crop.height * CURSOR_ARTIFACT_SCALE), Image.NEAREST)
    enlarged.save(ARTIFACTS_DIRECTORY / f"cursor-{name}.png")


def is_filled_by_window(screen: Image.Image, area: tuple[int, int, int, int]) -> bool:
    return wallpaper_ratio(screen, area) <= WINDOW_MAXIMUM_WALLPAPER_RATIO


def is_black_panel_bar(screen: Image.Image, monitor: tuple[int, int, int, int]) -> bool:
    bar = (monitor[0], monitor[1], monitor[2], monitor[1] + PANEL_BAR_HEIGHT_PIXELS)
    return visible_difference_ratio(screen.crop(bar), Image.new("RGB", (bar[2] - bar[0], bar[3] - bar[1]))) <= WINDOW_MAXIMUM_WALLPAPER_RATIO


def difference_ratio(first: Image.Image, second: Image.Image) -> float:
    difference = ImageChops.difference(first, second).convert("L").point(lambda value: 255 if value else 0)
    different_pixel_count = difference.histogram()[255]
    return different_pixel_count / (first.width * first.height)


class Scenario:
    def __init__(self, work_directory: Path) -> None:
        self.work_directory = work_directory
        self.step_number = 0

    def wait_until(self, description: str, condition) -> Image.Image:
        self.step_number += 1
        screenshot_name = f"{self.step_number:02}-{description.replace(' ', '-').replace('/', '-')}.png"
        deadline = time.monotonic() + STEP_TIMEOUT_SECONDS
        while time.monotonic() < deadline:
            screen = capture_screen(self.work_directory)
            if condition(screen):
                screen.save(ARTIFACTS_DIRECTORY / screenshot_name)
                print(f"ok: {description}", flush=True)
                return screen
            time.sleep(POLL_INTERVAL_SECONDS)
        screen.save(ARTIFACTS_DIRECTORY / "failure.png")
        raise TimeoutError(f"timed out waiting until {description}; see {ARTIFACTS_DIRECTORY}")

    def wait_for_settled(self, description: str, condition) -> Image.Image:
        previous_screens: list[Image.Image] = []

        def is_settled(screen: Image.Image) -> bool:
            settled = (
                bool(previous_screens)
                and condition(screen)
                and difference_ratio(screen, previous_screens[-1]) <= SETTLED_ALLOWING_TEXT_CURSOR_BLINK_MAXIMUM_DIFFERENCE_RATIO
            )
            previous_screens.append(screen)
            return settled

        return self.wait_until(description, is_settled)


def visible_difference_ratio(first: Image.Image, second: Image.Image) -> float:
    difference = ImageChops.difference(first, second).convert("L")
    visible_pixel_count = sum(difference.histogram()[VISIBLE_COLOR_DIFFERENCE:])
    return visible_pixel_count / (first.width * first.height)


def monitor_matches(reference: Image.Image, screen: Image.Image, monitor: tuple[int, int, int, int]) -> bool:
    return difference_ratio(reference.crop(monitor), screen.crop(monitor)) <= SAME_WINDOW_ALLOWING_DIMMED_HEADER_MAXIMUM_DIFFERENCE_RATIO


def wait_for_host_condition(description: str, javascript_condition: str) -> None:
    deadline = time.monotonic() + STEP_TIMEOUT_SECONDS
    while "HOST_CONDITION_MET" not in shell_eval(f"({javascript_condition}) ? 'HOST_CONDITION_MET' : ''"):
        if time.monotonic() > deadline:
            raise TimeoutError(f"the host never reached this state: {description}")
        time.sleep(POLL_INTERVAL_SECONDS)


def fill_host_with_compositor_window() -> None:
    wait_for_host_condition("the compositor window opened", "global.get_window_actors().length > 0")
    shell_eval(
        """
        Main.overview.hide();
        global.get_window_actors().map(actor => actor.meta_window).forEach(window => window.make_fullscreen());
        """
    )
    wait_for_host_condition(
        "the compositor window is fullscreen and has the keyboard",
        """
        !Main.overview.visible && !Main.overview.animationInProgress && Main.modalCount === 0
        && global.stage.get_grab_actor() === null
        && global.display.focus_window !== null && global.display.focus_window.fullscreen
        """,
    )
    shell_eval(
        """
        global.stage.set_key_focus(null);
        global.display.focus_window.activate(global.get_current_time());
        """
    )


def calculator_bounds_in_mosaic(screen: Image.Image) -> tuple[int, int, int, int]:
    return window_bounds(screen, RIGHT_MONITOR_RIGHT_HALF)


def dialog_header_spot(dialog_screen: Image.Image, editor_bounds: tuple[int, int, int, int]) -> tuple[int, int]:
    blank_header_column = (editor_bounds[0] + editor_bounds[2]) // 2 + DIALOG_BLANK_HEADER_OFFSET_PIXELS
    gray_screen = dialog_screen.convert("L")
    rows_below_editor_header = range(editor_bounds[1] + EDITOR_HEADER_HEIGHT_PIXELS, HOST_HEIGHT // 2)
    dialog_top = max(
        rows_below_editor_header,
        key=lambda row: gray_screen.getpixel((blank_header_column, row + 1)) - gray_screen.getpixel((blank_header_column, row)),
    )
    return (blank_header_column, dialog_top + DIALOG_HEADER_CENTER_OFFSET_PIXELS)


def check_file_dialog_floats(scenario: Scenario, editor: Image.Image) -> None:
    editor_bounds = window_bounds(editor, RIGHT_MONITOR)
    editor_body_strip = (
        editor_bounds[0] + EDITOR_BODY_STRIP_INSET_PIXELS,
        editor_bounds[1] + EDITOR_BODY_STRIP_TOP_PIXELS,
        editor_bounds[2] - EDITOR_BODY_STRIP_INSET_PIXELS,
        editor_bounds[1] + EDITOR_BODY_STRIP_TOP_PIXELS + EDITOR_BODY_STRIP_HEIGHT_PIXELS,
    )
    press_keys(KEY_LEFT_CTRL, KEY_O)
    dialog_screen = scenario.wait_for_settled(
        "the file dialog opens over the editor",
        lambda screen: not monitor_matches(editor, screen, RIGHT_MONITOR),
    )
    change_ratio = visible_difference_ratio(dialog_screen.crop(editor_body_strip), editor.crop(editor_body_strip))
    if change_ratio > FLOATING_DIALOG_MAXIMUM_EDITOR_CHANGE_RATIO:
        dialog_screen.save(ARTIFACTS_DIRECTORY / "file-dialog.png")
        raise RuntimeError(f"the file dialog pushed the editor out of its place in the mosaic: strip {editor_body_strip} changed by {change_ratio:.3f}")
    print("ok: the file dialog floats and leaves the editor in the mosaic", flush=True)

    def dialog_still_floats(screen: Image.Image) -> bool:
        return visible_difference_ratio(screen.crop(editor_body_strip), editor.crop(editor_body_strip)) <= FLOATING_DIALOG_MAXIMUM_EDITOR_CHANGE_RATIO

    move_pointer(RIGHT_MONITOR_CENTER)
    send_pointer_button("PRESSED")
    send_pointer_button("RELEASED")
    scenario.wait_for_settled("clicking inside the file dialog keeps it floating", dialog_still_floats)

    dialog_header = dialog_header_spot(dialog_screen, editor_bounds)
    row_inside_dialog_top = dialog_header[1] - DIALOG_HEADER_CENTER_OFFSET_PIXELS + DIALOG_TOP_EDGE_SAMPLE_OFFSET_PIXELS
    for column in range(RIGHT_MONITOR[0], RIGHT_MONITOR[2]):
        if max(dialog_screen.getpixel((column, row_inside_dialog_top))) < BLACK_HOLE_MAXIMUM_CHANNEL:
            raise RuntimeError(f"the file dialog's top edge has a black hole at x={column}")
    print("ok: a window cropped by the monitor edge has no black holes in its corners", flush=True)

    move_pointer(dialog_header)
    for _ in range(DOUBLE_CLICK_PRESS_COUNT):
        send_pointer_button("PRESSED")
        send_pointer_button("RELEASED")
    time.sleep(DIALOG_REACTION_SETTLE_SECONDS)
    scenario.wait_for_settled("double-clicking the file dialog's header keeps it floating", dialog_still_floats)

    dragged_header = (dialog_header[0], dialog_header[1] - DIALOG_DRAG_DISTANCE_PIXELS)
    drag_pointer(dialog_header, dragged_header)
    time.sleep(DIALOG_REACTION_SETTLE_SECONDS)
    dragged_screen = scenario.wait_for_settled("dragging the file dialog by its header keeps it floating", dialog_still_floats)
    moved_header = dialog_header_spot(dragged_screen, editor_bounds)
    if abs(moved_header[1] - dragged_header[1]) > SAME_ROW_TOLERANCE_PIXELS:
        raise RuntimeError(f"the dragged file dialog should have its header at {dragged_header}, not {moved_header}")
    print("ok: the file dialog stays where it was dragged", flush=True)

    x, y = RIGHT_MONITOR_CENTER
    dialog_body = (x - DIALOG_BODY_SAMPLE_RADIUS_PIXELS, y, x + DIALOG_BODY_SAMPLE_RADIUS_PIXELS, y + DIALOG_BODY_SAMPLE_RADIUS_PIXELS)
    move_pointer((editor_bounds[0] + EDITOR_BODY_STRIP_INSET_PIXELS, editor_bounds[1] + EDITOR_BODY_STRIP_TOP_PIXELS))
    send_pointer_button("PRESSED")
    send_pointer_button("RELEASED")
    move_pointer(RIGHT_MONITOR_WALLPAPER_ABOVE_THE_EDITOR)
    time.sleep(DIALOG_REACTION_SETTLE_SECONDS)
    scenario.wait_for_settled(
        "clicking the editor keeps its file dialog on top",
        lambda screen: dialog_still_floats(screen)
        and visible_difference_ratio(screen.crop(dialog_body), dragged_screen.crop(dialog_body)) <= FLOATING_DIALOG_MAXIMUM_EDITOR_CHANGE_RATIO,
    )

    send_key(KEY_LEFT_ALT, "PRESSED")
    move_pointer(RIGHT_MONITOR_CENTER)
    send_pointer_button("PRESSED", CLUTTER_SECONDARY_BUTTON)
    move_pointer_in_steps(RIGHT_MONITOR_CENTER, (x, y - DIALOG_RESIZE_DISTANCE_PIXELS))
    send_pointer_button("RELEASED", CLUTTER_SECONDARY_BUTTON)
    send_key(KEY_LEFT_ALT, "RELEASED")
    time.sleep(DIALOG_REACTION_SETTLE_SECONDS)
    resized_screen = scenario.wait_for_settled("resizing the file dialog keeps it floating", dialog_still_floats)
    if abs(dialog_header_spot(resized_screen, editor_bounds)[1] - moved_header[1]) <= SAME_ROW_TOLERANCE_PIXELS and resized_screen.crop(RIGHT_MONITOR) == dragged_screen.crop(RIGHT_MONITOR):
        raise RuntimeError("Mod+right drag did not resize the file dialog")
    print("ok: Mod+right drag resizes the file dialog", flush=True)

    press_keys(KEY_ESCAPE)
    scenario.wait_for_settled(
        "closing the file dialog gives the editor its place back",
        lambda screen: monitor_matches(editor, screen, RIGHT_MONITOR),
    )


def check_selection_shows_the_screen(scenario: Scenario, region: tuple[int, int, int, int]) -> None:
    deadline = time.monotonic() + STEP_TIMEOUT_SECONDS
    center = center_of(region)
    while True:
        shown = capture_screen(scenario.work_directory).getpixel(center)
        if all(abs(shown[index] - BACKGROUND_PIXEL[index]) <= SELECTION_COLOR_TOLERANCE for index in range(3)):
            print("ok: the selected area shows the screen undimmed", flush=True)
            return
        if time.monotonic() > deadline:
            raise RuntimeError(f"the selected area should show {BACKGROUND_PIXEL}, not {shown}")
        time.sleep(POLL_INTERVAL_SECONDS)


def check_outside_selection_is_dimmed(scenario: Scenario, outside_point: tuple[int, int], moment: str) -> None:
    deadline = time.monotonic() + STEP_TIMEOUT_SECONDS
    expected = tuple(round(wallpaper * (1 - SCREENSHOT_DIMMING_OPACITY)) for wallpaper in BACKGROUND_PIXEL)
    while True:
        shown = capture_screen(scenario.work_directory).getpixel(outside_point)
        if all(abs(shown[index] - expected[index]) <= SELECTION_COLOR_TOLERANCE for index in range(3)):
            print(f"ok: the screen is dimmed outside the selection {moment}", flush=True)
            return
        if time.monotonic() > deadline:
            raise RuntimeError(f"the screen should be dimmed to {expected} {moment}, not {shown}")
        time.sleep(POLL_INTERVAL_SECONDS)


def window_bounds_without_cursor(
    screen: Image.Image, monitor: tuple[int, int, int, int], pointer: tuple[int, int]
) -> tuple[int, int, int, int] | None:
    without_cursor = screen.copy()
    cursor_area = (
        pointer[0] - CURSOR_CROP_RADIUS, pointer[1] - CURSOR_CROP_RADIUS,
        pointer[0] + CURSOR_CROP_RADIUS, pointer[1] + CURSOR_CROP_RADIUS,
    )
    without_cursor.paste(tuple(BACKGROUND_PIXEL), cursor_area)
    return window_bounds(without_cursor, monitor)


def check_resize_reflows_live(scenario: Scenario, dragged_from_the_left: bool) -> None:
    move_pointer(LEFT_MONITOR_CENTER)
    start = window_bounds(capture_screen(scenario.work_directory), RIGHT_MONITOR)
    if start is None:
        raise RuntimeError("no window on the right monitor to resize")
    center_x, center_y = center_of(start)
    resized_dimension = 0 if dragged_from_the_left else 1
    grab_point = (
        (start[0] - JUST_OUTSIDE_WINDOW_EDGE, center_y)
        if dragged_from_the_left
        else (center_x, start[1] - JUST_OUTSIDE_WINDOW_EDGE)
    )
    move_pointer(grab_point)
    send_pointer_button("PRESSED")
    for step in range(1, DRAG_STEP_COUNT + 1):
        distance = LIVE_RESIZE_DISTANCE_PIXELS * step // DRAG_STEP_COUNT
        pointer = (
            (grab_point[0] - distance, grab_point[1])
            if dragged_from_the_left
            else (grab_point[0], grab_point[1] - distance)
        )
        move_pointer(pointer)

        def resized_and_centered(screen: Image.Image) -> bool:
            bounds = window_bounds_without_cursor(screen, RIGHT_MONITOR, pointer)
            return bounds is not None and (
                nearly_equal(size_of(bounds)[resized_dimension], size_of(start)[resized_dimension] + distance)
                and nearly_equal(center_of(bounds)[0], center_x)
                and nearly_equal(center_of(bounds)[1], center_y)
            )

        held = scenario.wait_until(f"resize step {step} keeps the mosaic centered while held", resized_and_centered)
    send_pointer_button("RELEASED")
    released = scenario.wait_for_settled("release keeps the layout shown during resizing", resized_and_centered)
    if any(not nearly_equal(before, after) for before, after in zip(
        window_bounds_without_cursor(held, RIGHT_MONITOR, pointer), window_bounds_without_cursor(released, RIGHT_MONITOR, pointer)
    )):
        raise RuntimeError("the mosaic moved after releasing the resize button")


def check_drag_past_minimum_springs_back(scenario: Scenario) -> None:
    start = window_bounds(capture_screen(scenario.work_directory), RIGHT_MONITOR)
    if start is None:
        raise RuntimeError("no window on the right monitor to resize")
    center_y = center_of(start)[1]
    grab_point = (start[0] - JUST_OUTSIDE_WINDOW_EDGE, center_y)
    target_x = start[2] - RUBBER_BAND_DRAG_WIDTH_PIXELS
    move_pointer(grab_point)
    send_pointer_button("PRESSED")
    move_pointer_in_steps(grab_point, (target_x - JUST_OUTSIDE_WINDOW_EDGE, center_y))
    stretched_screen = capture_screen(scenario.work_directory)
    stretched = window_bounds(stretched_screen, RIGHT_MONITOR)
    distance_past_minimum = EDITOR_MINIMUM_WIDTH_PIXELS - RUBBER_BAND_DRAG_WIDTH_PIXELS
    expected_width = round(EDITOR_MINIMUM_WIDTH_PIXELS / (1 + distance_past_minimum * RUBBER_BAND_RESISTANCE / EDITOR_MINIMUM_WIDTH_PIXELS))
    if stretched is None or not nearly_equal(size_of(stretched)[0], expected_width):
        raise RuntimeError(f"dragging {distance_past_minimum}px past the minimum should show the window {expected_width} wide, not {stretched}")
    print(f"ok: dragging past the minimum width resists, showing the window {expected_width} wide", flush=True)
    filled_sample = (center_of(stretched)[0], stretched[3] - FILLED_CONTENT_SAMPLE_INSET_PIXELS)
    if min(stretched_screen.getpixel(filled_sample)) < FILLED_CONTENT_MINIMUM_CHANNEL:
        raise RuntimeError(f"the stretched window should fill its frame, but {filled_sample} is dark")
    print("ok: the contents stretch to fill the window instead of leaving black bars", flush=True)
    send_pointer_button("RELEASED")
    move_pointer(LEFT_MONITOR_CENTER)
    scenario.wait_for_settled(
        "letting go springs the window back to its minimum width",
        lambda screen: nearly_equal(size_of(window_bounds(screen, RIGHT_MONITOR))[0], EDITOR_MINIMUM_WIDTH_PIXELS),
    )


def check_new_window_grows_out_of_nothing(scenario: Scenario) -> None:
    widths = []
    deadline = time.monotonic() + SPAWN_SAMPLE_SECONDS
    while time.monotonic() < deadline:
        bounds = window_bounds(capture_screen(scenario.work_directory), RIGHT_MONITOR)
        if bounds:
            widths.append(size_of(bounds)[0])
    if not widths:
        raise RuntimeError("the new window never showed up on the right monitor")
    final_width = widths[-1]
    smallest_width = min(widths)
    if smallest_width > final_width * SPAWN_SMALLEST_FRACTION_OF_FINAL_WIDTH:
        raise RuntimeError(f"a new window should start small and grow, but its widths were {widths}")
    print(f"ok: a new window scales out from {smallest_width} px wide to {final_width} px", flush=True)


def check_cancelled_drag_glides_back(scenario: Scenario) -> None:
    start = window_bounds(capture_screen(scenario.work_directory), RIGHT_MONITOR)
    if start is None:
        raise RuntimeError("no window on the right monitor to drag")
    header = (center_of(start)[0], start[1] + EDITOR_HEADER_HEIGHT_PIXELS // 2)
    drop = (header[0] + CANCELLED_DRAG_DISTANCE_PIXELS, header[1])
    drag_pointer(header, drop)
    move_pointer(LEFT_MONITOR_CENTER)
    lefts = []
    for _ in range(CANCELLED_DRAG_SAMPLE_COUNT):
        bounds = window_bounds(capture_screen(scenario.work_directory), RIGHT_MONITOR)
        if bounds:
            lefts.append(bounds[0])
    in_between = [left for left in lefts if start[0] + JUST_OUTSIDE_WINDOW_EDGE < left < start[0] + CANCELLED_DRAG_DISTANCE_PIXELS - JUST_OUTSIDE_WINDOW_EDGE]
    if not in_between:
        raise RuntimeError(f"a cancelled drag should glide back, but the window's left edges were {lefts} from {start[0]}")
    print(f"ok: a drag that lands on nothing glides back through {in_between}", flush=True)
    scenario.wait_for_settled(
        "the window settles back into its mosaic place",
        lambda screen: nearly_equal(window_bounds(screen, RIGHT_MONITOR)[0], start[0]),
    )


def check_closing_window_shrinks_back_into_nothing(scenario: Scenario) -> None:
    start = window_bounds(capture_screen(scenario.work_directory), RIGHT_MONITOR)
    if start is None:
        raise RuntimeError("no window on the right monitor to close")
    press_keys(KEY_LEFT_ALT, KEY_Q)
    widths = []
    deadline = time.monotonic() + CLOSING_SAMPLE_SECONDS
    while time.monotonic() < deadline:
        bounds = window_bounds(capture_screen(scenario.work_directory), RIGHT_MONITOR)
        widths.append(size_of(bounds)[0] if bounds else 0)
    full_width = size_of(start)[0]
    shrinking = [width for width in widths if 0 < width < full_width - CLOSING_SHRUNK_WIDTH_TOLERANCE_PIXELS]
    if not shrinking:
        raise RuntimeError(f"a closing window should shrink back into nothing, but its widths were {widths} from {full_width}")
    print(f"ok: a closing window shrinks from {full_width} px through {shrinking}", flush=True)


def check_keyboard_layout_switch() -> None:
    state_path = Path(os.environ["XDG_RUNTIME_DIR"]) / f"champ-de-mars-{compositor_socket_name()}.keyboard-layout"

    def wait_for_layout(expected: str) -> None:
        deadline = time.monotonic() + STEP_TIMEOUT_SECONDS
        while not state_path.exists() or state_path.read_text() != expected:
            if time.monotonic() > deadline:
                raise RuntimeError(f"the active keyboard layout should become {expected}")
            time.sleep(POLL_INTERVAL_SECONDS)

    press_keys(KEY_LEFT_ALT, KEY_LEFT_SHIFT, KEY_SPACE)
    wait_for_layout("1")
    press_keys(KEY_LEFT_ALT, KEY_LEFT_SHIFT, KEY_SPACE)
    wait_for_layout("0")
    print("ok: Mod+Shift+Space switches the keyboard layout", flush=True)


def read_clipboard_text() -> str:
    return subprocess.run(
        ["wl-paste", "--no-newline", "--type", "text/plain"],
        env=os.environ | {"WAYLAND_DISPLAY": compositor_socket_name()},
        capture_output=True,
        text=True,
        timeout=STEP_TIMEOUT_SECONDS,
    ).stdout


def check_super_tap_and_hold(scenario: Scenario) -> None:
    before = capture_screen(scenario.work_directory)
    send_key(KEY_LEFT_META, "PRESSED")
    time.sleep(SUPER_HOLD_SECONDS)
    send_key(KEY_LEFT_META, "RELEASED")
    scenario.wait_for_settled(
        "holding and releasing Super leaves the overview closed",
        lambda screen: monitor_matches(before, screen, LEFT_MONITOR),
    )
    press_keys(KEY_LEFT_META)
    opened = scenario.wait_for_settled(
        "a quick Super tap still opens the overview",
        lambda screen: not monitor_matches(before, screen, LEFT_MONITOR),
    )
    send_key(KEY_LEFT_META, "PRESSED")
    time.sleep(SUPER_HOLD_SECONDS)
    send_key(KEY_LEFT_META, "RELEASED")
    scenario.wait_for_settled(
        "holding and releasing Super leaves the open overview alone",
        lambda screen: monitor_matches(opened, screen, LEFT_MONITOR),
    )
    press_keys(KEY_ESCAPE)
    scenario.wait_for_settled(
        "Escape returns to the window after the Super checks",
        lambda screen: monitor_matches(before, screen, LEFT_MONITOR),
    )


def check_typing_survives_a_super_chord() -> None:
    for key_code, state in [
        (KEY_LEFT_META, "PRESSED"),
        (KEY_LEFT_SHIFT, "PRESSED"),
        (KEY_LEFT_SHIFT, "RELEASED"),
        (KEY_LEFT_META, "RELEASED"),
    ]:
        send_key(key_code, state)
    type_text(TEXT_TYPED_AFTER_SUPER_CHORD)
    press_keys(KEY_LEFT_CTRL, KEY_A)
    press_keys(KEY_LEFT_CTRL, KEY_C)
    deadline = time.monotonic() + STEP_TIMEOUT_SECONDS
    while read_clipboard_text() != TEXT_TYPED_AFTER_SUPER_CHORD:
        if time.monotonic() > deadline:
            raise RuntimeError("typing after releasing Shift and then Super should still reach the window")
        time.sleep(POLL_INTERVAL_SECONDS)
    print("ok: typing works after Super is held with another modifier", flush=True)


def open_capture_toolbar(scenario: Scenario, kind: str) -> None:
    settings_path = scenario.work_directory / "home" / CAPTURE_SETTINGS_BELOW_HOME
    settings_path.parent.mkdir(parents=True, exist_ok=True)
    settings_path.write_text(json.dumps({"mode": "selection", "kind": kind, "videoFormat": "mp4"}))
    move_pointer(RIGHT_MONITOR_CENTER)
    press_keys(KEY_LEFT_ALT, KEY_LEFT_SHIFT, KEY_S)
    check_outside_selection_is_dimmed(scenario, RIGHT_MONITOR_WALLPAPER_ABOVE_THE_EDITOR, "before choosing a capture mode")
    marker = (RIGHT_MONITOR_CENTER[0] + CAPTURE_CONTROLS_MARKER_HORIZONTAL_OFFSET, HOST_HEIGHT - CAPTURE_CONTROLS_MARKER_BOTTOM_OFFSET)
    def picker_is_visible(screen: Image.Image) -> bool:
        red, green, blue = screen.getpixel(marker)
        return max(red, green, blue) - min(red, green, blue) <= SELECTION_COLOR_TOLERANCE and red < 100
    scenario.wait_until("capture controls appear over the frozen screen", picker_is_visible)


def recording_indicator_position(screen: Image.Image) -> tuple[int, int] | None:
    yellow_pixels = []
    for x in range(MONITOR_WIDTH, HOST_WIDTH):
        red, green, blue = screen.getpixel((x, RECORDING_INDICATOR_TOP))
        if red >= RECORDING_INDICATOR_MINIMUM_RED and green >= RECORDING_INDICATOR_MINIMUM_GREEN and blue <= RECORDING_INDICATOR_MAXIMUM_BLUE:
            yellow_pixels.append(x)
    if not yellow_pixels:
        return None
    return ((yellow_pixels[0] + yellow_pixels[-1]) // 2, RECORDING_INDICATOR_TOP)


def check_region_recording(scenario: Scenario) -> None:
    region = REGION_SCREENSHOT_ON_RIGHT_MONITOR
    recording_directory = scenario.work_directory / "home" / "Videos" / "Screencasts"
    with (ARTIFACTS_DIRECTORY / "panel.log").open("w") as panel_log:
        panel = subprocess.Popen([str(REPOSITORY_ROOT / "panel/run.sh")], env=compositor_environment(), stdout=panel_log, stderr=panel_log)
        try:
            time.sleep(RECORDING_SAMPLE_SECONDS)
            if panel.poll() is not None:
                raise RuntimeError("the panel did not start for the recording indicator check")
            open_capture_toolbar(scenario, CAPTURE_KIND_RECORDING)
            check_outside_selection_is_dimmed(scenario, RIGHT_MONITOR_WALLPAPER_ABOVE_THE_EDITOR, "while choosing a recording region")
            press_keys(KEY_ESCAPE)
            scenario.wait_until(
                "cancelling the recording selection unfreezes the screen",
                lambda screen: all(abs(screen.getpixel(RIGHT_MONITOR_WALLPAPER_ABOVE_THE_EDITOR)[index] - BACKGROUND_PIXEL[index]) <= SELECTION_COLOR_TOLERANCE for index in range(3)),
            )
            open_capture_toolbar(scenario, CAPTURE_KIND_RECORDING)
            check_outside_selection_is_dimmed(scenario, RIGHT_MONITOR_WALLPAPER_ABOVE_THE_EDITOR, "while choosing a recording region again")
            drag_pointer((region[0], region[1]), (region[2], region[3]))
            press_keys(KEY_RETURN)
            screen = scenario.wait_until("the yellow recording indicator appears in the panel", lambda image: recording_indicator_position(image) is not None)
            time.sleep(RECORDING_SAMPLE_SECONDS)
            move_pointer(recording_indicator_position(screen))
            send_pointer_button("PRESSED")
            send_pointer_button("RELEASED")
            deadline = time.monotonic() + STEP_TIMEOUT_SECONDS
            while time.monotonic() < deadline:
                recordings = sorted(recording_directory.glob("*.mp4"))
                if recordings:
                    probe = subprocess.run(
                        ["ffprobe", "-v", "error", "-show_entries", "stream=codec_name,width,height", "-show_entries", "format=duration", "-of", "default=noprint_wrappers=1", str(recordings[-1])],
                        capture_output=True, text=True,
                    )
                    dimensions_match = (
                        f"width={region[2] - region[0]}" in probe.stdout
                        and f"height={region[3] - region[1]}" in probe.stdout
                    )
                    duration = re.search(r"duration=([0-9.]+)", probe.stdout)
                    if probe.returncode == 0 and "codec_name=h264" in probe.stdout and dimensions_match and duration and float(duration.group(1)) > 0:
                        scenario.wait_until("the recording indicator disappears after stopping", lambda image: recording_indicator_position(image) is None)
                        print("ok: clicking the indicator saves the selected region as H.264", flush=True)
                        return
                time.sleep(POLL_INTERVAL_SECONDS)
            raise RuntimeError("the selected region was not saved as a playable H.264 recording")
        finally:
            panel.terminate()
            panel.wait(timeout=STEP_TIMEOUT_SECONDS)


def check_region_screenshot(scenario: Scenario) -> None:
    region = REGION_SCREENSHOT_ON_RIGHT_MONITOR
    screenshot_directory = scenario.work_directory / "home" / "Pictures" / "Screenshots"
    screen = capture_screen(scenario.work_directory)

    open_capture_toolbar(scenario, CAPTURE_KIND_SCREENSHOT)
    move_pointer((region[0], region[1]))
    check_outside_selection_is_dimmed(scenario, RIGHT_MONITOR_WALLPAPER_ABOVE_THE_EDITOR, "while choosing a region")
    send_pointer_button("PRESSED")
    move_pointer_in_steps((region[0], region[1]), (region[2], region[3]))
    check_selection_shows_the_screen(scenario, region)
    check_outside_selection_is_dimmed(scenario, RIGHT_MONITOR_WALLPAPER_ABOVE_THE_EDITOR, "while dragging a region")
    send_pointer_button("RELEASED")
    press_keys(KEY_RETURN)

    saved_path = wait_for_saved_screenshot(screenshot_directory)
    with Image.open(saved_path) as saved_capture:
        saved = saved_capture.convert("RGB")
    expected = screen.crop(region)
    if saved.size != expected.size or visible_difference_ratio(saved, expected) > GRIM_CAPTURE_MAXIMUM_DIFFERENCE_RATIO:
        raise RuntimeError(f"the saved screenshot {saved_path} doesn't show the selected region")
    print("ok: Mod+Shift+S saves the selected region to Pictures/Screenshots", flush=True)
    wait_for_clipboard_image()
    print("ok: the saved region is on the clipboard as image/png", flush=True)


def wait_for_clipboard_image() -> None:
    deadline = time.monotonic() + STEP_TIMEOUT_SECONDS
    while True:
        listing = subprocess.run(
            ["wl-paste", "--list-types"],
            env=os.environ | {"WAYLAND_DISPLAY": compositor_socket_name()},
            capture_output=True,
            text=True,
            timeout=STEP_TIMEOUT_SECONDS,
        )
        if "image/png" in listing.stdout.split():
            return
        if time.monotonic() > deadline:
            raise RuntimeError("the screenshot never reached the clipboard as image/png")
        time.sleep(POLL_INTERVAL_SECONDS)


def wait_for_saved_screenshot(screenshot_directory: Path) -> Path:
    deadline = time.monotonic() + STEP_TIMEOUT_SECONDS
    while True:
        saved_files = sorted(screenshot_directory.glob("Screenshot-*.png"))
        if saved_files:
            return saved_files[-1]
        if time.monotonic() > deadline:
            raise RuntimeError(f"no screenshot was saved in {screenshot_directory}")
        time.sleep(POLL_INTERVAL_SECONDS)


def check_theme_cursor(scenario: Scenario) -> None:
    move_pointer(WALLPAPER_SPOT_ON_LEFT_MONITOR)
    screen = scenario.wait_until(
        "the pointer over the wallpaper is the theme's arrow, not a white square",
        lambda screen: looks_like_theme_cursor(cursor_crop(screen, WALLPAPER_SPOT_ON_LEFT_MONITOR)),
    )
    save_cursor_artifact(cursor_crop(screen, WALLPAPER_SPOT_ON_LEFT_MONITOR), "arrow")


def scale_arguments() -> list[str]:
    if "--hidpi" not in sys.argv:
        return []
    from hidpi_e2e import DISPLAY_SCALE
    return ["--scale", str(DISPLAY_SCALE)]


def compositor_socket_name() -> str:
    deadline = time.monotonic() + STEP_TIMEOUT_SECONDS
    while True:
        log_text = (ARTIFACTS_DIRECTORY / "compositor.log").read_text()
        socket_match = re.search(r'WAYLAND_DISPLAY="([^"]+)"', log_text)
        if socket_match:
            return socket_match.group(1)
        if time.monotonic() > deadline:
            raise RuntimeError("the compositor never reported its WAYLAND_DISPLAY")
        time.sleep(POLL_INTERVAL_SECONDS)


def capture_with_grim(work_directory: Path, *grim_arguments: str) -> Image.Image:
    socket_name = compositor_socket_name()
    capture_path = work_directory / "grim.png"
    subprocess.run(
        ["grim", *grim_arguments, str(capture_path)],
        env=os.environ | {"WAYLAND_DISPLAY": socket_name},
        check=True,
        timeout=STEP_TIMEOUT_SECONDS,
    )
    with Image.open(capture_path) as capture:
        return capture.convert("RGB")


def bind_custom_shortcut(marker_path: Path) -> None:
    # Alt is Mod in a window, and the host would take Alt+Space for its window menu.
    subprocess.run(["gsettings", "set", "org.gnome.desktop.wm.keybindings", "activate-window-menu", "[]"], check=True)
    subprocess.run(
        ["gsettings", "set", MEDIA_KEYS_SCHEMA, "custom-keybindings", f"['{EDITOR_SHORTCUT_PATH}', '{CUSTOM_SHORTCUT_PATH}']"],
        check=True,
    )
    shortcut_schema = f"{MEDIA_KEYS_SCHEMA}.custom-keybinding:{CUSTOM_SHORTCUT_PATH}"
    subprocess.run(["gsettings", "set", shortcut_schema, "binding", "<Super>space"], check=True)
    subprocess.run(["gsettings", "set", shortcut_schema, "command", f"touch '{marker_path}'"], check=True)


def check_custom_shortcut(scenario: Scenario) -> None:
    marker_path = scenario.work_directory / CUSTOM_SHORTCUT_MARKER_NAME
    press_keys(KEY_LEFT_ALT, KEY_SPACE)
    deadline = time.monotonic() + STEP_TIMEOUT_SECONDS
    while not marker_path.exists():
        if time.monotonic() > deadline:
            raise RuntimeError("Mod+Space didn't run the custom shortcut from GNOME's settings")
        time.sleep(POLL_INTERVAL_SECONDS)
    print("ok: Mod+Space runs the custom shortcut from GNOME's settings", flush=True)


def install_fake_media_commands(work_directory: Path) -> Path:
    commands_directory = work_directory / FAKE_MEDIA_COMMANDS_DIRECTORY_NAME
    commands_directory.mkdir()
    for command in FAKE_MEDIA_COMMANDS:
        script = commands_directory / command
        script.write_text(f'#!/bin/sh\necho "{command} $*" >> "{work_directory / MEDIA_COMMAND_LOG_NAME}"\n')
        script.chmod(0o755)
    return commands_directory


def check_media_keys(scenario: Scenario) -> None:
    log_path = scenario.work_directory / MEDIA_COMMAND_LOG_NAME
    for key_code, expected_command in EXPECTED_MEDIA_COMMANDS.items():
        log_path.write_text("")
        press_keys(key_code)
        deadline = time.monotonic() + STEP_TIMEOUT_SECONDS
        while log_path.read_text().strip() != expected_command:
            if time.monotonic() > deadline:
                raise RuntimeError(f"the media key {key_code} should run {expected_command!r}, but it ran {log_path.read_text()!r}")
            time.sleep(POLL_INTERVAL_SECONDS)
        print(f"ok: the media key runs {expected_command}", flush=True)


def red_pixel_count(screen: Image.Image) -> int:
    return sum(1 for pixel in screen.get_flattened_data() if pixel == INPUT_METHOD_POPUP_COLOR)


def check_input_method(scenario: Scenario) -> None:
    input_method = InputMethodClient(compositor_socket_path())
    deadline = time.monotonic() + STEP_TIMEOUT_SECONDS
    while not input_method.is_active:
        if time.monotonic() > deadline:
            raise RuntimeError("an input method was never activated for the focused text field")
        time.sleep(POLL_INTERVAL_SECONDS)
        input_method.wait_for_events()
    input_method.commit_string(INPUT_METHOD_TEXT)
    deadline = time.monotonic() + STEP_TIMEOUT_SECONDS
    while INPUT_METHOD_TEXT not in input_method.surrounding_text:
        if time.monotonic() > deadline:
            raise RuntimeError(f"text committed by an input method should reach the text field, but it holds {input_method.surrounding_text!r}")
        time.sleep(POLL_INTERVAL_SECONDS)
        input_method.wait_for_events()
    print("ok: an input method commits text into the focused window", flush=True)
    input_method.show_popup(INPUT_METHOD_POPUP_WIDTH, INPUT_METHOD_POPUP_HEIGHT, INPUT_METHOD_POPUP_ARGB)
    scenario.wait_until(
        "the input method's candidate popup shows beside the text",
        lambda screen: red_pixel_count(screen) > INPUT_METHOD_POPUP_MINIMUM_PIXELS,
    )
    input_method.close()


def bounds_of_color(screen: Image.Image, color: tuple[int, int, int]) -> tuple[int, int, int, int] | None:
    difference = ImageChops.difference(screen, Image.new("RGB", screen.size, color)).convert("L")
    return difference.point(lambda value: 255 if value < POINTER_LOCK_COLOR_TOLERANCE else 0).getbbox()


def check_pointer_lock(scenario: Scenario) -> None:
    window = WireWindowClient(
        compositor_socket_path(), POINTER_LOCK_WINDOW_SIZE, POINTER_LOCK_WINDOW_SIZE, POINTER_LOCK_WINDOW_ARGB
    )
    screen = scenario.wait_until(
        "a window that locks the pointer opens",
        lambda screen: bounds_of_color(screen, POINTER_LOCK_WINDOW_COLOR) is not None,
    )
    center = center_of(bounds_of_color(screen, POINTER_LOCK_WINDOW_COLOR))
    move_pointer(center)
    send_pointer_button("PRESSED")
    send_pointer_button("RELEASED")
    window.lock()
    deadline = time.monotonic() + STEP_TIMEOUT_SECONDS
    while not window.constraint_is_active:
        if time.monotonic() > deadline:
            raise RuntimeError("the pointer lock was never activated for the focused window")
        time.sleep(POLL_INTERVAL_SECONDS)
        window.update()
    window.forget_motion()
    move_pointer_in_steps(center, (center[0] + POINTER_LOCK_TEST_DISTANCE_PIXELS, center[1]))
    window.update()
    moved_while_locked = window.pointer_motion_count
    relative_distance = window.relative_motion[0]
    if moved_while_locked or abs(relative_distance - POINTER_LOCK_TEST_DISTANCE_PIXELS) > POINTER_LOCK_DISTANCE_TOLERANCE_PIXELS:
        raise RuntimeError(f"a locked pointer should stay put and report {POINTER_LOCK_TEST_DISTANCE_PIXELS} px of relative motion, but moved {moved_while_locked} times and reported {relative_distance}")
    print(f"ok: a locked pointer stays put and reports {relative_distance} px of relative motion", flush=True)
    window.forget_motion()
    buttons_before_click = window.pointer_button_count
    send_pointer_button("PRESSED")
    send_pointer_button("RELEASED")
    window.update()
    if window.pointer_motion_count or window.pointer_button_count != buttons_before_click + 2:
        raise RuntimeError(
            f"clicking a locked pointer should deliver buttons without absolute motion, but sent "
            f"{window.pointer_motion_count} motion events and {window.pointer_button_count - buttons_before_click} buttons"
        )
    print("ok: clicking a locked pointer sends buttons without absolute motion", flush=True)
    hint_x, hint_y = POINTER_LOCK_HINT_OFFSET_PIXELS
    window.set_cursor_position_hint(hint_x, hint_y)
    bounds = bounds_of_color(screen, POINTER_LOCK_WINDOW_COLOR)
    if bounds is None:
        raise RuntimeError("the pointer lock window vanished before its cursor position hint")
    hint_global_position = (bounds[0] + hint_x, bounds[1] + hint_y)
    scenario.wait_until(
        "a cursor position hint warps the pointer to the hinted place",
        lambda screen: looks_like_theme_cursor(cursor_crop(screen, hint_global_position)),
    )
    print("ok: a cursor position hint warps the pointer to the hinted place", flush=True)
    window.release()
    window.forget_motion()
    move_pointer_in_steps(
        (center[0] + POINTER_LOCK_TEST_DISTANCE_PIXELS, center[1]),
        (center[0] + POINTER_LOCK_RELEASED_TEST_DISTANCE_PIXELS, center[1]),
    )
    window.update()
    if not window.pointer_motion_count:
        raise RuntimeError("the pointer should move again once the lock is released")
    print("ok: the pointer moves again after the lock is released", flush=True)
    window.close()
    scenario.wait_until(
        "the pointer lock window closes",
        lambda screen: bounds_of_color(screen, POINTER_LOCK_WINDOW_COLOR) is None,
    )


def check_fullscreen_scaling(scenario: Scenario) -> None:
    window = WireWindowClient(
        compositor_socket_path(),
        FULLSCREEN_SCALING_WINDOW_SIZE,
        FULLSCREEN_SCALING_WINDOW_SIZE,
        POINTER_LOCK_WINDOW_ARGB,
    )
    scenario.wait_until(
        "a fullscreen scaling window opens",
        lambda screen: bounds_of_color(screen, POINTER_LOCK_WINDOW_COLOR) is not None,
    )
    window.fullscreen()
    scenario.wait_until(
        "a fullscreen window that keeps its size fills the monitor",
        lambda screen: bounds_of_color(screen, POINTER_LOCK_WINDOW_COLOR) == LEFT_MONITOR,
    )
    move_pointer(LEFT_MONITOR_CENTER)
    send_pointer_button("PRESSED")
    send_pointer_button("RELEASED")
    window.forget_motion()
    target = (LEFT_MONITOR_CENTER[0] + FULLSCREEN_SCALING_POINTER_MOVE_PIXELS, LEFT_MONITOR_CENTER[1])
    move_pointer_in_steps(LEFT_MONITOR_CENTER, target)
    window.update()
    expected_position = (
        target[0] * FULLSCREEN_SCALING_WINDOW_SIZE / MONITOR_WIDTH,
        target[1] * FULLSCREEN_SCALING_WINDOW_SIZE / HOST_HEIGHT,
    )
    position = window.last_pointer_position
    if position is None or abs(position[0] - expected_position[0]) > FULLSCREEN_SCALING_POINTER_TOLERANCE_PIXELS or abs(position[1] - expected_position[1]) > FULLSCREEN_SCALING_POINTER_TOLERANCE_PIXELS:
        raise RuntimeError(f"pointer over a scaled fullscreen window should report {expected_position} in surface coordinates, but reported {position}")
    print(f"ok: pointer over a scaled fullscreen window reports {position} in surface coordinates", flush=True)
    window.close()
    scenario.wait_until(
        "the fullscreen scaling window closes",
        lambda screen: bounds_of_color(screen, POINTER_LOCK_WINDOW_COLOR) is None,
    )


def open_wire_window(scenario: Scenario, description: str) -> tuple[WireWindowClient, tuple[int, int]]:
    window = WireWindowClient(
        compositor_socket_path(), POINTER_LOCK_WINDOW_SIZE, POINTER_LOCK_WINDOW_SIZE, POINTER_LOCK_WINDOW_ARGB
    )
    screen = scenario.wait_until(description, lambda screen: bounds_of_color(screen, POINTER_LOCK_WINDOW_COLOR) is not None)
    center = center_of(bounds_of_color(screen, POINTER_LOCK_WINDOW_COLOR))
    move_pointer(center)
    send_pointer_button("PRESSED")
    send_pointer_button("RELEASED")
    return window, center


def wait_until_window_state(window: WireWindowClient, description: str, condition) -> None:
    deadline = time.monotonic() + STEP_TIMEOUT_SECONDS
    while not condition():
        if time.monotonic() > deadline:
            raise RuntimeError(f"timed out waiting for {description}")
        time.sleep(POLL_INTERVAL_SECONDS)
        window.update()


def check_client_side_decorations(scenario: Scenario) -> None:
    window, _ = open_wire_window(scenario, "a window that asks for title bars opens")
    window.ask_for_server_side_decorations()
    wait_until_window_state(window, "the compositor's answer about title bars", lambda: window.decoration_mode)
    if window.decoration_mode != CLIENT_SIDE_DECORATION_MODE:
        raise RuntimeError(f"an app that asks for a server-side title bar should be told to draw its own, but got mode {window.decoration_mode}")
    print("ok: an app that asks for a server-side title bar is told to draw its own", flush=True)
    window.close()
    scenario.wait_until("the title bar window closes", lambda screen: bounds_of_color(screen, POINTER_LOCK_WINDOW_COLOR) is None)


def check_shortcut_inhibition(scenario: Scenario) -> None:
    window, _ = open_wire_window(scenario, "a window that inhibits shortcuts opens")
    window.inhibit_shortcuts()
    wait_until_window_state(window, "the shortcut inhibitor to turn on", lambda: window.shortcuts_are_inhibited)
    press_keys(KEY_LEFT_ALT, KEY_Q)
    time.sleep(SHORTCUT_INHIBIT_SETTLE_SECONDS)
    window.update()
    if window.close_requested:
        raise RuntimeError("Mod+Q closed a window that had asked to keep the keyboard shortcuts")
    print("ok: a window that inhibits shortcuts keeps Mod+Q for itself", flush=True)
    press_keys(KEY_LEFT_ALT, KEY_ESCAPE)
    wait_until_window_state(window, "Mod+Escape to give the shortcuts back", lambda: not window.shortcuts_are_inhibited)
    press_keys(KEY_LEFT_ALT, KEY_Q)
    wait_until_window_state(window, "Mod+Q to close the window once shortcuts are back", lambda: window.close_requested)
    print("ok: Mod+Escape gives the shortcuts back", flush=True)
    window.close()
    scenario.wait_until("the shortcut window closes", lambda screen: bounds_of_color(screen, POINTER_LOCK_WINDOW_COLOR) is None)


def check_clipboard_manager_access() -> None:
    socket_path = compositor_socket_path()
    owner = copy_with_data_control(socket_path, "text/plain", CLIPBOARD_MANAGER_TEXT)
    pasted = paste_with_data_control(socket_path, owner, "text/plain")
    owner.close()
    if pasted != CLIPBOARD_MANAGER_TEXT:
        raise RuntimeError(f"a clipboard manager should read back {CLIPBOARD_MANAGER_TEXT!r}, but got {pasted!r}")
    print("ok: a clipboard manager can set and read the clipboard through data control", flush=True)


def check_idle_notification() -> None:
    idle = IdleNotificationClient(compositor_socket_path(), IDLE_NOTIFICATION_TIMEOUT_SECONDS)
    deadline = time.monotonic() + IDLE_NOTIFICATION_SETTLE_SECONDS + IDLE_NOTIFICATION_TIMEOUT_SECONDS
    while not idle.is_idle:
        if time.monotonic() > deadline:
            raise RuntimeError("an idle notification never arrived after the timeout with no input")
        time.sleep(POLL_INTERVAL_SECONDS)
        idle.update()
    print("ok: an app that asked to hear about idleness is told when the user goes idle", flush=True)
    start = LEFT_MONITOR_CENTER
    move_pointer_in_steps(start, (start[0] + IDLE_RESUME_MOTION_DISTANCE_PIXELS, start[1]))
    deadline = time.monotonic() + STEP_TIMEOUT_SECONDS
    while idle.is_idle:
        if time.monotonic() > deadline:
            raise RuntimeError("the user came back, but the idle notification never resumed")
        time.sleep(POLL_INTERVAL_SECONDS)
        idle.update()
    print("ok: the same app is told when the user comes back", flush=True)
    idle.close()


def check_apps_hold_off_idle_over_dbus() -> None:
    inhibiting_app = subprocess.Popen(["gjs", "-c", DBUS_IDLE_INHIBITING_APP])
    try:
        time.sleep(DBUS_INHIBIT_SETTLE_SECONDS)
        idle = IdleNotificationClient(compositor_socket_path(), IDLE_NOTIFICATION_TIMEOUT_SECONDS)
        deadline = time.monotonic() + IDLE_NOTIFICATION_SETTLE_SECONDS + IDLE_NOTIFICATION_TIMEOUT_SECONDS
        while time.monotonic() < deadline:
            time.sleep(POLL_INTERVAL_SECONDS)
            idle.update()
            if idle.is_idle:
                raise RuntimeError("the session went idle while an app held it awake over D-Bus")
        print("ok: an app asking org.freedesktop.ScreenSaver to inhibit keeps the session from going idle", flush=True)
    finally:
        inhibiting_app.terminate()
        inhibiting_app.wait()
    deadline = time.monotonic() + STEP_TIMEOUT_SECONDS
    while not idle.is_idle:
        if time.monotonic() > deadline:
            raise RuntimeError("the session never went idle after the inhibiting app quit")
        time.sleep(POLL_INTERVAL_SECONDS)
        idle.update()
    print("ok: the session goes idle again once that app quits", flush=True)
    idle.close()


def check_screen_capture(scenario: Scenario) -> None:
    capture_directory = scenario.work_directory
    region = GRIM_REGION_IN_RIGHT_MONITOR
    region_argument = f"{region[0]},{region[1]} {region[2] - region[0]}x{region[3] - region[1]}"

    def grim_matches(screen: Image.Image, area: tuple[int, int, int, int], *grim_arguments: str) -> bool:
        capture = capture_with_grim(capture_directory, *grim_arguments)
        capture.save(ARTIFACTS_DIRECTORY / "grim-capture.png")
        return capture.size == screen.crop(area).size and (
            visible_difference_ratio(capture, screen.crop(area)) <= GRIM_CAPTURE_MAXIMUM_DIFFERENCE_RATIO
        )

    scenario.wait_until(
        "grim captures one monitor as it looks on screen",
        lambda screen: grim_matches(screen, RIGHT_MONITOR, "-o", "window-2"),
    )
    scenario.wait_until(
        "grim captures a region of a monitor",
        lambda screen: grim_matches(screen, region, "-g", region_argument),
    )
    with_cursor = capture_with_grim(capture_directory, "-c", "-o", "window-1")
    without_cursor = capture_with_grim(capture_directory, "-o", "window-1")
    if not looks_like_theme_cursor(cursor_crop(with_cursor, WALLPAPER_SPOT_ON_LEFT_MONITOR)):
        raise RuntimeError("grim -c left out the cursor")
    if looks_like_theme_cursor(cursor_crop(without_cursor, WALLPAPER_SPOT_ON_LEFT_MONITOR)):
        raise RuntimeError("grim drew the cursor without being asked to")
    print("ok: grim includes the cursor only when asked", flush=True)


def check_dropped_window_bounces_past_its_place(scenario: Scenario, place: tuple[int, int, int, int]) -> None:
    right_edges = []
    for _ in range(DROP_BOUNCE_SAMPLE_COUNT):
        bounds = window_bounds(capture_screen(scenario.work_directory), RIGHT_MONITOR)
        if bounds:
            right_edges.append(bounds[2])
    if max(right_edges) < place[2] + DROP_BOUNCE_MINIMUM_OVERSHOOT_PIXELS:
        raise RuntimeError(f"a dropped window should spring past its place at {place[2]}, but its right edges were {right_edges}")
    print(f"ok: a dropped window springs {max(right_edges) - place[2]} px past its place and back", flush=True)


def check_modifier_drag(scenario: Scenario, side_by_side: Image.Image) -> None:
    start_bounds = calculator_bounds_in_mosaic(side_by_side)
    keypad_button = center_of((start_bounds[0], start_bounds[1] + size_of(start_bounds)[1] // 2, start_bounds[2], start_bounds[3]))
    drag_end = (keypad_button[0] - MODIFIER_DRAG_OFFSET[0], keypad_button[1] + MODIFIER_DRAG_OFFSET[1])

    move_pointer(keypad_button)
    send_key(KEY_LEFT_ALT, "PRESSED")
    send_pointer_button("PRESSED")
    move_pointer_in_steps(keypad_button, drag_end)
    screen = scenario.wait_for_settled(
        "the modifier drags a window from anywhere inside it, with a grabbing cursor",
        lambda screen: not monitor_matches(side_by_side, screen, RIGHT_MONITOR)
        and looks_like_theme_cursor(cursor_crop(screen, drag_end)),
    )
    save_cursor_artifact(cursor_crop(screen, drag_end), "grabbing")
    send_pointer_button("RELEASED")
    send_key(KEY_LEFT_ALT, "RELEASED")
    move_pointer(WALLPAPER_SPOT_ON_LEFT_MONITOR)
    check_dropped_window_bounces_past_its_place(scenario, start_bounds)
    scenario.wait_for_settled(
        "dropping on the wallpaper returns the window, and the keypad it was dragged by never got the click",
        lambda screen: difference_ratio(side_by_side.crop(RIGHT_MONITOR), screen.crop(RIGHT_MONITOR))
        <= SETTLED_ALLOWING_TEXT_CURSOR_BLINK_MAXIMUM_DIFFERENCE_RATIO,
    )


def check_dragging_between_workspaces(scenario: Scenario, side_by_side: Image.Image) -> None:
    start_bounds = calculator_bounds_in_mosaic(side_by_side)
    grab_point = center_of(start_bounds)
    dragged_to = (grab_point[0] - CARRIED_DRAG_DISTANCE, grab_point[1])
    area_the_editor_filled = (MONITOR_WIDTH, 0, start_bounds[0] - CARRIED_DRAG_DISTANCE - DRAGGED_WINDOW_MARGIN, HOST_HEIGHT)

    move_pointer(grab_point)
    send_key(KEY_LEFT_ALT, "PRESSED")
    send_pointer_button("PRESSED")
    move_pointer_in_steps(grab_point, dragged_to)
    scroll("DOWN")
    scenario.wait_for_settled(
        "scrolling during a drag switches workspace and keeps the dragged window",
        lambda screen: shows_window(screen, RIGHT_MONITOR) and shows_wallpaper(screen, area_the_editor_filled),
    )
    send_pointer_button("RELEASED")
    send_key(KEY_LEFT_ALT, "RELEASED")
    alone_on_new_workspace = scenario.wait_for_settled(
        "dropping leaves the window alone on the new workspace",
        lambda screen: shows_window(screen, RIGHT_MONITOR) and not monitor_matches(side_by_side, screen, RIGHT_MONITOR),
    )

    press_keys(KEY_LEFT_ALT, KEY_PAGE_UP)
    scenario.wait_for_settled(
        "the workspace it left only has the editor",
        lambda screen: shows_window(screen, RIGHT_MONITOR)
        and not monitor_matches(alone_on_new_workspace, screen, RIGHT_MONITOR)
        and not monitor_matches(side_by_side, screen, RIGHT_MONITOR),
    )
    press_keys(KEY_LEFT_ALT, KEY_PAGE_DOWN)
    scenario.wait_for_settled(
        "the dropped window is still on the new workspace",
        lambda screen: monitor_matches(alone_on_new_workspace, screen, RIGHT_MONITOR),
    )

    alone_bounds = window_bounds(alone_on_new_workspace, RIGHT_MONITOR)
    move_pointer(center_of(alone_bounds))
    send_key(KEY_LEFT_ALT, "PRESSED")
    send_pointer_button("PRESSED")
    move_pointer_in_steps(center_of(alone_bounds), WALLPAPER_SPOT_BELOW_THE_RIGHT_MOSAIC)
    send_key(KEY_PAGE_UP, "PRESSED")
    send_key(KEY_PAGE_UP, "RELEASED")
    send_pointer_button("RELEASED")
    send_key(KEY_LEFT_ALT, "RELEASED")
    move_pointer(WALLPAPER_SPOT_ON_LEFT_MONITOR)
    scenario.wait_for_settled(
        "the workspace key carries the dragged window back into the mosaic",
        lambda screen: monitor_matches(side_by_side, screen, RIGHT_MONITOR),
    )


def check_dragging_the_divider_of_tiled_windows(scenario: Scenario, side_by_side: Image.Image) -> None:
    press_keys(KEY_LEFT_ALT, KEY_LEFT)
    scenario.wait_for_settled(
        "the calculator tiles to the left half for the divider check",
        lambda screen: is_filled_by_window(screen, RIGHT_MONITOR_LEFT_HALF),
    )

    grab_point = (MONITOR_WIDTH + MONITOR_WIDTH // 4, HOST_HEIGHT // 2)
    moved_to = (grab_point[0] + DIVIDER_MOVE, grab_point[1])
    even_split_divider = MONITOR_WIDTH + MONITOR_WIDTH // 2

    def divider_moved_right_with_the_gap_kept(screen: Image.Image) -> bool:
        gap = gap_between_windows(screen, RIGHT_MONITOR, HOST_HEIGHT // 2)
        return gap is not None and gap[0] > even_split_divider and nearly_equal(gap[1] - gap[0], WINDOW_SPACING)

    move_pointer(grab_point)
    send_key(KEY_LEFT_ALT, "PRESSED")
    send_pointer_button("PRESSED", CLUTTER_SECONDARY_BUTTON)
    move_pointer_in_steps(grab_point, moved_to)
    screen = scenario.wait_for_settled(
        "dragging with the resize button moves the divider while the button is held",
        divider_moved_right_with_the_gap_kept,
    )
    cursor_over_tiled_window = cursor_crop(screen, moved_to)
    save_cursor_artifact(cursor_over_tiled_window, "divider")
    if not looks_like_theme_cursor(cursor_over_tiled_window):
        raise RuntimeError("the resize cursor is hidden behind the window next to the monitor edge")
    send_pointer_button("RELEASED", CLUTTER_SECONDARY_BUTTON)
    send_key(KEY_LEFT_ALT, "RELEASED")
    scenario.wait_for_settled("the divider stays where it was dropped", divider_moved_right_with_the_gap_kept)

    press_keys(KEY_LEFT_ALT, KEY_LEFT)
    move_pointer(WALLPAPER_SPOT_ON_LEFT_MONITOR)
    scenario.wait_for_settled(
        "leaving the tile forgets the divider and restores the mosaic",
        lambda screen: monitor_matches(side_by_side, screen, RIGHT_MONITOR),
    )


def check_modifier_resize(scenario: Scenario) -> None:
    move_pointer(RIGHT_MONITOR_CENTER)
    press_keys(KEY_LEFT_ALT, KEY_LEFT_SHIFT, KEY_LEFT)
    screen = scenario.wait_for_settled(
        "the calculator moves to the left monitor for the resize checks",
        lambda screen: shows_window(screen, LEFT_MONITOR),
    )
    start_bounds = window_bounds(screen, LEFT_MONITOR)
    start_width, start_height = size_of(start_bounds)
    lower_right_corner_area = (start_bounds[2] - start_width // 6, start_bounds[3] - start_height // 6)
    resized_to = (lower_right_corner_area[0] + MODIFIER_RESIZE_GROWTH[0], lower_right_corner_area[1] + MODIFIER_RESIZE_GROWTH[1])

    move_pointer(lower_right_corner_area)
    send_key(KEY_LEFT_ALT, "PRESSED")
    send_pointer_button("PRESSED", CLUTTER_SECONDARY_BUTTON)
    move_pointer_in_steps(lower_right_corner_area, resized_to)

    def grew_in_the_mosaic(screen: Image.Image) -> bool:
        bounds = window_bounds(screen, LEFT_MONITOR)
        return (
            nearly_equal(size_of(bounds)[0], start_width + MODIFIER_RESIZE_GROWTH[0])
            and nearly_equal(size_of(bounds)[1], start_height + MODIFIER_RESIZE_GROWTH[1])
            and nearly_equal(center_of(bounds)[0], center_of(start_bounds)[0])
            and nearly_equal(center_of(bounds)[1], center_of(start_bounds)[1])
        )

    screen = scenario.wait_for_settled("the resize button grows the window live in the centered mosaic", grew_in_the_mosaic)
    save_cursor_artifact(cursor_crop(screen, resized_to), "resize")
    send_pointer_button("RELEASED", CLUTTER_SECONDARY_BUTTON)
    send_key(KEY_LEFT_ALT, "RELEASED")
    move_pointer(RIGHT_MONITOR_CENTER)

    def kept_new_size_and_recentered(screen: Image.Image) -> bool:
        bounds = window_bounds(screen, LEFT_MONITOR)
        return (
            nearly_equal(size_of(bounds)[0], start_width + MODIFIER_RESIZE_GROWTH[0])
            and nearly_equal(center_of(bounds)[0], MONITOR_WIDTH // 2)
            and nearly_equal(center_of(bounds)[1], HOST_HEIGHT // 2)
        )

    scenario.wait_for_settled("the mosaic keeps the new size and centres the window again", kept_new_size_and_recentered)


def check_resize_from_the_window_edge(scenario: Scenario) -> None:
    screen = capture_screen(scenario.work_directory)
    start_bounds = window_bounds(screen, LEFT_MONITOR)
    start_width = size_of(start_bounds)[0]
    edge_point = (start_bounds[2] + JUST_OUTSIDE_WINDOW_EDGE, center_of(start_bounds)[1])
    resized_to = (edge_point[0] + CLIENT_EDGE_RESIZE_GROWTH, edge_point[1])

    drag_pointer(edge_point, resized_to)
    move_pointer(RIGHT_MONITOR_CENTER)
    scenario.wait_for_settled(
        "dragging the window's own edge resizes it",
        lambda screen: nearly_equal(size_of(window_bounds(screen, LEFT_MONITOR))[0], start_width + CLIENT_EDGE_RESIZE_GROWTH),
    )


def desktop_is_hidden(screen: Image.Image) -> bool:
    darkest_channels = screen.convert("L").histogram()[: HIDDEN_DESKTOP_MAXIMUM_CHANNEL + 1]
    return sum(darkest_channels) / (screen.width * screen.height) >= HIDDEN_DESKTOP_MINIMUM_RATIO


def compositor_environment() -> dict[str, str]:
    return os.environ | {"WAYLAND_DISPLAY": compositor_socket_name()}


def compositor_socket_path() -> Path:
    return Path(os.environ["XDG_RUNTIME_DIR"]) / compositor_socket_name()


def screen_capture_succeeds() -> bool:
    return subprocess.run(["grim", "-"], env=compositor_environment(), capture_output=True, timeout=STEP_TIMEOUT_SECONDS).returncode == 0


def compositor_process_id(supervisor: subprocess.Popen) -> int | None:
    found = subprocess.run(["pgrep", "-x", "-P", str(supervisor.pid), COMPOSITOR_BINARY.name], capture_output=True, text=True)
    return int(found.stdout.split()[0]) if found.stdout.split() else None


def running_lockers(compositor: subprocess.Popen) -> list[int]:
    found = subprocess.run(
        ["pgrep", "-x", "-P", str(compositor_process_id(compositor)), LOCKER_PROGRAM], capture_output=True, text=True
    )
    return [int(process_id) for process_id in found.stdout.split()]


def wait_for_locker(compositor: subprocess.Popen, description: str, excluding: int | None = None) -> int:
    deadline = time.monotonic() + STEP_TIMEOUT_SECONDS
    while time.monotonic() < deadline:
        lockers = [locker for locker in running_lockers(compositor) if locker != excluding]
        if lockers:
            print(f"ok: {description}", flush=True)
            return lockers[0]
        time.sleep(POLL_INTERVAL_SECONDS)
    raise TimeoutError(f"no locker: {description}")


def expect_lock_holds(scenario: Scenario, compositor: subprocess.Popen, description: str) -> None:
    time.sleep(LOCK_HOLD_CHECK_SECONDS)
    if not desktop_is_hidden(capture_screen(scenario.work_directory)):
        raise RuntimeError(f"the desktop is showing: {description}")
    if screen_capture_succeeds():
        raise RuntimeError(f"a client captured the screen: {description}")
    if compositor.poll() is not None:
        raise RuntimeError(f"the compositor exited: {description}")
    print(f"ok: {description}", flush=True)


def unlock_with_signal(compositor: subprocess.Popen) -> None:
    for locker in running_lockers(compositor):
        os.kill(locker, signal.SIGUSR1)


def set_setting(schema: str, key: str, value: str) -> None:
    subprocess.run(["gsettings", "set", schema, key, value], check=True, timeout=STEP_TIMEOUT_SECONDS)


def check_shortcuts_and_pointer_do_nothing_while_locked(scenario: Scenario, compositor: subprocess.Popen) -> None:
    locked_screen = capture_screen(scenario.work_directory)
    press_keys(KEY_X)
    press_keys(KEY_1)
    scenario.wait_until(
        "typing reaches the locker, which draws its indicator",
        lambda screen: difference_ratio(locked_screen, screen) > 0,
    )
    press_keys(KEY_LEFT_ALT, KEY_RETURN)
    press_keys(KEY_LEFT_ALT, KEY_Q)
    press_keys(KEY_LEFT_ALT, KEY_PAGE_DOWN)
    press_keys(KEY_LEFT_ALT, KEY_LEFT_SHIFT, KEY_S)
    drag_pointer(LEFT_MONITOR_CENTER, RIGHT_MONITOR_CENTER)
    scroll_with_alt_held("DOWN")
    press_keys(KEY_LEFT_ALT, KEY_LEFT_SHIFT, KEY_E)
    move_pointer(LEFT_MONITOR_CENTER)
    expect_lock_holds(scenario, compositor, "shortcuts, dragging and quitting do nothing while locked")


def check_refused_client_cannot_unlock(scenario: Scenario, compositor: subprocess.Popen, locker: int) -> None:
    try_to_unlock_with_a_refused_lock(compositor_socket_path())
    expect_lock_holds(scenario, compositor, "a second client is refused the lock and can't unlock with it")
    if locker not in running_lockers(compositor):
        raise RuntimeError("the second client killed the real locker")
    print("ok: the second client leaves the real locker running", flush=True)


def check_locker_crash_stays_locked(scenario: Scenario, compositor: subprocess.Popen, locker: int) -> int:
    os.kill(locker, signal.SIGKILL)
    if not desktop_is_hidden(capture_screen(scenario.work_directory)):
        raise RuntimeError("the desktop showed the moment the locker died")
    replacement = wait_for_locker(compositor, "a new locker starts after the old one crashes", excluding=locker)
    expect_lock_holds(scenario, compositor, "the session stays locked through the crash")
    if replacement not in running_lockers(compositor):
        raise RuntimeError("the replacement locker was rejected")
    print("ok: the replacement locker keeps running", flush=True)
    return replacement


def unlock_and_expect_desktop(scenario: Scenario, compositor: subprocess.Popen, before: Image.Image) -> None:
    password_file = os.environ.get(PASSWORD_FILE_VARIABLE)
    if password_file:
        type_text(WRONG_PASSWORD)
        press_keys(KEY_RETURN)
        time.sleep(FAILED_PASSWORD_SETTLE_SECONDS)
        expect_lock_holds(scenario, compositor, "a wrong password does not unlock")
        type_text(Path(password_file).read_text().rstrip("\n"))
        press_keys(KEY_RETURN)
    else:
        unlock_with_signal(compositor)
    scenario.wait_for_settled(
        "the right password brings the desktop back unchanged" if password_file else "unlocking brings the desktop back unchanged",
        lambda screen: monitor_matches(before, screen, LEFT_MONITOR) and monitor_matches(before, screen, RIGHT_MONITOR),
    )
    if not screen_capture_succeeds():
        raise RuntimeError("screen capture stayed off after unlocking")
    print("ok: screen capture works again after unlocking", flush=True)


def check_idle_locks_as_gnome_says(scenario: Scenario, compositor: subprocess.Popen, before: Image.Image) -> None:
    restored = lambda screen: monitor_matches(before, screen, LEFT_MONITOR) and monitor_matches(before, screen, RIGHT_MONITOR)
    set_setting("org.gnome.desktop.session", "idle-delay", f"uint32 {IDLE_DELAY_FOR_TEST_SECONDS}")
    scenario.wait_until("GNOME's idle-delay hides the desktop", desktop_is_hidden)
    wait_for_locker(compositor, "going idle starts the locker")
    expect_lock_holds(scenario, compositor, "going idle locks the session")
    unlock_with_signal(compositor)
    set_setting("org.gnome.desktop.session", "idle-delay", f"uint32 {NEVER_IDLE_SECONDS}")
    scenario.wait_for_settled("unlocking after going idle restores the desktop", restored)

    set_setting("org.gnome.desktop.screensaver", "lock-enabled", "false")
    set_setting("org.gnome.desktop.session", "idle-delay", f"uint32 {IDLE_DELAY_FOR_TEST_SECONDS}")
    scenario.wait_until("with lock-enabled off, going idle still blanks", desktop_is_hidden)
    if running_lockers(compositor):
        raise RuntimeError("the session locked although lock-enabled is off")
    print("ok: with lock-enabled off, no locker starts", flush=True)
    set_setting("org.gnome.desktop.session", "idle-delay", f"uint32 {NEVER_IDLE_SECONDS}")
    press_keys(KEY_LEFT_SHIFT)
    scenario.wait_for_settled("a key wakes a blank screen that isn't locked", restored)
    set_setting("org.gnome.desktop.screensaver", "lock-enabled", "true")

    set_setting("org.gnome.desktop.screensaver", "lock-delay", f"uint32 {LOCK_DELAY_FOR_TEST_SECONDS}")
    set_setting("org.gnome.desktop.session", "idle-delay", f"uint32 {IDLE_DELAY_FOR_TEST_SECONDS}")
    scenario.wait_until("with a lock-delay, the screen blanks first", desktop_is_hidden)
    if running_lockers(compositor):
        raise RuntimeError("the session locked before lock-delay passed")
    wait_for_locker(compositor, "the locker starts once lock-delay has passed")
    set_setting("org.gnome.desktop.session", "idle-delay", f"uint32 {NEVER_IDLE_SECONDS}")
    set_setting("org.gnome.desktop.screensaver", "lock-delay", f"uint32 {NEVER_IDLE_SECONDS}")
    unlock_with_signal(compositor)
    scenario.wait_for_settled("unlocking after lock-delay restores the desktop", restored)

    set_setting("org.gnome.desktop.lockdown", "disable-lock-screen", "true")
    time.sleep(LOCK_HOLD_CHECK_SECONDS)
    press_keys(KEY_LEFT_ALT, KEY_L)
    time.sleep(LOCK_HOLD_CHECK_SECONDS)
    if running_lockers(compositor) or not restored(capture_screen(scenario.work_directory)):
        raise RuntimeError("Mod+L locked although disable-lock-screen is on")
    print("ok: GNOME's disable-lock-screen stops Mod+L", flush=True)
    set_setting("org.gnome.desktop.lockdown", "disable-lock-screen", "false")
    time.sleep(LOCK_HOLD_CHECK_SECONDS)


def check_sandboxed_clients_are_denied() -> None:
    socket_path = compositor_socket_path()
    unsandboxed = WaylandConnection(socket_path)
    missing_outside_sandbox = PRIVILEGED_INTERFACES - set(unsandboxed.globals)
    unsandboxed.close()
    if missing_outside_sandbox:
        raise RuntimeError(f"not offered to ordinary clients: {missing_outside_sandbox}")
    sandboxed_globals = globals_of_a_sandboxed_client(socket_path)
    offered_to_sandbox = PRIVILEGED_INTERFACES & sandboxed_globals
    if offered_to_sandbox or "wl_compositor" not in sandboxed_globals:
        raise RuntimeError(f"a sandboxed client was offered {offered_to_sandbox}")
    print("ok: a sandboxed client can't see screen capture, layer shell, session lock or workspaces", flush=True)


def check_session_lock(scenario: Scenario, compositor: subprocess.Popen) -> None:
    move_pointer(LEFT_MONITOR_CENTER)
    before = scenario.wait_for_settled("the desktop is still before locking", lambda screen: True)
    press_keys(KEY_LEFT_ALT, KEY_L)
    scenario.wait_until("Mod+L hides every monitor", desktop_is_hidden)
    locker = wait_for_locker(compositor, "Mod+L starts the locker")
    expect_lock_holds(scenario, compositor, "grim gets nothing while locked")
    check_shortcuts_and_pointer_do_nothing_while_locked(scenario, compositor)
    check_refused_client_cannot_unlock(scenario, compositor, locker)
    check_locker_crash_stays_locked(scenario, compositor, locker)
    unlock_and_expect_desktop(scenario, compositor, before)
    check_idle_locks_as_gnome_says(scenario, compositor, before)
    check_sandboxed_clients_are_denied()


def run_scenario(scenario: Scenario, compositor: subprocess.Popen) -> None:
    move_pointer(LEFT_MONITOR_CENTER)
    fill_host_with_compositor_window()

    both_monitors = scenario.wait_for_settled(
        "the calculator opens on the left monitor and the right shows the wallpaper",
        lambda screen: shows_window(screen, LEFT_MONITOR) and shows_wallpaper(screen, RIGHT_MONITOR),
    )
    calculator = both_monitors
    check_super_tap_and_hold(scenario)

    move_pointer(LEFT_MONITOR_CENTER)
    press_keys(KEY_LEFT_ALT, KEY_O)
    overview = scenario.wait_for_settled(
        "the overview shows a window thumbnail",
        lambda screen: visible_difference_ratio(calculator, screen) > 0.01,
    )
    send_pointer_button("PRESSED")
    send_pointer_button("RELEASED")
    scenario.wait_for_settled(
        "selecting the thumbnail returns to the window",
        lambda screen: visible_difference_ratio(overview, screen) > 0.01 and shows_window(screen, LEFT_MONITOR),
    )

    move_pointer(RIGHT_MONITOR_CENTER)
    press_keys(KEY_LEFT_ALT, KEY_RETURN)
    scenario.wait_for_settled(
        "a new window opens on the monitor holding the focused window, not the pointer",
        lambda screen: shows_window(screen, LEFT_MONITOR) and shows_wallpaper(screen, RIGHT_MONITOR),
    )
    press_keys(KEY_LEFT_META, KEY_LEFT_SHIFT, KEY_RIGHT)
    both_monitors = scenario.wait_for_settled(
        "moving it to the monitor under the pointer puts it there",
        lambda screen: shows_window(screen, LEFT_MONITOR) and shows_window(screen, RIGHT_MONITOR),
    )
    editor = both_monitors

    check_file_dialog_floats(scenario, editor)
    check_region_screenshot(scenario)
    check_region_recording(scenario)
    check_keyboard_layout_switch()

    press_keys(KEY_LEFT_ALT, KEY_PAGE_DOWN)
    scenario.wait_for_settled(
        "switching workspace only empties the right monitor",
        lambda screen: shows_wallpaper(screen, RIGHT_MONITOR) and monitor_matches(calculator, screen, LEFT_MONITOR),
    )

    press_keys(KEY_LEFT_ALT, KEY_PAGE_UP)
    scenario.wait_for_settled(
        "switching back shows the editor again",
        lambda screen: monitor_matches(editor, screen, RIGHT_MONITOR) and monitor_matches(calculator, screen, LEFT_MONITOR),
    )

    move_pointer(LEFT_MONITOR_CENTER)
    press_keys(KEY_LEFT_ALT, KEY_PAGE_DOWN)
    scenario.wait_for_settled(
        "the left monitor switches workspace on its own",
        lambda screen: shows_wallpaper(screen, LEFT_MONITOR) and monitor_matches(editor, screen, RIGHT_MONITOR),
    )

    press_keys(KEY_LEFT_ALT, KEY_PAGE_DOWN)
    time.sleep(NO_WORKSPACE_CHANGE_SETTLE_SECONDS)
    press_keys(KEY_LEFT_ALT, KEY_PAGE_UP)
    scenario.wait_for_settled(
        "the empty last workspace is the end of the list",
        lambda screen: monitor_matches(calculator, screen, LEFT_MONITOR),
    )

    press_keys(KEY_LEFT_ALT, KEY_LEFT_SHIFT, KEY_PAGE_DOWN)
    time.sleep(NO_WORKSPACE_CHANGE_SETTLE_SECONDS)
    scenario.wait_for_settled(
        "a moved window takes the view with it to the next workspace",
        lambda screen: monitor_matches(calculator, screen, LEFT_MONITOR),
    )

    press_keys(KEY_LEFT_ALT, KEY_PAGE_UP)
    time.sleep(NO_WORKSPACE_CHANGE_SETTLE_SECONDS)
    scenario.wait_for_settled(
        "the workspace it left is gone, so there is nothing before it",
        lambda screen: monitor_matches(calculator, screen, LEFT_MONITOR),
    )

    press_keys(KEY_LEFT_ALT, KEY_PAGE_DOWN)
    scenario.wait_for_settled(
        "the new empty workspace comes after the calculator",
        lambda screen: shows_wallpaper(screen, LEFT_MONITOR),
    )
    press_keys(KEY_LEFT_ALT, KEY_PAGE_UP)
    scenario.wait_for_settled(
        "the calculator is back",
        lambda screen: monitor_matches(calculator, screen, LEFT_MONITOR),
    )

    scroll_with_alt_held("DOWN")
    scenario.wait_for_settled(
        "scrolling down with the modifier held switches to the next workspace",
        lambda screen: shows_wallpaper(screen, LEFT_MONITOR) and monitor_matches(editor, screen, RIGHT_MONITOR),
    )
    scroll_with_alt_held("UP")
    scenario.wait_for_settled(
        "scrolling up with the modifier held switches back",
        lambda screen: monitor_matches(calculator, screen, LEFT_MONITOR),
    )

    press_keys(KEY_LEFT_ALT, KEY_LEFT_SHIFT, KEY_RIGHT)
    side_by_side = scenario.wait_for_settled(
        "the calculator joins the editor in the right monitor's mosaic",
        lambda screen: shows_wallpaper(screen, LEFT_MONITOR)
        and shows_window(screen, RIGHT_MONITOR)
        and not monitor_matches(editor, screen, RIGHT_MONITOR),
    )

    press_keys(KEY_LEFT_ALT, KEY_UP)
    scenario.wait_for_settled(
        "maximizing fills the right monitor below a black panel bar, on a workspace of its own",
        lambda screen: is_filled_by_window(screen, RIGHT_MONITOR_BELOW_PANEL_BAR)
        and is_black_panel_bar(screen, RIGHT_MONITOR)
        and shows_wallpaper(screen, LEFT_MONITOR),
    )
    press_keys(KEY_LEFT_ALT, KEY_DOWN)
    scenario.wait_for_settled(
        "restoring returns the window to the mosaic",
        lambda screen: monitor_matches(side_by_side, screen, RIGHT_MONITOR),
    )

    press_keys(KEY_LEFT_CTRL, KEY_LEFT_ALT, KEY_LEFT)
    swapped = scenario.wait_for_settled(
        "the swap shortcut trades the places of the two windows",
        lambda screen: not monitor_matches(side_by_side, screen, RIGHT_MONITOR),
    )
    press_keys(KEY_LEFT_CTRL, KEY_LEFT_ALT, KEY_RIGHT)
    scenario.wait_for_settled(
        "swapping back restores the layout",
        lambda screen: monitor_matches(side_by_side, screen, RIGHT_MONITOR)
        and not monitor_matches(swapped, screen, RIGHT_MONITOR),
    )

    press_keys(KEY_LEFT_ALT, KEY_LEFT)
    tiled_to_the_left_half = scenario.wait_for_settled(
        "the tile shortcut fills the left half of the monitor",
        lambda screen: is_filled_by_window(screen, RIGHT_MONITOR_LEFT_HALF),
    )
    press_keys(KEY_LEFT_ALT, KEY_UP)
    scenario.wait_for_settled(
        "a window tiled to a half can still be maximized",
        lambda screen: is_filled_by_window(screen, RIGHT_MONITOR_BELOW_PANEL_BAR),
    )
    press_keys(KEY_LEFT_ALT, KEY_DOWN)
    scenario.wait_for_settled(
        "restoring it brings it back to its half, not to the mosaic",
        lambda screen: monitor_matches(tiled_to_the_left_half, screen, RIGHT_MONITOR),
    )

    drag_pointer(EMPTY_HEADER_BAR_SPOT_OF_TILED_CALCULATOR, RIGHT_EDGE_OF_RIGHT_MONITOR)
    scenario.wait_for_settled(
        "dragging a window to the screen edge tiles it to that half",
        lambda screen: is_filled_by_window(screen, RIGHT_MONITOR_RIGHT_HALF),
    )
    press_keys(KEY_LEFT_ALT, KEY_RIGHT)
    scenario.wait_for_settled(
        "the tile shortcut sends the window back to the mosaic",
        lambda screen: monitor_matches(side_by_side, screen, RIGHT_MONITOR),
    )

    drag_pointer(EMPTY_HEADER_BAR_SPOT_OF_MOSAIC_CALCULATOR, CENTER_OF_MOSAIC_EDITOR)
    scenario.wait_for_settled(
        "dragging a window onto another swaps the two",
        lambda screen: monitor_matches(swapped, screen, RIGHT_MONITOR),
    )
    press_keys(KEY_LEFT_CTRL, KEY_LEFT_ALT, KEY_RIGHT)
    scenario.wait_for_settled(
        "the swap shortcut puts them back",
        lambda screen: monitor_matches(side_by_side, screen, RIGHT_MONITOR),
    )

    move_pointer(RIGHT_MONITOR_CENTER)
    press_keys(KEY_LEFT_ALT, KEY_RETURN)
    scenario.wait_for_settled(
        "a window that cannot fit shrinks the older windows into miniatures",
        lambda screen: shows_window(screen, RIGHT_MONITOR) and not monitor_matches(side_by_side, screen, RIGHT_MONITOR),
    )
    press_keys(KEY_LEFT_ALT, KEY_Q)
    scenario.wait_for_settled(
        "closing that window grows the miniatures back",
        lambda screen: monitor_matches(side_by_side, screen, RIGHT_MONITOR),
    )

    check_theme_cursor(scenario)
    check_custom_shortcut(scenario)
    check_media_keys(scenario)
    check_screen_capture(scenario)
    check_modifier_drag(scenario, side_by_side)
    check_dragging_between_workspaces(scenario, side_by_side)
    check_dragging_the_divider_of_tiled_windows(scenario, side_by_side)
    check_modifier_resize(scenario)
    check_resize_from_the_window_edge(scenario)
    check_session_lock(scenario, compositor)
    move_pointer(LEFT_MONITOR_CENTER)
    check_typing_survives_a_super_chord()
    check_input_method(scenario)
    check_pointer_lock(scenario)
    check_fullscreen_scaling(scenario)
    check_client_side_decorations(scenario)
    check_shortcut_inhibition(scenario)
    check_clipboard_manager_access()
    check_idle_notification()
    check_apps_hold_off_idle_over_dbus()

    press_keys(KEY_LEFT_ALT, KEY_Q)
    scenario.wait_for_settled(
        "closing the focused calculator gives the editor its size back",
        lambda screen: shows_wallpaper(screen, LEFT_MONITOR) and monitor_matches(editor, screen, RIGHT_MONITOR),
    )

    press_keys(KEY_LEFT_ALT, KEY_Q)
    scenario.wait_for_settled(
        "both monitors show the wallpaper once every window is closed",
        lambda screen: shows_wallpaper(screen, LEFT_MONITOR) and shows_wallpaper(screen, RIGHT_MONITOR),
    )

    move_pointer(RIGHT_MONITOR_CENTER)
    press_keys(KEY_LEFT_ALT, KEY_RETURN)
    check_new_window_grows_out_of_nothing(scenario)
    scenario.wait_for_settled("a new editor opens alone on the right monitor", lambda screen: shows_window(screen, RIGHT_MONITOR))
    check_cancelled_drag_glides_back(scenario)
    check_resize_reflows_live(scenario, dragged_from_the_left=True)
    check_resize_reflows_live(scenario, dragged_from_the_left=False)
    check_drag_past_minimum_springs_back(scenario)
    check_closing_window_shrinks_back_into_nothing(scenario)
    scenario.wait_for_settled("closing the new editor leaves the right monitor empty", lambda screen: shows_wallpaper(screen, RIGHT_MONITOR))

    press_keys(KEY_LEFT_ALT, KEY_LEFT_SHIFT, KEY_E)
    exit_status = compositor.wait(timeout=STEP_TIMEOUT_SECONDS)
    if exit_status != 0:
        raise RuntimeError(f"the compositor exited with status {exit_status}")
    print("ok: the quit key exits the compositor with status 0", flush=True)


def run_live_layout_scenario(scenario: Scenario, compositor: subprocess.Popen) -> None:
    move_pointer(LEFT_MONITOR_CENTER)
    fill_host_with_compositor_window()
    scenario.wait_for_settled("the calculator is ready on the left", lambda screen: shows_window(screen, LEFT_MONITOR))
    move_pointer(RIGHT_MONITOR_CENTER)
    press_keys(KEY_LEFT_ALT, KEY_RETURN)
    scenario.wait_for_settled("the editor is ready on the right", lambda screen: shows_window(screen, RIGHT_MONITOR))
    check_resize_reflows_live(scenario, dragged_from_the_left=True)
    check_resize_reflows_live(scenario, dragged_from_the_left=False)
    check_drag_past_minimum_springs_back(scenario)
    move_pointer(LEFT_MONITOR_CENTER)
    send_pointer_button("PRESSED")
    send_pointer_button("RELEASED")
    press_keys(KEY_LEFT_ALT, KEY_LEFT_SHIFT, KEY_RIGHT)
    before = scenario.wait_for_settled("the calculator joins the editor", lambda screen: shows_wallpaper(screen, LEFT_MONITOR))
    calculator = calculator_bounds_in_mosaic(before)
    editor = window_bounds(before, RIGHT_MONITOR_LEFT_HALF)
    grab_point = center_of(calculator)
    move_pointer(grab_point)
    send_key(KEY_LEFT_ALT, "PRESSED")
    send_pointer_button("PRESSED")
    move_pointer_in_steps(grab_point, center_of(editor))
    sample = (
        calculator[2] - CALCULATOR_EQUALS_BUTTON_SAMPLE_INSET[0],
        calculator[3] - CALCULATOR_EQUALS_BUTTON_SAMPLE_INSET[1],
    )
    if min(before.getpixel(sample)) >= FILLED_CONTENT_MINIMUM_CHANNEL:
        raise RuntimeError("the neighbour sample did not start on the calculator equals button")
    held = scenario.wait_for_settled(
        "the editor moves into the calculator's place before release",
        lambda screen: min(screen.getpixel(sample)) >= FILLED_CONTENT_MINIMUM_CHANNEL,
    )
    send_pointer_button("RELEASED")
    send_key(KEY_LEFT_ALT, "RELEASED")
    move_pointer(LEFT_MONITOR_CENTER)
    scenario.wait_for_settled(
        "dropping keeps the neighbour in the position already shown",
        lambda screen: monitor_matches(held, screen, RIGHT_MONITOR_RIGHT_HALF),
    )
    before_resize = capture_screen(scenario.work_directory)
    neighbour_before = window_bounds(before_resize, RIGHT_MONITOR_LEFT_HALF)
    editor_before = window_bounds(before_resize, RIGHT_MONITOR_RIGHT_HALF)
    grab_point = (editor_before[0] + FILLED_CONTENT_SAMPLE_INSET_PIXELS, center_of(editor_before)[1])
    resize_to = (grab_point[0] - LIVE_RESIZE_DISTANCE_PIXELS, grab_point[1])
    move_pointer(grab_point)
    send_key(KEY_LEFT_ALT, "PRESSED")
    send_pointer_button("PRESSED", CLUTTER_SECONDARY_BUTTON)
    move_pointer_in_steps(grab_point, resize_to)

    def neighbour_has_reflowed(screen: Image.Image) -> bool:
        neighbour = window_bounds_without_cursor(screen, RIGHT_MONITOR_LEFT_HALF, resize_to)
        return neighbour is not None and abs(neighbour[0] - neighbour_before[0]) > SAME_LENGTH_TOLERANCE_PIXELS

    held_resize = scenario.wait_for_settled("resizing repositions the neighbour before release", neighbour_has_reflowed)
    send_pointer_button("RELEASED", CLUTTER_SECONDARY_BUTTON)
    send_key(KEY_LEFT_ALT, "RELEASED")
    move_pointer(LEFT_MONITOR_CENTER)
    released_resize = scenario.wait_for_settled("release keeps the neighbour's live layout", neighbour_has_reflowed)
    neighbour_held = window_bounds_without_cursor(held_resize, RIGHT_MONITOR_LEFT_HALF, resize_to)
    neighbour_released = window_bounds(released_resize, RIGHT_MONITOR_LEFT_HALF)
    if any(not nearly_equal(before, after) for before, after in zip(neighbour_held, neighbour_released)):
        raise RuntimeError("the neighbour moved after releasing the resize button")
    press_keys(KEY_LEFT_ALT, KEY_LEFT_SHIFT, KEY_E)
    compositor.wait(timeout=STEP_TIMEOUT_SECONDS)


def environment_isolated_from_the_running_session(work_directory: Path) -> dict[str, str]:
    private_runtime_directory = work_directory / "runtime"
    private_runtime_directory.mkdir(mode=PRIVATE_RUNTIME_DIRECTORY_MODE)
    python_user_packages = site.getusersitepackages()
    inherited_environment = {
        key: value for key, value in os.environ.items() if key not in ("WAYLAND_DISPLAY", "DISPLAY", "LD_LIBRARY_PATH")
    }
    # Services on the private bus inherit the bus's environment, not the test's,
    # so all of this has to be set before the bus starts.
    return inherited_environment | {
        PRIVATE_WORK_DIRECTORY_VARIABLE: str(work_directory),
        "HOME": str(work_directory / "home"),
        "PYTHONPATH": python_user_packages,
        "ASTAL_PREFIX": inherited_environment.get("ASTAL_PREFIX", str(Path.home() / ".local")),
        "XDG_CONFIG_HOME": str(work_directory / "config"),
        "XDG_CACHE_HOME": str(work_directory / "cache"),
        "XDG_DATA_HOME": str(work_directory / "data"),
        "XDG_STATE_HOME": str(work_directory / "state"),
        "XDG_RUNTIME_DIR": str(private_runtime_directory),
        "GSETTINGS_BACKEND": "keyfile",
    }


def run_on_private_bus() -> int:
    shutil.rmtree(ARTIFACTS_DIRECTORY, ignore_errors=True)
    ARTIFACTS_DIRECTORY.mkdir(parents=True)

    work_directory = Path(os.environ[PRIVATE_WORK_DIRECTORY_VARIABLE])
    wallpaper_path = work_directory / "wallpaper.png"
    write_wallpaper_wider_than_display(wallpaper_path)
    settings_directory = work_directory / "config/glib-2.0/settings"
    settings_directory.mkdir(parents=True)
    (settings_directory / "keyfile").write_text(f"""
[org/gnome/desktop/background]
picture-uri='file://{wallpaper_path}'

[org/gnome/mutter]
overlay-key=''

[org/gnome/desktop/interface]
enable-animations=false

[org/gnome/shell]
welcome-dialog-last-shown-version='{NEVER_SHOW_WELCOME_DIALOG_VERSION}'

[org/gnome/desktop/wm/keybindings]
switch-to-workspace-left=@as []
switch-to-workspace-right=@as []
switch-to-workspace-up=@as []
switch-to-workspace-down=@as []
cycle-windows=@as []
cycle-windows-backward=@as []
cycle-group=@as []
cycle-group-backward=@as []
switch-applications=@as []
switch-windows=@as []

[org/gnome/settings-daemon/plugins/media-keys]
custom-keybindings=['{EDITOR_SHORTCUT_PATH}']

[{EDITOR_SHORTCUT_PATH.strip("/")}]
binding='<Super>Return'
command='{EDITOR_COMMAND}'
""")

    bind_custom_shortcut(work_directory / CUSTOM_SHORTCUT_MARKER_NAME)
    fake_media_commands = install_fake_media_commands(work_directory)
    isolated_environment = dict(os.environ) | {"PATH": f"{fake_media_commands}:{os.environ['PATH']}"}
    with (ARTIFACTS_DIRECTORY / "host-shell.log").open("w") as host_log, (
        ARTIFACTS_DIRECTORY / "compositor.log"
    ).open("w") as compositor_log:
        host_shell = subprocess.Popen(
            [
                "gnome-shell",
                "--headless",
                "--unsafe-mode",
                "--virtual-monitor",
                f"{HOST_WIDTH}x{HOST_HEIGHT}",
                "--wayland-display",
                HOST_WAYLAND_DISPLAY,
            ],
            env=isolated_environment,
            stdout=host_log,
            stderr=host_log,
        )
        compositor = None
        try:
            wait_for_host_shell()
            compositor = subprocess.Popen(
                [str(COMPOSITOR_BINARY), "--window", "--monitors", str(MONITOR_COUNT), *scale_arguments(), "--", "gnome-calculator"],
                env=isolated_environment
                | {
                    "WAYLAND_DISPLAY": HOST_WAYLAND_DISPLAY,
                    "GTK_A11Y": "none",
                    "XKB_DEFAULT_LAYOUT": "us,ru",
                    "GDK_DEBUG": "no-portals",
                    "XDG_SESSION_ID": "",
                },
                stdout=compositor_log,
                stderr=compositor_log,
            )
            scenario_runner = run_live_layout_scenario if "--live-layout" in sys.argv else run_scenario
            if "--presentation" in sys.argv:
                from presentation_e2e import run_scenario as scenario_runner
            if "--activation" in sys.argv:
                from activation_e2e import run_scenario as scenario_runner
            if "--surface-protocols" in sys.argv:
                from surface_protocols_e2e import run_scenario as scenario_runner
            if "--window-protocols" in sys.argv:
                from window_protocols_e2e import run_scenario as scenario_runner
            if "--virtual-pointer" in sys.argv:
                from virtual_pointer_e2e import run_scenario as scenario_runner
            if "--dash" in sys.argv:
                from dash_e2e import run_scenario as scenario_runner
            if "--crash-recovery" in sys.argv:
                from crash_recovery_e2e import run_scenario as scenario_runner
            if "--restart" in sys.argv:
                from restart_e2e import run_scenario as scenario_runner
            if "--app-grid" in sys.argv:
                from app_grid_e2e import run_scenario as scenario_runner
            if "--overview-windows" in sys.argv:
                from overview_windows_e2e import run_scenario as scenario_runner
            if "--alt-tab" in sys.argv:
                from alt_tab_e2e import run_scenario as scenario_runner
            if "--hidpi" in sys.argv:
                from hidpi_e2e import run_scenario as scenario_runner
            if "--wallpaper" in sys.argv:
                from wallpaper_e2e import run_scenario as scenario_runner
            if "--pointer-jiggle" in sys.argv:
                from pointer_jiggle_e2e import run_scenario as scenario_runner
            if "--popup-grab" in sys.argv:
                from popup_grab_e2e import run_scenario as scenario_runner
            if "--quick-settings" in sys.argv:
                from quick_settings_e2e import run_scenario as scenario_runner
            if "--replay-toggle" in sys.argv:
                from replay_toggle_e2e import run_scenario as scenario_runner
            scenario_runner(Scenario(work_directory), compositor)
        except (TimeoutError, RuntimeError, subprocess.TimeoutExpired) as failure:
            print(f"FAILED: {failure}", file=sys.stderr)
            return 1
        finally:
            if compositor is not None and compositor.poll() is None:
                compositor.terminate()
            host_shell.terminate()
            host_shell.wait()
    print(f"screenshots and logs are in {ARTIFACTS_DIRECTORY}")
    return 0


def main() -> int:
    if not COMPOSITOR_BINARY.exists():
        print(f"build the compositor first: {COMPOSITOR_BINARY} is missing", file=sys.stderr)
        return 1
    if PRIVATE_WORK_DIRECTORY_VARIABLE in os.environ:
        return run_on_private_bus()
    with tempfile.TemporaryDirectory(prefix="champ-de-mars-nested-e2e-", ignore_cleanup_errors=True) as work_directory_name:
        return subprocess.run(
            ["dbus-run-session", "--", sys.executable, __file__, *sys.argv[1:]],
            env=environment_isolated_from_the_running_session(Path(work_directory_name)),
        ).returncode


if __name__ == "__main__":
    sys.exit(main())
