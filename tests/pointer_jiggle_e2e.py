import subprocess
import threading
import time

from PIL import Image

import nested_e2e as desktop
from virtual_pointer_e2e import VirtualPointerClient

SHAKE_CENTER = desktop.RIGHT_MONITOR_CENTER
SHAKE_HALF_WIDTH_PIXELS = 120
SHAKE_STEPS_PER_STROKE = 6
SHAKE_STEP_SECONDS = 0.012
SLOW_GLIDE_DISTANCE_PIXELS = 240
SLOW_GLIDE_STEP_PIXELS = 4
SLOW_GLIDE_STEP_SECONDS = 0.02
MEASURED_AREA_HALF_WIDTH_PIXELS = SHAKE_HALF_WIDTH_PIXELS + 120
MEASURED_AREA_HALF_HEIGHT_PIXELS = 120
JIGGLE_CURSOR_SCALE = 3
MINIMUM_ENLARGED_AREA_RATIO = JIGGLE_CURSOR_SCALE * JIGGLE_CURSOR_SCALE / 2
MAXIMUM_RESTING_AREA_RATIO = 1.5
PARKED_AWAY_FROM_THE_SHAKE = desktop.LEFT_MONITOR_CENTER


def measured_area() -> tuple[int, int, int, int]:
    x, y = SHAKE_CENTER
    return (
        x - MEASURED_AREA_HALF_WIDTH_PIXELS,
        y - MEASURED_AREA_HALF_HEIGHT_PIXELS,
        x + MEASURED_AREA_HALF_WIDTH_PIXELS,
        y + MEASURED_AREA_HALF_HEIGHT_PIXELS,
    )


def cursor_pixel_count(screen: Image.Image) -> int:
    pixels = screen.crop(measured_area()).get_flattened_data()
    return sum(
        1
        for pixel in pixels
        if max(pixel) <= desktop.CURSOR_DARK_CHANNEL_MAXIMUM or min(pixel) >= desktop.CURSOR_LIGHT_CHANNEL_MINIMUM
    )


def shake(virtual_pointer: VirtualPointerClient, stop: threading.Event) -> None:
    center_x, center_y = SHAKE_CENTER
    direction = 1
    while not stop.is_set():
        for step in range(SHAKE_STEPS_PER_STROKE + 1):
            progress = step / SHAKE_STEPS_PER_STROKE
            x = center_x + direction * SHAKE_HALF_WIDTH_PIXELS * (2 * progress - 1)
            virtual_pointer.move_to((round(x), center_y))
            time.sleep(SHAKE_STEP_SECONDS)
        direction = -direction


def glide_slowly(virtual_pointer: VirtualPointerClient) -> None:
    center_x, center_y = SHAKE_CENTER
    for offset in range(0, SLOW_GLIDE_DISTANCE_PIXELS, SLOW_GLIDE_STEP_PIXELS):
        virtual_pointer.move_to((center_x - SLOW_GLIDE_DISTANCE_PIXELS // 2 + offset, center_y))
        time.sleep(SLOW_GLIDE_STEP_SECONDS)


def run_scenario(scenario: desktop.Scenario, compositor: subprocess.Popen) -> None:
    desktop.move_pointer(desktop.LEFT_MONITOR_CENTER)
    desktop.fill_host_with_compositor_window()
    scenario.wait_for_settled("the initial calculator is ready on the left monitor", lambda screen: desktop.shows_window(screen, desktop.LEFT_MONITOR))
    virtual_pointer = VirtualPointerClient()
    virtual_pointer.move_to(PARKED_AWAY_FROM_THE_SHAKE)
    background_pixels = cursor_pixel_count(scenario.wait_for_settled("the pointer is parked away from the shake area", lambda screen: True))

    virtual_pointer.move_to(SHAKE_CENTER)
    resting_screen = scenario.wait_for_settled("the resting cursor is drawn", lambda screen: cursor_pixel_count(screen) > background_pixels)
    resting_cursor_pixels = cursor_pixel_count(resting_screen) - background_pixels
    desktop.save_cursor_artifact(desktop.cursor_crop(resting_screen, SHAKE_CENTER), "jiggle-resting")

    glide_slowly(virtual_pointer)
    glided_screen = desktop.capture_screen(scenario.work_directory)
    if cursor_pixel_count(glided_screen) - background_pixels > resting_cursor_pixels * MAXIMUM_RESTING_AREA_RATIO:
        glided_screen.save(desktop.ARTIFACTS_DIRECTORY / "failure.png")
        raise RuntimeError("moving the pointer slowly in one direction enlarged the cursor")
    print("ok: a slow glide keeps the cursor at its resting size", flush=True)

    stop_shaking = threading.Event()
    shaker = threading.Thread(target=shake, args=(virtual_pointer, stop_shaking))
    shaker.start()
    try:
        enlarged_screen = scenario.wait_until(
            "shaking the pointer enlarges the cursor",
            lambda screen: cursor_pixel_count(screen) - background_pixels >= resting_cursor_pixels * MINIMUM_ENLARGED_AREA_RATIO,
        )
    finally:
        stop_shaking.set()
        shaker.join()
    enlarged_cursor_pixels = cursor_pixel_count(enlarged_screen) - background_pixels
    print(f"ok: the cursor covers {enlarged_cursor_pixels} pixels while shaken and {resting_cursor_pixels} at rest", flush=True)
    enlarged_screen.crop(measured_area()).save(desktop.ARTIFACTS_DIRECTORY / "cursor-jiggle-enlarged.png")

    scenario.wait_for_settled(
        "the cursor shrinks back once the shaking stops",
        lambda screen: cursor_pixel_count(screen) - background_pixels <= resting_cursor_pixels * MAXIMUM_RESTING_AREA_RATIO,
    )
    virtual_pointer.connection.close()
    compositor.terminate()
    compositor.wait()
