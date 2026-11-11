import os
import struct
import subprocess
import time

from PIL import Image

import nested_e2e as desktop
from activation_e2e import (
    PIXEL_BYTES,
    SHM_XRGB8888,
    WINDOW_HEIGHT,
    WINDOW_WIDTH,
    WL_SHM_CREATE_POOL,
    WL_SHM_POOL_CREATE_BUFFER,
    WL_SURFACE_ATTACH,
    WL_SURFACE_COMMIT,
    WL_SURFACE_DAMAGE,
    ActivationClient,
    color_bounds,
)

SINGLE_PIXEL_MANAGER_CREATE_BUFFER = 1
VIEWPORTER_GET_VIEWPORT = 1
VIEWPORT_SET_DESTINATION = 2
ALPHA_MODIFIER_GET_SURFACE = 1
ALPHA_MODIFIER_SET_MULTIPLIER = 1
FIFO_MANAGER_GET_FIFO = 1
FIFO_SET_BARRIER = 0
FIFO_WAIT_BARRIER = 1
COMMIT_TIMING_MANAGER_GET_TIMER = 1
COMMIT_TIMER_SET_TIMESTAMP = 0
CONTENT_TYPE_MANAGER_GET_SURFACE_CONTENT_TYPE = 1
CONTENT_TYPE_SET_CONTENT_TYPE = 1
CONTENT_TYPE_VIDEO = 2

SINGLE_PIXEL_COLOR = 0x00C8323C
FULL_CHANNEL = 0xFFFFFFFF
CHANNEL_UNITS_PER_BYTE = 0x01010101
TRANSLUCENT_COLOR = 0x00F0F020
HALF_OPAQUE = 0x7FFFFFFF
FIFO_COLORS = [0x00102030, 0x00405060, 0x00708090, 0x0011DDAA]
TIMED_COLOR = 0x00AA11DD
TIMED_COMMIT_DELAY_SECONDS = 3.0
SECONDS_BEFORE_TIMED_COMMIT_MAY_SHOW = 2.0
NANOSECONDS_PER_SECOND = 1_000_000_000
BITS_IN_LOWER_SECONDS_WORD = 32
BLEND_TOLERANCE = 12
WALLPAPER = tuple(desktop.BACKGROUND_PIXEL)


def channels(color: int) -> tuple[int, int, int]:
    return (color >> 16) & 255, (color >> 8) & 255, color & 255


class SurfaceProtocolClient(ActivationClient):
    def paint(self, color: int) -> None:
        pixels = struct.pack("<I", color) * WINDOW_WIDTH * WINDOW_HEIGHT
        descriptor = os.memfd_create("surface-protocol-buffer")
        os.write(descriptor, pixels)
        pool = self.connection.new_object_id()
        buffer = self.connection.new_object_id()
        self.connection.send(self.shm, WL_SHM_CREATE_POOL, struct.pack("<II", pool, len(pixels)), [descriptor])
        self.connection.send(pool, WL_SHM_POOL_CREATE_BUFFER, struct.pack("<IiiiiI", buffer, 0, WINDOW_WIDTH, WINDOW_HEIGHT, WINDOW_WIDTH * PIXEL_BYTES, SHM_XRGB8888))
        os.close(descriptor)
        self.connection.send(self.surface, WL_SURFACE_ATTACH, struct.pack("<Iii", buffer, 0, 0))
        self.connection.send(self.surface, WL_SURFACE_DAMAGE, struct.pack("<iiii", 0, 0, WINDOW_WIDTH, WINDOW_HEIGHT))

    def commit(self) -> None:
        self.connection.send(self.surface, WL_SURFACE_COMMIT)

    def extension_for_surface(self, manager_interface: str, request: int) -> int:
        manager = self.connection.bind(manager_interface)
        extension = self.connection.new_object_id()
        self.connection.send(manager, request, struct.pack("<II", extension, self.surface))
        return extension

    def map_with_single_pixel(self, color: int) -> None:
        manager = self.connection.bind("wp_single_pixel_buffer_manager_v1")
        buffer = self.connection.new_object_id()
        red, green, blue = (channel * CHANNEL_UNITS_PER_BYTE for channel in channels(color))
        self.connection.send(manager, SINGLE_PIXEL_MANAGER_CREATE_BUFFER, struct.pack("<5I", buffer, red, green, blue, FULL_CHANNEL))
        viewport = self.extension_for_surface("wp_viewporter", VIEWPORTER_GET_VIEWPORT)
        self.connection.send(viewport, VIEWPORT_SET_DESTINATION, struct.pack("<ii", WINDOW_WIDTH, WINDOW_HEIGHT))
        self.connection.send(self.surface, WL_SURFACE_ATTACH, struct.pack("<Iii", buffer, 0, 0))
        self.commit()
        self.drain()


def shows_color_as_a_window(screen: Image.Image, color: int) -> bool:
    bounds = color_bounds(screen, color)
    if bounds is None:
        return False
    width, height = desktop.size_of(bounds)
    return desktop.nearly_equal(width, WINDOW_WIDTH) and desktop.nearly_equal(height, WINDOW_HEIGHT)


