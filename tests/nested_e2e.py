#!/usr/bin/env python3
import os
import shutil
import subprocess
import sys
import tempfile
import time
from pathlib import Path

sys.dont_write_bytecode = True

from PIL import Image, ImageChops

from session_e2e import BACKGROUND_PIXEL, write_wallpaper_wider_than_display

REPOSITORY_ROOT = Path(__file__).resolve().parent.parent
COMPOSITOR_BINARY = REPOSITORY_ROOT / "target" / "release" / "champ-de-mars"
ARTIFACTS_DIRECTORY = REPOSITORY_ROOT / "target" / "nested-e2e"
PRIVATE_BUS_MARKER = "CHAMP_DE_MARS_E2E_ON_PRIVATE_BUS"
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
RIGHT_MONITOR_LEFT_HALF = (MONITOR_WIDTH, 0, MONITOR_WIDTH + MONITOR_WIDTH // 2, HOST_HEIGHT)
RIGHT_MONITOR_RIGHT_HALF = (MONITOR_WIDTH + MONITOR_WIDTH // 2, 0, HOST_WIDTH, HOST_HEIGHT)
EMPTY_HEADER_BAR_SPOT_OF_TILED_CALCULATOR = (MONITOR_WIDTH + 120, 30)
RIGHT_EDGE_OF_RIGHT_MONITOR = (HOST_WIDTH - 4, HOST_HEIGHT // 2)
EMPTY_HEADER_BAR_SPOT_OF_MOSAIC_CALCULATOR = (1340, 115)
CENTER_OF_MOSAIC_EDITOR = (1016, 400)
DRAG_STEP_COUNT = 8

WALLPAPER_COLOR_TOLERANCE = 1
WALLPAPER_MINIMUM_RATIO = 0.97
WINDOW_MAXIMUM_WALLPAPER_RATIO = 0.05
SAME_WINDOW_ALLOWING_DIMMED_HEADER_MAXIMUM_DIFFERENCE_RATIO = 0.10
SETTLED_ALLOWING_TEXT_CURSOR_BLINK_MAXIMUM_DIFFERENCE_RATIO = 0.001

STEP_TIMEOUT_SECONDS = 20
POLL_INTERVAL_SECONDS = 0.2
NO_WORKSPACE_CHANGE_SETTLE_SECONDS = 1.0
KEY_EVENT_GAP_SECONDS = 0.05
POINTER_MOTIONS_UNTIL_HOST_APPLIES_BOTH_AXES = 2

KEY_RETURN = 28
KEY_LEFT_CTRL = 29
KEY_LEFT = 105
KEY_UP = 103
KEY_DOWN = 108
CLUTTER_PRIMARY_BUTTON = 1
KEY_LEFT_SHIFT = 42
KEY_LEFT_ALT = 56
KEY_Q = 16
KEY_E = 18
KEY_PAGE_UP = 104
KEY_RIGHT = 106
KEY_PAGE_DOWN = 109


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
            shell_eval("Main.overview.hide()")
            break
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


def send_pointer_button(state: str) -> None:
    shell_eval(f"e2ePointer.notify_button(e2eClutter.CURRENT_TIME, {CLUTTER_PRIMARY_BUTTON}, e2eClutter.ButtonState.{state})")
    time.sleep(KEY_EVENT_GAP_SECONDS)


def drag_pointer(start: tuple[int, int], end: tuple[int, int]) -> None:
    move_pointer(start)
    send_pointer_button("PRESSED")
    for step in range(1, DRAG_STEP_COUNT + 1):
        x = start[0] + (end[0] - start[0]) * step // DRAG_STEP_COUNT
        y = start[1] + (end[1] - start[1]) * step // DRAG_STEP_COUNT
        shell_eval(f"e2ePointer.notify_absolute_motion(e2eClutter.CURRENT_TIME, {x}, {y})")
        time.sleep(KEY_EVENT_GAP_SECONDS)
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


def is_filled_by_window(screen: Image.Image, area: tuple[int, int, int, int]) -> bool:
    return wallpaper_ratio(screen, area) <= WINDOW_MAXIMUM_WALLPAPER_RATIO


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


def run_scenario(scenario: Scenario, compositor: subprocess.Popen) -> None:
    fill_host_with_compositor_window()

    both_monitors = scenario.wait_for_settled(
        "the calculator opens on the left monitor and the right shows the wallpaper",
        lambda screen: shows_window(screen, LEFT_MONITOR) and shows_wallpaper(screen, RIGHT_MONITOR),
    )
    calculator = both_monitors

    move_pointer(RIGHT_MONITOR_CENTER)
    press_keys(KEY_LEFT_ALT, KEY_RETURN)
    both_monitors = scenario.wait_for_settled(
        "a new window opens on the monitor under the pointer",
        lambda screen: shows_window(screen, LEFT_MONITOR) and shows_window(screen, RIGHT_MONITOR),
    )
    editor = both_monitors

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
        "maximizing fills the right monitor from a workspace of its own",
        lambda screen: is_filled_by_window(screen, RIGHT_MONITOR) and shows_wallpaper(screen, LEFT_MONITOR),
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
    scenario.wait_for_settled(
        "the tile shortcut fills the left half of the monitor",
        lambda screen: is_filled_by_window(screen, RIGHT_MONITOR_LEFT_HALF),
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
    overflowed = scenario.wait_for_settled(
        "a window that cannot fit overflows to a new workspace",
        lambda screen: shows_window(screen, RIGHT_MONITOR) and not monitor_matches(side_by_side, screen, RIGHT_MONITOR),
    )
    press_keys(KEY_LEFT_ALT, KEY_PAGE_UP)
    scenario.wait_for_settled(
        "the full workspace is unchanged behind it",
        lambda screen: monitor_matches(side_by_side, screen, RIGHT_MONITOR)
        and not monitor_matches(overflowed, screen, RIGHT_MONITOR),
    )
    press_keys(KEY_LEFT_ALT, KEY_PAGE_DOWN)
    scenario.wait_for_settled(
        "the overflowed window waits on the next workspace",
        lambda screen: monitor_matches(overflowed, screen, RIGHT_MONITOR),
    )
    press_keys(KEY_LEFT_ALT, KEY_Q)
    scenario.wait_for_settled(
        "closing the overflowed window empties its workspace",
        lambda screen: shows_wallpaper(screen, RIGHT_MONITOR),
    )
    press_keys(KEY_LEFT_ALT, KEY_PAGE_UP)
    scenario.wait_for_settled(
        "going back shows the mosaic again",
        lambda screen: monitor_matches(side_by_side, screen, RIGHT_MONITOR),
    )
    move_pointer(LEFT_MONITOR_CENTER)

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

    press_keys(KEY_LEFT_ALT, KEY_LEFT_SHIFT, KEY_E)
    exit_status = compositor.wait(timeout=STEP_TIMEOUT_SECONDS)
    if exit_status != 0:
        raise RuntimeError(f"the compositor exited with status {exit_status}")
    print("ok: the quit key exits the compositor with status 0", flush=True)


def run_on_private_bus() -> int:
    shutil.rmtree(ARTIFACTS_DIRECTORY, ignore_errors=True)
    ARTIFACTS_DIRECTORY.mkdir(parents=True)

    with tempfile.TemporaryDirectory(prefix="champ-de-mars-nested-e2e-", ignore_cleanup_errors=True) as work_directory_name:
        work_directory = Path(work_directory_name)
        wallpaper_path = work_directory / "wallpaper.png"
        write_wallpaper_wider_than_display(wallpaper_path)
        private_runtime_directory = work_directory / "runtime"
        private_runtime_directory.mkdir(mode=PRIVATE_RUNTIME_DIRECTORY_MODE)
        settings_directory = work_directory / "config/glib-2.0/settings"
        settings_directory.mkdir(parents=True)
        (settings_directory / "keyfile").write_text(f"""
[org/gnome/desktop/background]
picture-uri='file://{wallpaper_path}'

[org/gnome/desktop/interface]
enable-animations=false

[org/gnome/shell]
welcome-dialog-last-shown-version='{NEVER_SHOW_WELCOME_DIALOG_VERSION}'

[org/gnome/desktop/wm/keybindings]
switch-to-workspace-left=@as []
switch-to-workspace-right=@as []
switch-to-workspace-up=@as []
switch-to-workspace-down=@as []
""")

        isolated_environment = {
            key: value for key, value in os.environ.items() if key not in ("WAYLAND_DISPLAY", "DISPLAY")
        } | {
            "XDG_CONFIG_HOME": str(work_directory / "config"),
            "XDG_CACHE_HOME": str(work_directory / "cache"),
            "XDG_DATA_HOME": str(work_directory / "data"),
            "XDG_RUNTIME_DIR": str(private_runtime_directory),
            "GSETTINGS_BACKEND": "keyfile",
        }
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
                    [str(COMPOSITOR_BINARY), "--window", "--monitors", str(MONITOR_COUNT), "--", "gnome-calculator"],
                    env=isolated_environment
                    | {
                        "WAYLAND_DISPLAY": HOST_WAYLAND_DISPLAY,
                        "GTK_A11Y": "none",
                        "TERMINAL": EDITOR_COMMAND,
                        "XKB_DEFAULT_LAYOUT": "us",
                    },
                    stdout=compositor_log,
                    stderr=compositor_log,
                )
                run_scenario(Scenario(work_directory), compositor)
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
    if PRIVATE_BUS_MARKER in os.environ:
        return run_on_private_bus()
    os.environ[PRIVATE_BUS_MARKER] = "1"
    os.execvp("dbus-run-session", ["dbus-run-session", "--", sys.executable, __file__])


if __name__ == "__main__":
    sys.exit(main())
