import os
import signal
import subprocess

import nested_e2e as desktop
from PIL import Image
from quick_settings_e2e import start_panel_on_its_own_bus

KEY_B = 48
STATUS_AREA = (desktop.MONITOR_WIDTH + desktop.MONITOR_WIDTH // 2, 0, desktop.HOST_WIDTH, desktop.PANEL_BAR_HEIGHT_PIXELS)
WHITE_MINIMUM_CHANNEL = 230
MINIMUM_ICON_WIDTH_PIXELS = 12


def left_edge_of_status(screen: Image.Image) -> int:
    left, top, right, bottom = STATUS_AREA
    return min(
        x
        for x in range(left, right)
        for y in range(top, bottom)
        if min(screen.getpixel((x, y))) >= WHITE_MINIMUM_CHANNEL
    )


def toggle_replay_buffer() -> None:
    desktop.press_keys(desktop.KEY_LEFT_ALT, desktop.KEY_LEFT_SHIFT, KEY_B)


def run_scenario(scenario: desktop.Scenario, compositor: subprocess.Popen) -> None:
    desktop.move_pointer(desktop.LEFT_MONITOR_CENTER)
    desktop.fill_host_with_compositor_window()
    scenario.wait_for_settled("the calculator opens", lambda screen: desktop.shows_window(screen, desktop.LEFT_MONITOR))
    panel, _ = start_panel_on_its_own_bus(scenario)
    try:
        without_icon = left_edge_of_status(scenario.wait_for_settled("the panel shows its status icons", lambda screen: True))
        toggle_replay_buffer()
        with_icon = scenario.wait_for_settled(
            "turning the replay buffer on adds a white icon to the panel",
            lambda screen: left_edge_of_status(screen) <= without_icon - MINIMUM_ICON_WIDTH_PIXELS,
        )
        toggle_replay_buffer()
        scenario.wait_for_settled(
            "turning it off removes the icon",
            lambda screen: left_edge_of_status(screen) > left_edge_of_status(with_icon) + MINIMUM_ICON_WIDTH_PIXELS,
        )
    finally:
        os.killpg(panel.pid, signal.SIGTERM)
        panel.wait(timeout=desktop.STEP_TIMEOUT_SECONDS)
