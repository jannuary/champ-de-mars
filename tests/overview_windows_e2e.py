import subprocess

import nested_e2e as desktop
from PIL import Image

OVERVIEW_DIM_OPACITY = 0.28
ACTIVE_WORKSPACE = (160, 139, 640, 619)
ACTIVE_WORKSPACE_WHEN_FITTED = (32, 202, 384, 554)
DRAGGED_WINDOW_PARKED_AWAY_FROM_THE_WORKSPACES = (450, 620)
POINTER_AWAY_FROM_THE_WINDOWS = (740, 40)
WALLPAPER_TOLERANCE = 12
NARROWEST_THUMBNAIL = 30
CLOSE_BUTTON_INSET_FROM_THE_CORNER = 4
CLOSE_BUTTON_SAMPLE_BELOW_ITS_CENTER = 9
CLOSE_BUTTON_BACKGROUND = (0x24, 0x24, 0x24)
CLOSE_BUTTON_TOLERANCE = 12
NEXT_WORKSPACE_WHEN_FITTED_CENTER = (592, 378)
NEXT_WORKSPACE_WHEN_FITTED_ABOVE_THE_DRAGGED_WINDOW = (592, 212)
WALLPAPER_BESIDE_THE_WORKSPACES = (20, 120)
ICON_CROP_RADIUS = 20
DIFFERENT_ICONS_MINIMUM_DIFFERENCE_RATIO = 0.2
GRAB_OFFSET_AWAY_FROM_THE_DRAGGED_ICON = (30, 60)
EDITOR_ICON_PENCIL_MINIMUM_RED = 200
EDITOR_ICON_PENCIL_GREEN_RANGE = range(60, 170)
EDITOR_ICON_PENCIL_MAXIMUM_BLUE = 90
SECOND_WINDOW_MINIMUM_COVERED_RATIO = 0.05
MAXIMIZED_WINDOW_MAXIMUM_WALLPAPER_RATIO = 0.05
FIRST_OF_THREE_WORKSPACES_WHEN_FITTED_CENTER = (144, 379)


def dimmed_wallpaper() -> tuple[int, ...]:
    return tuple(round(channel * (1 - OVERVIEW_DIM_OPACITY)) for channel in desktop.BACKGROUND_PIXEL)


def is_wallpaper(pixel: tuple[int, int, int]) -> bool:
    return all(abs(pixel[channel] - dimmed_wallpaper()[channel]) <= WALLPAPER_TOLERANCE for channel in range(3))


def thumbnails(screen: Image.Image, workspace: tuple[int, int, int, int] = ACTIVE_WORKSPACE) -> list[tuple[int, int, int, int]]:
    if not is_wallpaper(screen.getpixel(WALLPAPER_BESIDE_THE_WORKSPACES)):
        return []
    workspace_left, workspace_top, workspace_right, workspace_bottom = workspace
    row = (workspace_top + workspace_bottom) // 2
    segments = []
    start = None
    for x in range(workspace_left, workspace_right + 1):
        inside = x < workspace_right and not is_wallpaper(screen.getpixel((x, row)))
        if inside and start is None:
            start = x
        if not inside and start is not None:
            segments.append((start, x))
            start = None
    found = []
    for left, right in segments:
        if right - left < NARROWEST_THUMBNAIL:
            continue
        middle = (left + right) // 2
        top = next(y for y in range(workspace_top, row) if not is_wallpaper(screen.getpixel((middle, y))))
        bottom = next(y for y in range(workspace_bottom, row, -1) if not is_wallpaper(screen.getpixel((middle, y))))
        found.append((left, top, right, bottom + 1))
    return found


def close_button_sample(thumbnail: tuple[int, int, int, int]) -> tuple[int, int]:
    left, top, right, _ = thumbnail
    return (right - CLOSE_BUTTON_INSET_FROM_THE_CORNER, top + CLOSE_BUTTON_INSET_FROM_THE_CORNER + CLOSE_BUTTON_SAMPLE_BELOW_ITS_CENTER)


def shows_close_button(screen: Image.Image, thumbnail: tuple[int, int, int, int]) -> bool:
    pixel = screen.getpixel(close_button_sample(thumbnail))
    return all(abs(pixel[channel] - CLOSE_BUTTON_BACKGROUND[channel]) <= CLOSE_BUTTON_TOLERANCE for channel in range(3))


