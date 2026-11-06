import os
import subprocess
import sys
import tempfile
import time
from pathlib import Path

sys.dont_write_bytecode = True

from PIL import Image

import nested_e2e as desktop

ARTIFACTS_DIRECTORY = desktop.REPOSITORY_ROOT / "target" / "dock-e2e"
DOCK_SEARCH_HEIGHT_PIXELS = 110
DOCK_MAXIMUM_BACKGROUND_CHANNEL = 150
DOCK_BACKGROUND_CHANNEL_DIFFERENCE = 10
DOCK_MINIMUM_WIDTH_PIXELS = 80
DOCK_ICON_COUNT = 2
HIDDEN_DOCK_CLICK_SETTLE_SECONDS = 1


def dock_bounds(screen: Image.Image, monitor: tuple[int, int, int, int]) -> tuple[int, int, int, int] | None:
    area = (monitor[0], monitor[3] - DOCK_SEARCH_HEIGHT_PIXELS, monitor[2], monitor[3])
    crop = screen.crop(area)
    mask = Image.new("L", crop.size)
    mask.putdata([
        255 if max(pixel) < DOCK_MAXIMUM_BACKGROUND_CHANNEL
        and max(pixel) - min(pixel) < DOCK_BACKGROUND_CHANNEL_DIFFERENCE else 0
        for pixel in crop.get_flattened_data()
    ])
    bounds = mask.getbbox()
    if bounds is None or bounds[2] - bounds[0] < DOCK_MINIMUM_WIDTH_PIXELS:
        return None
    return (bounds[0] + area[0], bounds[1] + area[1], bounds[2] + area[0], bounds[3] + area[1])


def dock_is_hidden(screen: Image.Image) -> bool:
    return dock_bounds(screen, desktop.LEFT_MONITOR) is None and dock_bounds(screen, desktop.RIGHT_MONITOR) is None


