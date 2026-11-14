import os
import subprocess
from pathlib import Path

import dash_e2e
import nested_e2e as desktop
import overview_windows_e2e
from PIL import Image

TEST_APP_DESKTOP_FILE = "champ-de-mars-e2e-editor.desktop"
TEST_APP_FIRST_IN_THE_GRID = f"[{{'{TEST_APP_DESKTOP_FILE}': <{{'position': <0>}}>, 'Utilities': <{{'position': <1>}}>}}]"
SECOND_GRID_CELL_ICON = (243, 266)
FOLDER_POPUP_BACKGROUND = (0x38, 0x38, 0x3B)
FOLDER_POPUP_SAMPLE = (400, 760)
OUTSIDE_THE_FOLDER_POPUP = (20, 400)
LIBRARY_TILE_INSET_FROM_THE_DASH_END = 38
FIRST_GRID_CELL_ICON = (138, 266)
ICON_CROP_RADIUS = 16
CALCULATOR_IN_THE_WORKSPACE_STRIP = (400, 130)
EDITOR_ICON_PENCIL_MINIMUM_RED = 200
EDITOR_ICON_PENCIL_GREEN_RANGE = range(60, 170)
EDITOR_ICON_PENCIL_MAXIMUM_BLUE = 90
SECOND_WINDOW_MINIMUM_COVERED_RATIO = 0.05
KEY_A = 30


def shows_editor_icon_pencil(crop: Image.Image) -> bool:
    return any(
        red >= EDITOR_ICON_PENCIL_MINIMUM_RED and green in EDITOR_ICON_PENCIL_GREEN_RANGE and blue <= EDITOR_ICON_PENCIL_MAXIMUM_BLUE
        for red, green, blue in crop.get_flattened_data()
    )


def first_cell_shows_the_test_app(screen: Image.Image) -> bool:
    x, y = FIRST_GRID_CELL_ICON
    return shows_editor_icon_pencil(screen.crop((x - ICON_CROP_RADIUS, y - ICON_CROP_RADIUS, x + ICON_CROP_RADIUS, y + ICON_CROP_RADIUS)))


def workspaces_are_a_strip(screen: Image.Image) -> bool:
    return not overview_windows_e2e.is_wallpaper(screen.getpixel(CALCULATOR_IN_THE_WORKSPACE_STRIP))


def shows_the_app_grid(screen: Image.Image) -> bool:
    return first_cell_shows_the_test_app(screen) and workspaces_are_a_strip(screen)


def shows_folder_popup(screen: Image.Image) -> bool:
    return screen.getpixel(FOLDER_POPUP_SAMPLE) == FOLDER_POPUP_BACKGROUND


def run_scenario(scenario: desktop.Scenario, compositor: subprocess.Popen) -> None:
    applications_directory = Path(os.environ["XDG_DATA_HOME"]) / "applications"
    applications_directory.mkdir(parents=True, exist_ok=True)
    (applications_directory / TEST_APP_DESKTOP_FILE).write_text(dash_e2e.FAVORITE_DESKTOP_ENTRY)
    desktop.set_setting("org.gnome.shell", "app-picker-layout", TEST_APP_FIRST_IN_THE_GRID)
    desktop.move_pointer(desktop.LEFT_MONITOR_CENTER)
    desktop.fill_host_with_compositor_window()
    calculator_alone = scenario.wait_for_settled(
        "the calculator opens", lambda screen: desktop.shows_window(screen, desktop.LEFT_MONITOR)
    )

    left, top, right, bottom = dash_e2e.open_overview_with_dash(scenario, "the overview opens with the dash")
    dash_e2e.click((right - LIBRARY_TILE_INSET_FROM_THE_DASH_END, (top + bottom) // 2))
    scenario.wait_for_settled(
        "the library tile at the end of the dash opens the app grid below a strip of workspaces",
        shows_the_app_grid,
    )

    desktop.move_pointer(FIRST_GRID_CELL_ICON)
    desktop.scroll("DOWN")
    scenario.wait_for_settled(
        "scrolling down over the grid turns to its next page",
        lambda screen: workspaces_are_a_strip(screen) and not first_cell_shows_the_test_app(screen),
    )
    desktop.scroll("UP")
    scenario.wait_for_settled("scrolling up turns back to the first page", shows_the_app_grid)

    dash_e2e.click(SECOND_GRID_CELL_ICON)
    scenario.wait_for_settled("clicking a folder opens its apps in a dialog over the grid", shows_folder_popup)
    desktop.press_keys(desktop.KEY_ESCAPE)
    scenario.wait_for_settled(
        "Escape closes the folder and leaves the grid open",
        lambda screen: shows_the_app_grid(screen) and not shows_folder_popup(screen),
    )
    dash_e2e.click(SECOND_GRID_CELL_ICON)
    scenario.wait_for_settled("the folder opens again", shows_folder_popup)
    dash_e2e.click(OUTSIDE_THE_FOLDER_POPUP)
    scenario.wait_for_settled(
        "clicking outside the folder closes it and leaves the grid open",
        lambda screen: shows_the_app_grid(screen) and not shows_folder_popup(screen),
    )

    desktop.press_keys(desktop.KEY_ESCAPE)
    scenario.wait_for_settled(
        "Escape goes back from the app grid to the overview",
        lambda screen: not first_cell_shows_the_test_app(screen)
        and len(overview_windows_e2e.thumbnails(screen)) == 1
        and not workspaces_are_a_strip(screen),
    )
    desktop.press_keys(desktop.KEY_ESCAPE)
    scenario.wait_for_settled(
        "Escape again leaves the overview",
        lambda screen: desktop.monitor_matches(calculator_alone, screen, desktop.LEFT_MONITOR),
    )

    desktop.press_keys(desktop.KEY_LEFT_ALT, KEY_A)
    scenario.wait_for_settled("Mod+A opens the app grid straight from the desktop", shows_the_app_grid)
    dash_e2e.click(FIRST_GRID_CELL_ICON)
    scenario.wait_for_settled(
        "clicking an app in the grid starts it beside the calculator and leaves the overview",
        lambda screen: not first_cell_shows_the_test_app(screen)
        and desktop.wallpaper_ratio(calculator_alone, desktop.LEFT_MONITOR) - desktop.wallpaper_ratio(screen, desktop.LEFT_MONITOR)
        > SECOND_WINDOW_MINIMUM_COVERED_RATIO,
    )
