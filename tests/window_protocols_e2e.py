import os
import struct
import subprocess
import time

import nested_e2e as desktop
from activation_e2e import (
    PIXEL_BYTES,
    WL_SHM_CREATE_POOL,
    WL_SHM_POOL_CREATE_BUFFER,
    WINDOW_HEIGHT,
    WINDOW_WIDTH,
    WL_SURFACE_COMMIT,
    ActivationClient,
    color_bounds,
)
from wayland_wire import WL_SHM_FORMAT_ARGB8888, WaylandConnection, decoded_string

ICON_MANAGER_CREATE_ICON = 1
ICON_MANAGER_SET_ICON = 2
ICON_ADD_BUFFER = 2
SYSTEM_BELL_RING = 1
TOPLEVEL_LIST_TOPLEVEL = 0
LISTED_TOPLEVEL_CLOSED = 0
LISTED_TOPLEVEL_APP_ID = 3
LISTED_TOPLEVEL_IDENTIFIER = 4

APPLICATION_ID = "window-protocols"
WINDOW_COLOR = 0x00305070
ICON_COLOR = 0xFFE61E8C
ICON_BUFFER_SIZE = 64
ICON_SIZE_SHOWN = 48
ICON_BUFFER_SCALE = 1
EXPECTED_BELL_COMMAND = "canberra-gtk-play -i bell"


class WindowProtocolClient(ActivationClient):
    def set_drawn_icon(self, color: int) -> None:
        pixels = struct.pack("<I", color) * ICON_BUFFER_SIZE * ICON_BUFFER_SIZE
        descriptor = os.memfd_create("window-icon")
        os.write(descriptor, pixels)
        pool = self.connection.new_object_id()
        buffer = self.connection.new_object_id()
        self.connection.send(self.shm, WL_SHM_CREATE_POOL, struct.pack("<II", pool, len(pixels)), [descriptor])
        self.connection.send(pool, WL_SHM_POOL_CREATE_BUFFER, struct.pack("<IiiiiI", buffer, 0, ICON_BUFFER_SIZE, ICON_BUFFER_SIZE, ICON_BUFFER_SIZE * PIXEL_BYTES, WL_SHM_FORMAT_ARGB8888))
        os.close(descriptor)
        manager = self.connection.bind("xdg_toplevel_icon_manager_v1")
        icon = self.connection.new_object_id()
        self.connection.send(manager, ICON_MANAGER_CREATE_ICON, struct.pack("<I", icon))
        self.connection.send(icon, ICON_ADD_BUFFER, struct.pack("<Ii", buffer, ICON_BUFFER_SCALE))
        self.connection.send(manager, ICON_MANAGER_SET_ICON, struct.pack("<II", self.toplevel, icon))
        self.connection.send(self.surface, WL_SURFACE_COMMIT)
        self.drain()

    def ring_bell(self) -> None:
        bell = self.connection.bind("xdg_system_bell_v1")
        self.connection.send(bell, SYSTEM_BELL_RING, struct.pack("<I", self.surface))
        self.drain()


class WindowListClient:
    def __init__(self) -> None:
        self.connection = WaylandConnection(desktop.compositor_socket_path())
        self.list = self.connection.bind("ext_foreign_toplevel_list_v1")
        self.application_ids: dict[int, str] = {}
        self.identifiers: dict[int, str] = {}
        self.closed: set[int] = set()
        self.update()

    def update(self) -> None:
        for object_id, opcode, arguments in self.connection.round_trip():
            if object_id == self.list and opcode == TOPLEVEL_LIST_TOPLEVEL:
                self.application_ids[struct.unpack("<I", arguments)[0]] = ""
            if object_id in self.application_ids and opcode == LISTED_TOPLEVEL_APP_ID:
                self.application_ids[object_id] = decoded_string(arguments, 0)[0]
            if object_id in self.application_ids and opcode == LISTED_TOPLEVEL_IDENTIFIER:
                self.identifiers[object_id] = decoded_string(arguments, 0)[0]
            if object_id in self.application_ids and opcode == LISTED_TOPLEVEL_CLOSED:
                self.closed.add(object_id)

    def open_application_ids(self) -> set[str]:
        return {application_id for handle, application_id in self.application_ids.items() if handle not in self.closed}

    def identifier_of(self, application_id: str) -> str:
        handle = next(handle for handle, listed_id in self.application_ids.items() if listed_id == application_id)
        return self.identifiers[handle]

    def wait_until(self, description: str, condition) -> None:
        deadline = time.monotonic() + desktop.STEP_TIMEOUT_SECONDS
        while not condition(self.open_application_ids()):
            if time.monotonic() > deadline:
                raise RuntimeError(f"timed out waiting until {description}; the list shows {self.open_application_ids()}")
            time.sleep(desktop.POLL_INTERVAL_SECONDS)
            self.update()
        print(f"ok: {description}", flush=True)


