import struct
import subprocess
import time

import nested_e2e as desktop
from activation_e2e import ActivationClient, color_bounds
from wayland_wire import NO_OBJECT, WaylandConnection

MANAGER_CREATE_VIRTUAL_POINTER = 0
VIRTUAL_POINTER_MOTION_ABSOLUTE = 1
VIRTUAL_POINTER_BUTTON = 2
VIRTUAL_POINTER_FRAME = 4
EVDEV_LEFT_BUTTON = 0x110
BUTTON_RELEASED = 0
BUTTON_PRESSED = 1
WINDOW_COLOR = 0x00B4643C
POINTER_PARKED_AWAY_FROM_THE_WINDOW = (desktop.MONITOR_WIDTH + 20, desktop.HOST_HEIGHT - 60)


class VirtualPointerClient:
    def __init__(self) -> None:
        self.connection = WaylandConnection(desktop.compositor_socket_path())
        manager = self.connection.bind("zwlr_virtual_pointer_manager_v1")
        self.pointer = self.connection.new_object_id()
        self.connection.send(manager, MANAGER_CREATE_VIRTUAL_POINTER, struct.pack("<II", NO_OBJECT, self.pointer))
        self.connection.round_trip()

    def move_to(self, position: tuple[int, int]) -> None:
        x, y = position
        self.connection.send(self.pointer, VIRTUAL_POINTER_MOTION_ABSOLUTE, struct.pack("<5I", 0, x, y, desktop.HOST_WIDTH, desktop.HOST_HEIGHT))
        self.connection.send(self.pointer, VIRTUAL_POINTER_FRAME)
        self.connection.round_trip()

    def click_at(self, position: tuple[int, int]) -> None:
        self.move_to(position)
        for state in (BUTTON_PRESSED, BUTTON_RELEASED):
            self.connection.send(self.pointer, VIRTUAL_POINTER_BUTTON, struct.pack("<3I", 0, EVDEV_LEFT_BUTTON, state))
            self.connection.send(self.pointer, VIRTUAL_POINTER_FRAME)
        self.connection.round_trip()


def run_scenario(scenario: desktop.Scenario, compositor: subprocess.Popen) -> None:
    desktop.move_pointer(desktop.LEFT_MONITOR_CENTER)
    desktop.fill_host_with_compositor_window()
    scenario.wait_for_settled("the initial calculator is ready on the left monitor", lambda screen: desktop.shows_window(screen, desktop.LEFT_MONITOR))
    desktop.move_pointer(desktop.RIGHT_MONITOR_CENTER)
    window = ActivationClient("virtual-pointer-target", WINDOW_COLOR)
    screen = scenario.wait_for_settled("the window to click opens", lambda screen: color_bounds(screen, WINDOW_COLOR) is not None)
    desktop.move_pointer(desktop.LEFT_MONITOR_CENTER)
    desktop.send_pointer_button("PRESSED")
    desktop.send_pointer_button("RELEASED")
    desktop.move_pointer(POINTER_PARKED_AWAY_FROM_THE_WINDOW)
    window.drain()
    if window.focused or window.last_press_serial is not None:
        raise RuntimeError("the window should be unfocused and unclicked before the virtual pointer acts")

    virtual_pointer = VirtualPointerClient()
    virtual_pointer.click_at(desktop.center_of(color_bounds(screen, WINDOW_COLOR)))
    deadline = time.monotonic() + desktop.STEP_TIMEOUT_SECONDS
    while not (window.focused and window.last_press_serial is not None and window.last_release_serial is not None):
        if time.monotonic() > deadline:
            raise RuntimeError("the window never got the click a virtual pointer made on it")
        time.sleep(desktop.POLL_INTERVAL_SECONDS)
        window.drain()
    print("ok: a virtual pointer moves to a window, clicks it and focuses it", flush=True)
    virtual_pointer.connection.close()
    window.close()
    compositor.terminate()
    compositor.wait()
