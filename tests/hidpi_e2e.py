import subprocess

import nested_e2e as desktop
from PIL import Image

DISPLAY_SCALE = 2
CALCULATOR_ICON_ORANGE = (255, 120, 0)
ABOVE_THE_DASH = (0, 0, desktop.MONITOR_WIDTH, 600)
CENTERED_TOLERANCE_PIXELS = 40
FROZEN_SCREEN_MAXIMUM_DIFFERENCE_RATIO = 0.05
REGION_ON_THE_CALCULATOR = (60, 300, 360, 500)


def calculator_icon_is_centered(screen: Image.Image) -> bool:
    above_the_dash = screen.crop(ABOVE_THE_DASH)
    thumbnail = desktop.window_bounds(above_the_dash, ABOVE_THE_DASH)
    icon = desktop.bounds_of_color(above_the_dash, CALCULATOR_ICON_ORANGE)
    if thumbnail is None or icon is None:
        return False
    thumbnail_center = desktop.center_of(thumbnail)
    icon_center = desktop.center_of(icon)
    return all(abs(thumbnail_center[axis] - icon_center[axis]) <= CENTERED_TOLERANCE_PIXELS for axis in range(2))


def dimmed(screen: Image.Image) -> Image.Image:
    return screen.point(lambda channel: round(channel * (1 - desktop.SCREENSHOT_DIMMING_OPACITY)))


def run_scenario(scenario: desktop.Scenario, compositor: subprocess.Popen) -> None:
    screenshot_directory = scenario.work_directory / "home" / "Pictures" / "Screenshots"
    desktop.move_pointer(desktop.LEFT_MONITOR_CENTER)
    desktop.fill_host_with_compositor_window()
    live = scenario.wait_for_settled(
        "the calculator opens on a display at scale 2",
        lambda screen: desktop.shows_window(screen, desktop.LEFT_MONITOR),
    )

    desktop.press_keys(desktop.KEY_LEFT_ALT, desktop.KEY_O)
    scenario.wait_for_settled("the app icon sits in the middle of its overview thumbnail", calculator_icon_is_centered)
    desktop.press_keys(desktop.KEY_LEFT_ALT, desktop.KEY_O)
    scenario.wait_for_settled("the overview closes", lambda screen: desktop.monitor_matches(live, screen, desktop.LEFT_MONITOR))

    desktop.move_pointer(desktop.RIGHT_MONITOR_CENTER)
    desktop.press_keys(desktop.KEY_LEFT_ALT, desktop.KEY_LEFT_SHIFT, desktop.KEY_S)
    expected_frozen = dimmed(live).crop(desktop.LEFT_MONITOR)
    scenario.wait_for_settled(
        "the frozen screen behind the capture controls shows the desktop at its real size",
        lambda screen: desktop.difference_ratio(screen.crop(desktop.LEFT_MONITOR), expected_frozen)
        <= FROZEN_SCREEN_MAXIMUM_DIFFERENCE_RATIO,
    )
    desktop.move_pointer(
        (
            desktop.RIGHT_MONITOR_CENTER[0] + desktop.CAPTURE_CONTROLS_SCREENSHOT_OFFSET * DISPLAY_SCALE,
            desktop.HOST_HEIGHT - desktop.CAPTURE_CONTROLS_BOTTOM_OFFSET * DISPLAY_SCALE,
        )
    )
    desktop.send_pointer_button("PRESSED")
    desktop.send_pointer_button("RELEASED")

    region = REGION_ON_THE_CALCULATOR
    desktop.move_pointer((region[0], region[1]))
    desktop.send_pointer_button("PRESSED")
    desktop.move_pointer_in_steps((region[0], region[1]), (region[2], region[3]))
    desktop.send_pointer_button("RELEASED")
    saved_path = desktop.wait_for_saved_screenshot(screenshot_directory)
    with Image.open(saved_path) as saved_capture:
        saved = saved_capture.convert("RGB")
    expected = live.crop(region)
    if saved.size != expected.size or desktop.visible_difference_ratio(saved, expected) > desktop.GRIM_CAPTURE_MAXIMUM_DIFFERENCE_RATIO:
        raise RuntimeError(f"the saved screenshot {saved_path} ({saved.size}) doesn't show the selected {expected.size} region")
    print("ok: the saved screenshot holds every pixel of the selected region", flush=True)
