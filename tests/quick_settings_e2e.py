import os
import re
import signal
import subprocess
import time

import nested_e2e as desktop
from PIL import Image

QUICK_SETTINGS_WIDTH = 402
QUICK_SETTINGS_SIDE_MARGIN = 6
QUICK_SETTINGS_TOP = 40
QUICK_SETTINGS_BOTTOM_MARGIN = 6
QUICK_SETTINGS_LEFT = desktop.HOST_WIDTH - QUICK_SETTINGS_SIDE_MARGIN - QUICK_SETTINGS_WIDTH
CARD_PROBE_X = QUICK_SETTINGS_LEFT + 24
QUICK_SETTINGS_BACKGROUND = (0x36, 0x36, 0x3A)
NOTIFICATION_BACKGROUND = (0x54, 0x54, 0x5A)
LIST_BUTTON_BACKGROUND = (0x48, 0x48, 0x4C)
TOGGLE_MENU_BACKGROUND = (0x47, 0x47, 0x4C)
QUICK_SETTINGS_CHROME = 19
SYSTEM_BUTTON_SIZE = 36
SCREENSHOT_BUTTON = (QUICK_SETTINGS_LEFT + QUICK_SETTINGS_CHROME + SYSTEM_BUTTON_SIZE // 2, QUICK_SETTINGS_TOP + QUICK_SETTINGS_CHROME + SYSTEM_BUTTON_SIZE // 2)
WHERE_QUICK_SETTINGS_WAS = (CARD_PROBE_X, desktop.HOST_HEIGHT // 2)
CAPTURE_CONTROLS_MARKER = (
    desktop.RIGHT_MONITOR_CENTER[0] + desktop.CAPTURE_CONTROLS_MARKER_HORIZONTAL_OFFSET,
    desktop.HOST_HEIGHT - desktop.CAPTURE_CONTROLS_MARKER_BOTTOM_OFFSET,
)
CAPTURE_CONTROLS_MAXIMUM_CHANNEL = 100
WALLPAPER_GREEN_LEAD = 15
POWER_OFF_MENU_BUTTON = (
    desktop.HOST_WIDTH - QUICK_SETTINGS_SIDE_MARGIN - QUICK_SETTINGS_CHROME - SYSTEM_BUTTON_SIZE // 2,
    QUICK_SETTINGS_TOP + QUICK_SETTINGS_CHROME + SYSTEM_BUTTON_SIZE // 2,
)
LIST_BUTTON_MINIMUM_WIDTH = 60
MINIMUM_CARD_HEIGHT = 40
STATUS_BUTTON = (desktop.HOST_WIDTH - 40, 16)
FEW_NOTIFICATIONS = 2
MANY_NOTIFICATIONS = 12
SECOND_WORKSPACE_DOT = (52, 16)
FIRST_WORKSPACE_DOT = (18, 16)
WORKSPACE_BUTTON_PADDING = (6, 16)
DOTS_PROBE_BOX = (10, 8, 70, 24)
DOT_BRIGHTNESS_MINIMUM = 120
DIMMED_WALLPAPER_SAMPLE = (20, 120)
OVERVIEW_DIM_OPACITY = 0.28
WALLPAPER_TOLERANCE = 12
POPUP_EXPIRY_MILLISECONDS = 1
NOTIFICATION_SERVICE = "org.freedesktop.Notifications"
NOTIFICATION_PATH = "/org/freedesktop/Notifications"
NOTIFICATION_APPLICATIONS = (("Calendar", "x-office-calendar-symbolic"), ("Files", "folder-symbolic"), ("Messages", "mail-unread-symbolic"))


def notification_call(bus_address: str, method: str, *arguments: str) -> str:
    return subprocess.run(
        ["gdbus", "call", "--address", bus_address, "--dest", NOTIFICATION_SERVICE, "--object-path", NOTIFICATION_PATH, "--method", f"{NOTIFICATION_SERVICE}.{method}", *arguments],
        capture_output=True, text=True, timeout=desktop.STEP_TIMEOUT_SECONDS,
    ).stdout


def send_notification(bus_address: str, number: int) -> int:
    name, icon = NOTIFICATION_APPLICATIONS[number % len(NOTIFICATION_APPLICATIONS)]
    body = f"Notification {number + 1} has a body long enough to wrap onto a second line of the list."
    reply = notification_call(bus_address, "Notify", name, "0", icon, f"Reminder {number + 1}", body, "[]", "{}", str(POPUP_EXPIRY_MILLISECONDS))
    return int(re.search(r"uint32 (\d+)", reply).group(1))


def start_panel_on_its_own_bus(scenario: desktop.Scenario) -> tuple[subprocess.Popen, str]:
    address_path = scenario.work_directory / "panel-bus-address"
    panel_log = (desktop.ARTIFACTS_DIRECTORY / "panel.log").open("w")
    # The host GNOME Shell already serves notifications on the test's bus, so the panel gets a bus of its own.
    panel = subprocess.Popen(
        ["dbus-run-session", "--", "sh", "-c", f'printf %s "$DBUS_SESSION_BUS_ADDRESS" > "{address_path}"; exec "{desktop.REPOSITORY_ROOT / "panel/run.sh"}"'],
        env=desktop.compositor_environment() | {"GTK_A11Y": "none"},
        stdout=panel_log, stderr=panel_log, start_new_session=True,
    )
    deadline = time.monotonic() + desktop.STEP_TIMEOUT_SECONDS
    while time.monotonic() < deadline:
        if panel.poll() is not None:
            raise RuntimeError("the panel exited; see panel.log")
        if address_path.exists() and "Champ de Mars" in notification_call(address_path.read_text(), "GetServerInformation"):
            return panel, address_path.read_text()
        time.sleep(desktop.POLL_INTERVAL_SECONDS)
    raise RuntimeError("the panel never started serving notifications")


def column_colors(screen: Image.Image) -> set[tuple[int, int, int]]:
    return {screen.getpixel((CARD_PROBE_X, y)) for y in range(QUICK_SETTINGS_TOP, desktop.HOST_HEIGHT)}


def shows_capture_controls_over_the_wallpaper(screen: Image.Image) -> bool:
    red, green, blue = screen.getpixel(CAPTURE_CONTROLS_MARKER)
    controls_shown = max(red, green, blue) - min(red, green, blue) <= desktop.SELECTION_COLOR_TOLERANCE and red < CAPTURE_CONTROLS_MAXIMUM_CHANNEL
    red, green, _ = screen.getpixel(WHERE_QUICK_SETTINGS_WAS)
    return controls_shown and green > red + WALLPAPER_GREEN_LEAD


def click(position: tuple[int, int]) -> None:
    desktop.move_pointer(position)
    desktop.send_pointer_button("PRESSED")
    desktop.send_pointer_button("RELEASED")


def shows_workspace_dots(screen: Image.Image) -> bool:
    left, top, right, bottom = DOTS_PROBE_BOX
    return any(
        screen.getpixel((x, y))[0] > DOT_BRIGHTNESS_MINIMUM
        for y in range(top, bottom)
        for x in range(left, right)
    )


def shows_dimmed_wallpaper(screen: Image.Image) -> bool:
    pixel = screen.getpixel(DIMMED_WALLPAPER_SAMPLE)
    dimmed = tuple(round(channel * (1 - OVERVIEW_DIM_OPACITY)) for channel in desktop.BACKGROUND_PIXEL)
    return all(abs(pixel[channel] - dimmed[channel]) <= WALLPAPER_TOLERANCE for channel in range(3))


def card_spans(screen: Image.Image) -> list[tuple[int, int]]:
    spans = []
    start = None
    for y in range(QUICK_SETTINGS_TOP, desktop.HOST_HEIGHT):
        inside = screen.getpixel((CARD_PROBE_X, y)) == NOTIFICATION_BACKGROUND
        if inside and start is None:
            start = y
        if not inside and start is not None:
            spans.append((start, y))
            start = None
    if start is not None:
        spans.append((start, desktop.HOST_HEIGHT))
    return [span for span in spans if span[1] - span[0] >= MINIMUM_CARD_HEIGHT]


def list_button_below(screen: Image.Image, top: int) -> tuple[int, int] | None:
    for y in range(top, desktop.HOST_HEIGHT):
        xs = [x for x in range(QUICK_SETTINGS_LEFT, desktop.HOST_WIDTH - QUICK_SETTINGS_SIDE_MARGIN) if screen.getpixel((x, y)) == LIST_BUTTON_BACKGROUND]
        if len(xs) >= LIST_BUTTON_MINIMUM_WIDTH:
            return (xs[0] + xs[-1]) // 2, y + 4
    return None


def menu_bottom(screen: Image.Image) -> int:
    menu_colors = (QUICK_SETTINGS_BACKGROUND, NOTIFICATION_BACKGROUND, LIST_BUTTON_BACKGROUND)
    return max(y for y in range(QUICK_SETTINGS_TOP, desktop.HOST_HEIGHT) if screen.getpixel((CARD_PROBE_X, y)) in menu_colors)


def fits_on_screen(screen: Image.Image) -> bool:
    return menu_bottom(screen) < desktop.HOST_HEIGHT - QUICK_SETTINGS_BOTTOM_MARGIN + 1


def shows_every_notification_without_a_button(count: int):
    def condition(screen: Image.Image) -> bool:
        spans = card_spans(screen)
        return len(spans) == count and list_button_below(screen, spans[-1][1]) is None and fits_on_screen(screen)
    return condition


def shows_one_notification_and_a_more_button(screen: Image.Image) -> bool:
    spans = card_spans(screen)
    return len(spans) == 1 and list_button_below(screen, spans[0][1]) is not None and fits_on_screen(screen)


def run_scenario(scenario: desktop.Scenario, compositor: subprocess.Popen) -> None:
    desktop.move_pointer(desktop.LEFT_MONITOR_CENTER)
    desktop.fill_host_with_compositor_window()
    scenario.wait_for_settled("the calculator opens", lambda screen: desktop.shows_window(screen, desktop.LEFT_MONITOR))
    panel, bus_address = start_panel_on_its_own_bus(scenario)
    try:
        notification_ids = [send_notification(bus_address, number) for number in range(FEW_NOTIFICATIONS)]
        desktop.move_pointer(STATUS_BUTTON)
        scenario.wait_for_settled(
            "with room on screen, quick settings shows every notification below the full settings",
            shows_every_notification_without_a_button(FEW_NOTIFICATIONS),
        )

        notification_ids += [send_notification(bus_address, number) for number in range(FEW_NOTIFICATIONS, MANY_NOTIFICATIONS)]
        collapsed = scenario.wait_for_settled(
            "once they would overflow the screen, it shows one notification and a button for the rest",
            shows_one_notification_and_a_more_button,
        )
        first_card_top_beside_full_settings = card_spans(collapsed)[0][0]
        desktop.move_pointer(list_button_below(collapsed, card_spans(collapsed)[0][1]))
        desktop.send_pointer_button("PRESSED")
        desktop.send_pointer_button("RELEASED")
        scenario.wait_for_settled(
            "the button collapses the settings to a row of icons and fills the screen with notifications",
            lambda screen: len(card_spans(screen)) > FEW_NOTIFICATIONS
            and card_spans(screen)[0][0] < first_card_top_beside_full_settings
            and fits_on_screen(screen),
        )

        for notification_id in notification_ids[FEW_NOTIFICATIONS:]:
            notification_call(bus_address, "CloseNotification", str(notification_id))
        scenario.wait_for_settled(
            "when they fit again, the full settings come back with every notification",
            shows_every_notification_without_a_button(FEW_NOTIFICATIONS),
        )

        desktop.move_pointer(POWER_OFF_MENU_BUTTON)
        desktop.send_pointer_button("PRESSED")
        desktop.send_pointer_button("RELEASED")
        scenario.wait_for_settled(
            "the power button opens its menu below the top row and dims everything else, as in GNOME",
            lambda screen: TOGGLE_MENU_BACKGROUND in column_colors(screen) and NOTIFICATION_BACKGROUND not in column_colors(screen),
        )

        click(SCREENSHOT_BUTTON)
        scenario.wait_for_settled(
            "clicking outside the open menu closes it, as in GNOME",
            lambda screen: TOGGLE_MENU_BACKGROUND not in column_colors(screen) and NOTIFICATION_BACKGROUND in column_colors(screen),
        )

        click(SCREENSHOT_BUTTON)
        scenario.wait_until(
            "the screenshot button closes quick settings before the screen freezes and opens the capture controls",
            shows_capture_controls_over_the_wallpaper,
        )
        desktop.press_keys(desktop.KEY_ESCAPE)

        scenario.wait_until("the workspace dots show in the panel", shows_workspace_dots)
        click(SECOND_WORKSPACE_DOT)
        scenario.wait_for_settled(
            "clicking the second workspace dot switches to the empty workspace",
            lambda screen: desktop.shows_wallpaper(screen, desktop.LEFT_MONITOR),
        )
        click(FIRST_WORKSPACE_DOT)
        scenario.wait_for_settled(
            "clicking the first dot switches back",
            lambda screen: desktop.shows_window(screen, desktop.LEFT_MONITOR),
        )
        click(WORKSPACE_BUTTON_PADDING)
        scenario.wait_for_settled(
            "clicking the workspace button outside the dots opens the overview",
            shows_dimmed_wallpaper,
        )
        desktop.press_keys(desktop.KEY_ESCAPE)
        scenario.wait_for_settled(
            "Escape closes the overview again",
            lambda screen: desktop.shows_window(screen, desktop.LEFT_MONITOR),
        )
        desktop.move_pointer(SECOND_WORKSPACE_DOT)
        desktop.scroll("DOWN")
        scenario.wait_for_settled(
            "scrolling down over the dots switches to the next workspace",
            lambda screen: desktop.shows_wallpaper(screen, desktop.LEFT_MONITOR),
        )
        desktop.scroll("UP")
        scenario.wait_for_settled(
            "scrolling up over the dots switches back",
            lambda screen: desktop.shows_window(screen, desktop.LEFT_MONITOR),
        )
    finally:
        os.killpg(panel.pid, signal.SIGTERM)
        panel.wait(timeout=desktop.STEP_TIMEOUT_SECONDS)