def check_single_pixel_buffer(scenario: desktop.Scenario) -> None:
    client = SurfaceProtocolClient("single-pixel", SINGLE_PIXEL_COLOR, map_immediately=False)
    client.map_with_single_pixel(SINGLE_PIXEL_COLOR)
    scenario.wait_until(
        "a single-pixel buffer stretched by a viewport fills its window",
        lambda screen: shows_color_as_a_window(screen, SINGLE_PIXEL_COLOR),
    )
    client.close()
    scenario.wait_until("the single-pixel window closes", lambda screen: color_bounds(screen, SINGLE_PIXEL_COLOR) is None)


def check_alpha_modifier(scenario: desktop.Scenario) -> None:
    client = SurfaceProtocolClient("alpha-modifier", TRANSLUCENT_COLOR)
    opaque = scenario.wait_until("the window is opaque to begin with", lambda screen: shows_color_as_a_window(screen, TRANSLUCENT_COLOR))
    center = desktop.center_of(color_bounds(opaque, TRANSLUCENT_COLOR))
    modifier = client.extension_for_surface("wp_alpha_modifier_v1", ALPHA_MODIFIER_GET_SURFACE)
    client.connection.send(modifier, ALPHA_MODIFIER_SET_MULTIPLIER, struct.pack("<I", HALF_OPAQUE))
    client.commit()
    client.drain()
    halfway = tuple((window + wallpaper) // 2 for window, wallpaper in zip(channels(TRANSLUCENT_COLOR), WALLPAPER))

    def blends_with_the_wallpaper(screen: Image.Image) -> bool:
        shown = screen.getpixel(center)[:3]
        return all(abs(channel - expected) <= BLEND_TOLERANCE for channel, expected in zip(shown, halfway))

    scenario.wait_until("a half alpha multiplier blends the window evenly with the wallpaper", blends_with_the_wallpaper)
    client.close()
    scenario.wait_until("the translucent window closes", lambda screen: desktop.shows_wallpaper(screen, desktop.RIGHT_MONITOR))


def check_fifo_and_commit_timing(scenario: desktop.Scenario) -> None:
    client = SurfaceProtocolClient("fifo", FIFO_COLORS[0])
    scenario.wait_until("the fifo window opens", lambda screen: shows_color_as_a_window(screen, FIFO_COLORS[0]))
    fifo = client.extension_for_surface("wp_fifo_manager_v1", FIFO_MANAGER_GET_FIFO)
    for color in FIFO_COLORS:
        client.connection.send(fifo, FIFO_WAIT_BARRIER)
        client.connection.send(fifo, FIFO_SET_BARRIER)
        client.paint(color)
        client.commit()
    client.drain()
    scenario.wait_until(
        "commits queued behind fifo barriers are all let through, ending on the last one",
        lambda screen: shows_color_as_a_window(screen, FIFO_COLORS[-1]),
    )

    content_type = client.extension_for_surface("wp_content_type_manager_v1", CONTENT_TYPE_MANAGER_GET_SURFACE_CONTENT_TYPE)
    client.connection.send(content_type, CONTENT_TYPE_SET_CONTENT_TYPE, struct.pack("<I", CONTENT_TYPE_VIDEO))
    client.commit()
    client.drain()
    print("ok: a window can say what kind of content it shows", flush=True)

    timer = client.extension_for_surface("wp_commit_timing_manager_v1", COMMIT_TIMING_MANAGER_GET_TIMER)
    asked_at = time.monotonic()
    show_at = time.clock_gettime(time.CLOCK_MONOTONIC) + TIMED_COMMIT_DELAY_SECONDS
    seconds = int(show_at)
    nanoseconds = int((show_at - seconds) * NANOSECONDS_PER_SECOND)
    client.connection.send(timer, COMMIT_TIMER_SET_TIMESTAMP, struct.pack("<III", seconds >> BITS_IN_LOWER_SECONDS_WORD, seconds & FULL_CHANNEL, nanoseconds))
    client.paint(TIMED_COLOR)
    client.commit()
    client.drain()
    while time.monotonic() - asked_at < SECONDS_BEFORE_TIMED_COMMIT_MAY_SHOW:
        screen = desktop.capture_screen(scenario.work_directory)
        if time.monotonic() - asked_at < SECONDS_BEFORE_TIMED_COMMIT_MAY_SHOW and color_bounds(screen, TIMED_COLOR) is not None:
            raise RuntimeError("a commit timed for later was shown straight away")
    print("ok: a commit timed for later is held back", flush=True)
    scenario.wait_until("the timed commit is shown once its time comes", lambda screen: shows_color_as_a_window(screen, TIMED_COLOR))
    client.close()


def run_scenario(scenario: desktop.Scenario, compositor: subprocess.Popen) -> None:
    desktop.move_pointer(desktop.LEFT_MONITOR_CENTER)
    desktop.fill_host_with_compositor_window()
    scenario.wait_for_settled("the initial calculator is ready on the left monitor", lambda screen: desktop.shows_window(screen, desktop.LEFT_MONITOR))
    desktop.move_pointer(desktop.RIGHT_MONITOR_CENTER)
    check_single_pixel_buffer(scenario)
    check_alpha_modifier(scenario)
    check_fifo_and_commit_timing(scenario)
    compositor.terminate()
    compositor.wait()
