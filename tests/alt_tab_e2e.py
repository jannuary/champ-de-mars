import nested_e2e as desktop
from wayland_wire import WireWindowClient
from PIL import Image

WINDOW_SIZE = 200
RED = (255, 0, 0)
GREEN = (0, 200, 0)
BLUE = (0, 0, 255)
YELLOW = (255, 220, 0)
PURPLE = (180, 0, 200)
CYAN = (0, 200, 200)
GROUP_APP_ID = "alt-tab-group-test"
BORDER_BLUE_MINIMUM_OVER_RED = 60


def argb_for(color: tuple[int, int, int]) -> bytes:
    red, green, blue = color
    return bytes([blue, green, red, 255])


def bounds(screen: Image.Image, color: tuple[int, int, int]):
    return desktop.bounds_of_color(screen, color)


def width_of(screen: Image.Image, color: tuple[int, int, int]) -> int:
    found = bounds(screen, color)
    return 0 if found is None else found[2] - found[0]


def shows_all(screen: Image.Image, colors: list[tuple[int, int, int]]) -> bool:
    return all(bounds(screen, color) is not None for color in colors)


def selection_border_is_on(screen: Image.Image, color: tuple[int, int, int]) -> bool:
    found = bounds(screen, color)
    if found is None:
        return False
    left, top, right, _ = found
    pixel = screen.getpixel(((left + right) // 2, top - 2))
    return pixel[2] > pixel[0] + BORDER_BLUE_MINIMUM_OVER_RED


def open_window(
    scenario: desktop.Scenario, color: tuple[int, int, int], app_id: str | None = None
) -> WireWindowClient:
    window = WireWindowClient(
        desktop.compositor_socket_path(), WINDOW_SIZE, WINDOW_SIZE, argb_for(color), app_id=app_id
    )
    scenario.wait_until(
        f"a {color} window opens", lambda screen: bounds(screen, color) is not None
    )
    return window


def focus_window(
    scenario: desktop.Scenario,
    window: WireWindowClient,
    color: tuple[int, int, int],
    description: str,
) -> None:
    screen = scenario.wait_until(
        f"the {description} window is on screen", lambda screen: bounds(screen, color) is not None
    )
    desktop.move_pointer(desktop.center_of(bounds(screen, color)))
    desktop.send_pointer_button("PRESSED")
    desktop.send_pointer_button("RELEASED")
    desktop.wait_until_window_state(window, f"clicking focuses {description}", lambda: window.is_activated)


def hold_alt_and_tab(tab_presses: int) -> None:
    desktop.send_key(desktop.KEY_LEFT_ALT, "PRESSED")
    for _ in range(tab_presses):
        desktop.send_key(desktop.KEY_TAB, "PRESSED")
        desktop.send_key(desktop.KEY_TAB, "RELEASED")


def release_alt() -> None:
    desktop.send_key(desktop.KEY_LEFT_ALT, "RELEASED")


def expect_activated(window: WireWindowClient, description: str) -> None:
    desktop.wait_until_window_state(window, description, lambda: window.is_activated)
    print(f"ok: {description}", flush=True)


def expect_not_activated(window: WireWindowClient, description: str) -> None:
    desktop.wait_until_window_state(window, description, lambda: not window.is_activated)


def run_scenario(scenario: desktop.Scenario, compositor) -> None:
    desktop.move_pointer(desktop.LEFT_MONITOR_CENTER)
    desktop.fill_host_with_compositor_window()
    scenario.wait_for_settled(
        "the calculator opens", lambda screen: desktop.shows_window(screen, desktop.LEFT_MONITOR)
    )

    colors = [RED, GREEN, BLUE]
    windows = [open_window(scenario, color) for color in colors]
    for window, color in zip(windows, colors):
        focus_window(scenario, window, color, f"{color} window")

    normal_screen = scenario.wait_for_settled(
        "the windows settle at full size", lambda screen: shows_all(screen, colors)
    )
    normal_widths = {color: width_of(normal_screen, color) for color in colors}

    hold_alt_and_tab(1)
    switcher_screen = scenario.wait_for_settled(
        "holding Alt+Tab scales the windows down",
        lambda screen: shows_all(screen, colors)
        and all(width_of(screen, color) < normal_widths[color] * 0.85 for color in colors),
    )
    switcher_widths = {color: width_of(switcher_screen, color) for color in colors}
    if not selection_border_is_on(switcher_screen, GREEN):
        raise RuntimeError("one Alt+Tab should outline the previous window (green)")
    print("ok: one Alt+Tab outlines the previous window", flush=True)

    desktop.send_key(desktop.KEY_TAB, "PRESSED")
    desktop.send_key(desktop.KEY_TAB, "RELEASED")
    scenario.wait_for_settled(
        "tabbing again moves the outline to the red window",
        lambda screen: selection_border_is_on(screen, RED),
    )
    release_alt()
    expect_activated(windows[0], "releasing Alt switches to the outlined red window")
    expect_not_activated(windows[1], "the green window loses activation")
    expect_not_activated(windows[2], "the blue window loses activation")

    hold_alt_and_tab(1)
    desktop.send_key(desktop.KEY_ESCAPE, "PRESSED")
    desktop.send_key(desktop.KEY_ESCAPE, "RELEASED")
    release_alt()
    scenario.wait_for_settled(
        "Escape springs the windows back without switching",
        lambda screen: shows_all(screen, colors)
        and width_of(screen, BLUE) > switcher_widths[BLUE] * 1.15,
    )
    windows[0].update()
    windows[2].update()
    if not windows[0].is_activated or windows[2].is_activated:
        raise RuntimeError("Escape should cancel the switcher and keep the red window focused")
    print("ok: Escape cancels and keeps the red window focused", flush=True)

    for window in windows:
        window.close()
    scenario.wait_until(
        "the three windows close",
        lambda screen: all(bounds(screen, color) is None for color in colors),
    )

    group_colors = [RED, GREEN, BLUE, YELLOW, PURPLE, CYAN]
    group_windows = [
        open_window(scenario, color, app_id=GROUP_APP_ID) for color in group_colors
    ]
    for window, color in zip(group_windows, group_colors):
        focus_window(scenario, window, color, f"{color} window")

    hold_alt_and_tab(4)
    desktop.send_key(desktop.KEY_DOWN, "PRESSED")
    desktop.send_key(desktop.KEY_DOWN, "RELEASED")
    release_alt()
    expect_activated(
        group_windows[1],
        "four tabs reach the grouped app and Down opens it on its second window",
    )
    print("ok: windows past the fourth are grouped by app", flush=True)