def click_icon(bounds: tuple[int, int, int, int], index: int) -> tuple[int, int]:
    icon_width = (bounds[2] - bounds[0]) / DOCK_ICON_COUNT
    location = (round(bounds[0] + icon_width * (index + 0.5)), (bounds[1] + bounds[3]) // 2)
    desktop.move_pointer(location)
    desktop.send_pointer_button("PRESSED")
    desktop.send_pointer_button("RELEASED")
    return location


def open_overview(scenario: desktop.Scenario) -> Image.Image:
    desktop.press_keys(desktop.KEY_LEFT_ALT, desktop.KEY_O)
    return scenario.wait_for_settled(
        "the overview shows the dock on both monitors",
        lambda screen: dock_bounds(screen, desktop.LEFT_MONITOR) is not None
        and dock_bounds(screen, desktop.RIGHT_MONITOR) is not None,
    )


def run_scenario(scenario: desktop.Scenario, compositor: subprocess.Popen) -> None:
    desktop.move_pointer(desktop.LEFT_MONITOR_CENTER)
    desktop.fill_host_with_compositor_window()
    scenario.wait_for_settled(
        "the calculator opens with no dock on the desktop",
        lambda screen: desktop.shows_window(screen, desktop.LEFT_MONITOR) and dock_is_hidden(screen),
    )
    overview = open_overview(scenario)
    desktop.move_pointer(desktop.RIGHT_MONITOR_CENTER)
    editor_icon = click_icon(dock_bounds(overview, desktop.RIGHT_MONITOR), 1)
    editor_screen = scenario.wait_for_settled(
        "clicking the editor pin launches it and closes the overview",
        lambda screen: desktop.shows_window(screen, desktop.RIGHT_MONITOR) and dock_is_hidden(screen),
    )
    desktop.press_keys(desktop.KEY_LEFT_ALT, desktop.KEY_PAGE_DOWN)
    scenario.wait_for_settled(
        "the editor is on another workspace",
        lambda screen: desktop.shows_wallpaper(screen, desktop.RIGHT_MONITOR) and dock_is_hidden(screen),
    )
    overview = open_overview(scenario)
    click_icon(dock_bounds(overview, desktop.RIGHT_MONITOR), 1)
    scenario.wait_for_settled(
        "clicking the running editor returns to its workspace and closes the overview",
        lambda screen: desktop.monitor_matches(editor_screen, screen, desktop.RIGHT_MONITOR) and dock_is_hidden(screen),
    )
    desktop.press_keys(desktop.KEY_LEFT_ALT, desktop.KEY_Q)
    scenario.wait_for_settled("the editor closes", lambda screen: desktop.shows_wallpaper(screen, desktop.RIGHT_MONITOR))
    desktop.move_pointer(editor_icon)
    desktop.send_pointer_button("PRESSED")
    desktop.send_pointer_button("RELEASED")
    time.sleep(HIDDEN_DOCK_CLICK_SETTLE_SECONDS)
    scenario.wait_for_settled(
        "the hidden dock does not intercept clicks or launch applications",
        lambda screen: desktop.shows_wallpaper(screen, desktop.RIGHT_MONITOR) and dock_is_hidden(screen),
    )
    overview = open_overview(scenario)
    click_icon(dock_bounds(overview, desktop.RIGHT_MONITOR), 0)
    scenario.wait_for_settled("the running calculator closes the overview", dock_is_hidden)
    desktop.press_keys(desktop.KEY_LEFT_ALT, desktop.KEY_LEFT_SHIFT, desktop.KEY_RIGHT)
    scenario.wait_for_settled(
        "the dock focused the calculator on the other monitor",
        lambda screen: desktop.shows_wallpaper(screen, desktop.LEFT_MONITOR)
        and desktop.shows_window(screen, desktop.RIGHT_MONITOR) and dock_is_hidden(screen),
    )
    open_overview(scenario)
    desktop.press_keys(desktop.KEY_ESCAPE)
    scenario.wait_for_settled("Escape hides the dock with the overview", dock_is_hidden)
    desktop.check_sandboxed_clients_are_denied()
    desktop.press_keys(desktop.KEY_LEFT_ALT, desktop.KEY_LEFT_SHIFT, desktop.KEY_E)
    exit_status = compositor.wait(timeout=desktop.STEP_TIMEOUT_SECONDS)
    if exit_status != 0:
        raise RuntimeError(f"the compositor exited with status {exit_status}")


def run_on_private_bus() -> int:
    ARTIFACTS_DIRECTORY.mkdir(parents=True, exist_ok=True)
    for previous_screenshot in ARTIFACTS_DIRECTORY.glob("*.png"):
        previous_screenshot.unlink()
    desktop.ARTIFACTS_DIRECTORY = ARTIFACTS_DIRECTORY
    work_directory = Path(os.environ[desktop.PRIVATE_WORK_DIRECTORY_VARIABLE])
    wallpaper = work_directory / "wallpaper.png"
    desktop.write_wallpaper_wider_than_display(wallpaper)
    settings_directory = work_directory / "config/glib-2.0/settings"
    settings_directory.mkdir(parents=True)
    (settings_directory / "keyfile").write_text(f"""
[org/gnome/desktop/background]
picture-uri='file://{wallpaper}'

[org/gnome/desktop/interface]
enable-animations=false

[org/gnome/shell]
welcome-dialog-last-shown-version='{desktop.NEVER_SHOW_WELCOME_DIALOG_VERSION}'
favorite-apps=['org.gnome.Calculator.desktop', 'org.gnome.TextEditor.desktop']
""")
    with (ARTIFACTS_DIRECTORY / "host-shell.log").open("w") as host_log, (
        ARTIFACTS_DIRECTORY / "compositor.log"
    ).open("w") as compositor_log:
        host = subprocess.Popen([
            "gnome-shell", "--headless", "--unsafe-mode", "--virtual-monitor",
            f"{desktop.HOST_WIDTH}x{desktop.HOST_HEIGHT}", "--wayland-display", desktop.HOST_WAYLAND_DISPLAY,
        ], stdout=host_log, stderr=host_log)
        compositor = None
        try:
            desktop.wait_for_host_shell()
            compositor = subprocess.Popen([
                str(desktop.COMPOSITOR_BINARY), "--window", "--monitors", str(desktop.MONITOR_COUNT),
                "--", "gnome-calculator",
            ], env=dict(os.environ) | {
                "WAYLAND_DISPLAY": desktop.HOST_WAYLAND_DISPLAY,
                "GTK_A11Y": "none", "GDK_DEBUG": "no-portals", "XDG_SESSION_ID": "",
                "XKB_DEFAULT_LAYOUT": "us", "XKB_DEFAULT_VARIANT": "",
            }, stdout=compositor_log, stderr=compositor_log)
            run_scenario(desktop.Scenario(work_directory), compositor)
        except (TimeoutError, RuntimeError, subprocess.TimeoutExpired) as error:
            print(f"FAILED: {error}", file=sys.stderr)
            return 1
        finally:
            if compositor is not None and compositor.poll() is None:
                compositor.terminate()
                compositor.wait(timeout=desktop.STEP_TIMEOUT_SECONDS)
            host.terminate()
            host.wait(timeout=desktop.STEP_TIMEOUT_SECONDS)
    return 0


def main() -> int:
    if desktop.PRIVATE_WORK_DIRECTORY_VARIABLE in os.environ:
        return run_on_private_bus()
    with tempfile.TemporaryDirectory(prefix="champ-de-mars-dock-e2e-", ignore_cleanup_errors=True) as work_directory:
        return subprocess.run(
            ["dbus-run-session", "--", sys.executable, __file__],
            env=desktop.environment_isolated_from_the_running_session(Path(work_directory)),
        ).returncode


if __name__ == "__main__":
    sys.exit(main())
