import os
from pathlib import Path
import signal
import subprocess

import nested_e2e as desktop
from PIL import Image
from quick_settings_e2e import (
    QUICK_SETTINGS_CHROME, QUICK_SETTINGS_LEFT, QUICK_SETTINGS_TOP, STATUS_BUTTON, TOGGLE_MENU_BACKGROUND, click, start_panel_on_its_own_bus,
)

KEY_B = 48
TOGGLE_WIDTH = 176
GRID_SPACING = 12
# Inside the rounded left end, clear of the icon, so plain toggles and those with a menu read alike.
TOGGLE_LEFT_INSET = 6
MENU_BUTTON_RIGHT_INSET = 18
MINIMUM_TOGGLE_HEIGHT = 28
MENU_PROBE_X = QUICK_SETTINGS_LEFT + 200
MENU_HEADER_HEIGHT = 66
MENU_ITEM_HEIGHT = 35
MICROPHONE_ITEM_NUMBER = 1
UNCHECKED_TOGGLE = (0x48, 0x48, 0x4C)
CHECKED_TOGGLE = (0x35, 0x84, 0xE4)
EMPTY_SPOT_IN_THE_TOP_ROW = (QUICK_SETTINGS_LEFT + 200, QUICK_SETTINGS_TOP + 38)
TOGGLE_PROBE_XS = (
    QUICK_SETTINGS_LEFT + QUICK_SETTINGS_CHROME + TOGGLE_LEFT_INSET,
    QUICK_SETTINGS_LEFT + QUICK_SETTINGS_CHROME + TOGGLE_WIDTH + GRID_SPACING + TOGGLE_LEFT_INSET,
)


def last_toggle(screen: Image.Image) -> tuple[int, int] | None:
    toggles = []
    for column, x in enumerate(TOGGLE_PROBE_XS):
        start = None
        for y in range(QUICK_SETTINGS_TOP, desktop.HOST_HEIGHT):
            inside = screen.getpixel((x, y)) in (UNCHECKED_TOGGLE, CHECKED_TOGGLE)
            if inside and start is None:
                start = y
            if not inside and start is not None:
                if y - start >= MINIMUM_TOGGLE_HEIGHT:
                    toggles.append((start, column, (x, (start + y) // 2)))
                start = None
    return max(toggles)[2] if toggles else None


def instant_replay_state() -> str:
    return (Path(os.environ["XDG_RUNTIME_DIR"]) / f"champ-de-mars-{desktop.compositor_socket_name()}.replay-buffer").read_text()


def menu_top(screen: Image.Image) -> int | None:
    return next((y for y in range(QUICK_SETTINGS_TOP, desktop.HOST_HEIGHT) if screen.getpixel((MENU_PROBE_X, y)) == TOGGLE_MENU_BACKGROUND), None)


def compositor_log() -> str:
    return (desktop.ARTIFACTS_DIRECTORY / "compositor.log").read_text()


def run_scenario(scenario: desktop.Scenario, compositor: subprocess.Popen) -> None:
    desktop.move_pointer(desktop.LEFT_MONITOR_CENTER)
    desktop.fill_host_with_compositor_window()
    scenario.wait_for_settled("the calculator opens", lambda screen: desktop.shows_window(screen, desktop.LEFT_MONITOR))
    panel, _ = start_panel_on_its_own_bus(scenario)
    try:
        desktop.move_pointer(STATUS_BUTTON)
        screen = scenario.wait_for_settled(
            "quick settings ends with an unchecked Instant Replay toggle",
            lambda screen: (toggle := last_toggle(screen)) is not None and screen.getpixel(toggle) == UNCHECKED_TOGGLE,
        )
        toggle = last_toggle(screen)
        desktop.move_pointer(toggle)
        desktop.send_pointer_button("PRESSED")
        desktop.send_pointer_button("RELEASED")
        desktop.move_pointer(EMPTY_SPOT_IN_THE_TOP_ROW)
        scenario.wait_for_settled(
            "clicking it turns Instant Replay on and checks the toggle",
            lambda screen: "Instant Replay records" in compositor_log() and screen.getpixel(toggle) == CHECKED_TOGGLE,
        )
        desktop.press_keys(desktop.KEY_LEFT_ALT, desktop.KEY_LEFT_SHIFT, KEY_B)
        scenario.wait_for_settled(
            "turning it off with the shortcut unchecks the toggle",
            lambda screen: "Instant Replay is off" in compositor_log() and screen.getpixel(toggle) == UNCHECKED_TOGGLE,
        )

        click((toggle[0] - TOGGLE_LEFT_INSET + TOGGLE_WIDTH - MENU_BUTTON_RIGHT_INSET, toggle[1]))
        screen = scenario.wait_for_settled("its arrow opens the Instant Replay menu", lambda screen: menu_top(screen) is not None)
        click((MENU_PROBE_X, menu_top(screen) + MENU_HEADER_HEIGHT + MENU_ITEM_HEIGHT * MICROPHONE_ITEM_NUMBER + MENU_ITEM_HEIGHT // 2))
        scenario.wait_until(
            "Microphone in the menu makes Instant Replay record the microphone",
            lambda screen: "microphone on" in instant_replay_state(),
        )
    finally:
        os.killpg(panel.pid, signal.SIGTERM)
        panel.wait(timeout=desktop.STEP_TIMEOUT_SECONDS)
