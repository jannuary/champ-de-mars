import subprocess
import time

import nested_e2e as desktop
from PIL import Image

CHANGED_WALLPAPER_COLOR = (30, 30, 200)
CHANGED_WALLPAPER_SIZE = (200, 100)
WALLPAPER_SAMPLE_SPOT = (desktop.RIGHT_MONITOR_CENTER[0], 600)
WALLPAPER_COLOR_TOLERANCE = 1
FADE_COLOR_TOLERANCE = 2
WALLPAPER_CHANGE_TIMEOUT_SECONDS = 5.0


def colors_are_close(first: tuple[int, ...], second: tuple[int, ...], tolerance: int) -> bool:
    return all(abs(first[channel] - second[channel]) <= tolerance for channel in range(3))


def is_color_between(color: tuple[int, ...], first: tuple[int, ...], second: tuple[int, ...]) -> bool:
    return all(
        min(first[channel], second[channel]) + FADE_COLOR_TOLERANCE
        < color[channel]
        < max(first[channel], second[channel]) - FADE_COLOR_TOLERANCE
        for channel in range(3)
    )


def sample_until_wallpaper_color(scenario: desktop.Scenario, expected: tuple[int, ...]) -> list[tuple[int, ...]]:
    colors = []
    deadline = time.monotonic() + WALLPAPER_CHANGE_TIMEOUT_SECONDS
    while time.monotonic() < deadline:
        colors.append(desktop.capture_screen(scenario.work_directory).getpixel(WALLPAPER_SAMPLE_SPOT))
        if colors_are_close(colors[-1], expected, WALLPAPER_COLOR_TOLERANCE):
            return colors
    raise RuntimeError(f"the GNOME wallpaper should become {expected}, but the screen stayed {colors[-1]}")


def run_scenario(scenario: desktop.Scenario, compositor: subprocess.Popen) -> None:
    desktop.move_pointer(desktop.LEFT_MONITOR_CENTER)
    desktop.fill_host_with_compositor_window()
    scenario.wait_for_settled(
        "the calculator opens on the left monitor and the right shows the wallpaper",
        lambda screen: desktop.shows_window(screen, desktop.LEFT_MONITOR) and desktop.shows_wallpaper(screen, desktop.RIGHT_MONITOR),
    )

    changed_wallpaper = scenario.work_directory / "changed-wallpaper.png"
    Image.new("RGB", CHANGED_WALLPAPER_SIZE, CHANGED_WALLPAPER_COLOR).save(changed_wallpaper)
    desktop.set_setting("org.gnome.desktop.background", "picture-uri", f"file://{changed_wallpaper}")
    towards_the_new_picture = sample_until_wallpaper_color(scenario, CHANGED_WALLPAPER_COLOR)
    scenario.wait_for_settled(
        "the new wallpaper fills the right monitor without a restart",
        lambda screen: colors_are_close(screen.getpixel(WALLPAPER_SAMPLE_SPOT), CHANGED_WALLPAPER_COLOR, WALLPAPER_COLOR_TOLERANCE),
    )

    desktop.set_setting(
        "org.gnome.desktop.background",
        "picture-uri",
        f"file://{scenario.work_directory / 'wallpaper.png'}",
    )
    towards_the_old_picture = sample_until_wallpaper_color(scenario, tuple(desktop.BACKGROUND_PIXEL))
    scenario.wait_for_settled(
        "the old wallpaper comes back without a restart",
        lambda screen: desktop.shows_wallpaper(screen, desktop.RIGHT_MONITOR),
    )

    fading = [
        color
        for color in towards_the_new_picture + towards_the_old_picture
        if is_color_between(color, tuple(desktop.BACKGROUND_PIXEL), CHANGED_WALLPAPER_COLOR)
    ]
    if not fading:
        raise RuntimeError(
            f"the GNOME wallpaper should fade through other colours, but it went through "
            f"{towards_the_new_picture} and {towards_the_old_picture}"
        )
    print(f"ok: changing the GNOME wallpaper live fades through {fading}", flush=True)