def shows_icon(screen) -> bool:
    bounds = color_bounds(screen, ICON_COLOR & 0x00FFFFFF)
    if bounds is None:
        return False
    width, height = desktop.size_of(bounds)
    return desktop.nearly_equal(width, ICON_SIZE_SHOWN) and desktop.nearly_equal(height, ICON_SIZE_SHOWN)


def check_bell(scenario: desktop.Scenario, client: WindowProtocolClient) -> None:
    log_path = scenario.work_directory / desktop.MEDIA_COMMAND_LOG_NAME
    log_path.write_text("")
    client.ring_bell()
    deadline = time.monotonic() + desktop.STEP_TIMEOUT_SECONDS
    while log_path.read_text().strip() != EXPECTED_BELL_COMMAND:
        if time.monotonic() > deadline:
            raise RuntimeError(f"ringing the bell should run {EXPECTED_BELL_COMMAND!r}, but it ran {log_path.read_text()!r}")
        time.sleep(desktop.POLL_INTERVAL_SECONDS)
    print("ok: an app ringing the system bell plays the bell sound", flush=True)


def check_window_capture(scenario: desktop.Scenario, window_list: WindowListClient) -> None:
    captured = desktop.capture_with_grim(scenario.work_directory, "-T", window_list.identifier_of(APPLICATION_ID))
    if captured.size != (WINDOW_WIDTH, WINDOW_HEIGHT):
        raise RuntimeError(f"capturing one window should give an image of its size, but gave {captured.size}")
    expected = ((WINDOW_COLOR >> 16) & 255, (WINDOW_COLOR >> 8) & 255, WINDOW_COLOR & 255)
    corners_and_center = [(0, 0), (WINDOW_WIDTH - 1, 0), (0, WINDOW_HEIGHT - 1), (WINDOW_WIDTH - 1, WINDOW_HEIGHT - 1), (WINDOW_WIDTH // 2, WINDOW_HEIGHT // 2)]
    wrong = [spot for spot in corners_and_center if captured.getpixel(spot)[:3] != expected]
    if wrong:
        raise RuntimeError(f"a captured window should show only that window, but {wrong} show something else")
    print("ok: grim captures a single window by its window list identifier", flush=True)


def run_scenario(scenario: desktop.Scenario, compositor: subprocess.Popen) -> None:
    desktop.move_pointer(desktop.LEFT_MONITOR_CENTER)
    desktop.fill_host_with_compositor_window()
    scenario.wait_for_settled("the initial calculator is ready on the left monitor", lambda screen: desktop.shows_window(screen, desktop.LEFT_MONITOR))
    desktop.move_pointer(desktop.RIGHT_MONITOR_CENTER)
    window_list = WindowListClient()
    client = WindowProtocolClient(APPLICATION_ID, WINDOW_COLOR)
    scenario.wait_until("the test window opens", lambda screen: color_bounds(screen, WINDOW_COLOR) is not None)
    window_list.wait_until("a window list client hears about a newly opened window", lambda open_ids: APPLICATION_ID in open_ids)

    check_bell(scenario, client)
    check_window_capture(scenario, window_list)

    client.set_drawn_icon(ICON_COLOR)
    desktop.press_keys(desktop.KEY_LEFT_ALT, desktop.KEY_O)
    scenario.wait_until("the overview shows the icon the app drew for its window", shows_icon)
    desktop.press_keys(desktop.KEY_ESCAPE)
    scenario.wait_until("the overview closes", lambda screen: not shows_icon(screen))

    client.close()
    window_list.wait_until("the window list client hears that the window closed", lambda open_ids: APPLICATION_ID not in open_ids)
    compositor.terminate()
    compositor.wait()
