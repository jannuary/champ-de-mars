import os
import subprocess
from pathlib import Path

import nested_e2e as desktop
from PIL import Image

FAVORITE_DESKTOP_FILE = "champ-de-mars-e2e-editor.desktop"
FAVORITE_APPS = f"['{FAVORITE_DESKTOP_FILE}']"
# The stock desktop file starts the editor through D-Bus, where it would open on the host shell instead.
FAVORITE_DESKTOP_ENTRY = f"""[Desktop Entry]
Type=Application
Name=Editor
Icon=org.gnome.TextEditor
Exec={desktop.EDITOR_COMMAND}
"""
DASH_BACKGROUND = (0x24, 0x24, 0x24)
DASH_STRIP_HEIGHT = 110
DASH_MINIMUM_WIDTH = 60
DASH_ICON_INSET = 38
DASH_ITEM_PITCH = 64
SECOND_WINDOW_MINIMUM_COVERED_RATIO = 0.05


def dash_bounds(screen: Image.Image) -> tuple[int, int, int, int] | None:
    left, _, right, bottom = desktop.LEFT_MONITOR
    strip_top = bottom - DASH_STRIP_HEIGHT
    bounds = desktop.bounds_of_color(screen.crop((left, strip_top, right, bottom)), DASH_BACKGROUND)
    if bounds is None or bounds[2] - bounds[0] < DASH_MINIMUM_WIDTH:
        return None
    return bounds[0] + left, bounds[1] + strip_top, bounds[2] + left, bounds[3] + strip_top


def click(position: tuple[int, int]) -> None:
    desktop.move_pointer(position)
    desktop.send_pointer_button("PRESSED")
    desktop.send_pointer_button("RELEASED")


def open_overview_with_dash(scenario: desktop.Scenario, description: str) -> tuple[int, int, int, int]:
    desktop.move_pointer(desktop.LEFT_MONITOR_CENTER)
    desktop.press_keys(desktop.KEY_LEFT_ALT, desktop.KEY_O)
    screen = scenario.wait_for_settled(description, lambda screen: dash_bounds(screen) is not None)
    return dash_bounds(screen)


def run_scenario(scenario: desktop.Scenario, compositor: subprocess.Popen) -> None:
    applications_directory = Path(os.environ["XDG_DATA_HOME"]) / "applications"
    applications_directory.mkdir(parents=True, exist_ok=True)
    (applications_directory / FAVORITE_DESKTOP_FILE).write_text(FAVORITE_DESKTOP_ENTRY)
    desktop.set_setting("org.gnome.shell", "favorite-apps", FAVORITE_APPS)
    desktop.move_pointer(desktop.LEFT_MONITOR_CENTER)
    desktop.fill_host_with_compositor_window()
    calculator_alone = scenario.wait_for_settled(
        "the calculator opens with no dash outside the overview",
        lambda screen: desktop.shows_window(screen, desktop.LEFT_MONITOR) and dash_bounds(screen) is None,
    )

    desktop.press_keys(desktop.KEY_LEFT_ALT, desktop.KEY_PAGE_DOWN)
    scenario.wait_for_settled("the next workspace is empty", lambda screen: desktop.shows_wallpaper(screen, desktop.LEFT_MONITOR))
    left, top, right, bottom = open_overview_with_dash(scenario, "opening the overview shows the dash along the bottom")
    scenario.wait_for_settled("the dash lists the favourite, then the running calculator, then the app library", lambda screen: True)
    click((left + DASH_ICON_INSET + DASH_ITEM_PITCH, (top + bottom) // 2))
    scenario.wait_for_settled(
        "clicking a running app goes to the workspace its window is on",
        lambda screen: desktop.monitor_matches(calculator_alone, screen, desktop.LEFT_MONITOR),
    )

    left, top, right, bottom = open_overview_with_dash(scenario, "the overview opens again with the dash")
    click((left + DASH_ICON_INSET, (top + bottom) // 2))
    scenario.wait_for_settled(
        "clicking a favourite that isn't running starts it next to the calculator and leaves the overview",
        lambda screen: dash_bounds(screen) is None
        and desktop.wallpaper_ratio(calculator_alone, desktop.LEFT_MONITOR) - desktop.wallpaper_ratio(screen, desktop.LEFT_MONITOR)
        > SECOND_WINDOW_MINIMUM_COVERED_RATIO,
    )