def icon_crop(screen: Image.Image, thumbnail: tuple[int, int, int, int]) -> Image.Image:
    x, y = desktop.center_of(thumbnail)
    return screen.crop((x - ICON_CROP_RADIUS, y - ICON_CROP_RADIUS, x + ICON_CROP_RADIUS, y + ICON_CROP_RADIUS))


def shows_editor_icon_pencil(crop: Image.Image) -> bool:
    return any(
        red >= EDITOR_ICON_PENCIL_MINIMUM_RED and green in EDITOR_ICON_PENCIL_GREEN_RANGE and blue <= EDITOR_ICON_PENCIL_MAXIMUM_BLUE
        for red, green, blue in crop.get_flattened_data()
    )


def is_highlighted(pixel: tuple[int, int, int]) -> bool:
    red, green, blue = pixel
    wallpaper_red, wallpaper_green, wallpaper_blue = dimmed_wallpaper()
    return blue > wallpaper_blue + WALLPAPER_TOLERANCE and red > wallpaper_red


def click(position: tuple[int, int]) -> None:
    desktop.move_pointer(position)
    desktop.send_pointer_button("PRESSED")
    desktop.send_pointer_button("RELEASED")


def run_scenario(scenario: desktop.Scenario, compositor: subprocess.Popen) -> None:
    desktop.move_pointer(desktop.LEFT_MONITOR_CENTER)
    desktop.fill_host_with_compositor_window()
    calculator_alone = scenario.wait_for_settled(
        "the calculator opens", lambda screen: desktop.shows_window(screen, desktop.LEFT_MONITOR)
    )
    desktop.press_keys(desktop.KEY_LEFT_ALT, desktop.KEY_RETURN)
    scenario.wait_for_settled(
        "the editor opens beside the calculator",
        lambda screen: desktop.wallpaper_ratio(calculator_alone, desktop.LEFT_MONITOR)
        - desktop.wallpaper_ratio(screen, desktop.LEFT_MONITOR)
        > SECOND_WINDOW_MINIMUM_COVERED_RATIO,
    )
    desktop.move_pointer((desktop.LEFT_MONITOR[0] + 4, desktop.HOST_HEIGHT // 2))
    desktop.press_keys(desktop.KEY_LEFT_ALT, desktop.KEY_O)
    screen = scenario.wait_for_settled(
        "the overview shows the calculator and the editor side by side",
        lambda screen: len(thumbnails(screen)) == 2,
    )
    first, second = thumbnails(screen)
    if desktop.difference_ratio(icon_crop(screen, first), icon_crop(screen, second)) < DIFFERENT_ICONS_MINIMUM_DIFFERENCE_RATIO:
        raise RuntimeError("the calculator and the editor show the same app icon")
    print("ok: each window shows its own app's icon", flush=True)

    grab_x, grab_y = GRAB_OFFSET_AWAY_FROM_THE_DRAGGED_ICON
    grab_point = (first[0] + grab_x, first[1] + grab_y)
    desktop.move_pointer(grab_point)
    desktop.send_pointer_button("PRESSED")
    desktop.move_pointer_in_steps(grab_point, DRAGGED_WINDOW_PARKED_AWAY_FROM_THE_WORKSPACES)
    fitted = scenario.wait_for_settled(
        "picking the calculator up leaves the editor alone in the zoomed out workspace",
        lambda screen: len(thumbnails(screen, ACTIVE_WORKSPACE_WHEN_FITTED)) == 1,
    )
    editor_when_fitted = thumbnails(fitted, ACTIVE_WORKSPACE_WHEN_FITTED)[0]
    if not shows_editor_icon_pencil(icon_crop(fitted, editor_when_fitted)):
        raise RuntimeError("the editor's icon isn't where the test looks for it")
    desktop.move_pointer_in_steps(DRAGGED_WINDOW_PARKED_AWAY_FROM_THE_WORKSPACES, desktop.center_of(editor_when_fitted))
    scenario.wait_for_settled(
        "the dragged calculator covers the editor's icon as it passes over it",
        lambda screen: not shows_editor_icon_pencil(icon_crop(screen, editor_when_fitted)),
    )
    desktop.send_pointer_button("RELEASED")
    desktop.move_pointer(POINTER_AWAY_FROM_THE_WINDOWS)
    screen = scenario.wait_for_settled(
        "dropping it on its own workspace leaves both windows where they were",
        lambda screen: thumbnails(screen) == [first, second],
    )
    if shows_close_button(screen, first):
        raise RuntimeError("a close button shows before the pointer is over the window")

    desktop.move_pointer(desktop.center_of(first))
    scenario.wait_for_settled(
        "hovering a window in the overview shows a close button on its top right corner",
        lambda screen: shows_close_button(screen, first),
    )
    click(close_button_sample(first))
    screen = scenario.wait_for_settled(
        "clicking the close button closes that window and leaves the overview open",
        lambda screen: len(thumbnails(screen)) == 1,
    )

    remaining = thumbnails(screen)[0]
    desktop.move_pointer(desktop.center_of(remaining))
    desktop.send_pointer_button("PRESSED")
    desktop.move_pointer_in_steps(desktop.center_of(remaining), NEXT_WORKSPACE_WHEN_FITTED_CENTER)
    scenario.wait_for_settled(
        "dragging the window zooms the workspaces out to fit and carries the window under the pointer",
        lambda screen: not is_wallpaper(screen.getpixel(NEXT_WORKSPACE_WHEN_FITTED_CENTER)),
    )
    scenario.wait_until(
        "the workspace under the dragged window is highlighted as the drop target",
        lambda screen: is_highlighted(screen.getpixel(NEXT_WORKSPACE_WHEN_FITTED_ABOVE_THE_DRAGGED_WINDOW)),
    )
    desktop.send_pointer_button("RELEASED")
    scenario.wait_for_settled(
        "dropping it on the empty workspace leaves the current one empty",
        lambda screen: is_wallpaper(screen.getpixel(WALLPAPER_BESIDE_THE_WORKSPACES)) and not thumbnails(screen),
    )

    desktop.press_keys(desktop.KEY_LEFT_ALT, desktop.KEY_O)
    scenario.wait_for_settled(
        "closing the overview shows the now empty workspace",
        lambda screen: desktop.shows_wallpaper(screen, desktop.LEFT_MONITOR),
    )
    desktop.press_keys(desktop.KEY_LEFT_ALT, desktop.KEY_PAGE_DOWN)
    scenario.wait_for_settled(
        "the dragged window is on the next workspace",
        lambda screen: desktop.shows_window(screen, desktop.LEFT_MONITOR),
    )

    desktop.press_keys(desktop.KEY_LEFT_ALT, desktop.KEY_UP)
    maximized = scenario.wait_for_settled(
        "the editor is maximized on its workspace",
        lambda screen: desktop.wallpaper_ratio(screen, desktop.LEFT_MONITOR) < MAXIMIZED_WINDOW_MAXIMUM_WALLPAPER_RATIO,
    )
    desktop.press_keys(desktop.KEY_LEFT_ALT, desktop.KEY_RETURN)
    scenario.wait_for_settled(
        "a new window can't share a workspace with a maximized one, so it opens on the next",
        lambda screen: not desktop.monitor_matches(maximized, screen, desktop.LEFT_MONITOR)
        and desktop.shows_window(screen, desktop.LEFT_MONITOR),
    )
    desktop.move_pointer(POINTER_AWAY_FROM_THE_WINDOWS)
    desktop.press_keys(desktop.KEY_LEFT_ALT, desktop.KEY_O)
    overview = scenario.wait_for_settled(
        "the overview shows the new window, with the maximized editor's workspace to its left",
        lambda screen: len(thumbnails(screen)) == 1,
    )

    new_window = thumbnails(overview)[0]
    desktop.move_pointer(desktop.center_of(new_window))
    desktop.send_pointer_button("PRESSED")
    desktop.move_pointer_in_steps(desktop.center_of(new_window), FIRST_OF_THREE_WORKSPACES_WHEN_FITTED_CENTER)
    scenario.wait_for_settled(
        "the window is dragged over the maximized editor's workspace",
        lambda screen: not is_wallpaper(screen.getpixel(FIRST_OF_THREE_WORKSPACES_WHEN_FITTED_CENTER)),
    )
    desktop.send_pointer_button("RELEASED")
    desktop.move_pointer(POINTER_AWAY_FROM_THE_WINDOWS)
    scenario.wait_for_settled(
        "a workspace with a maximized window refuses the drop and the window goes back",
        lambda screen: thumbnails(screen) == [new_window],
    )
