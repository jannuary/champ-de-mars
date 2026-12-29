import os
import struct
import subprocess
import time

from PIL import Image

import nested_e2e as desktop
from wayland_wire import WaylandConnection, encoded_string, decoded_string

WL_SEAT_GET_POINTER = 0
WL_SEAT_GET_KEYBOARD = 1
WL_COMPOSITOR_CREATE_SURFACE = 0
WL_SHM_CREATE_POOL = 0
WL_SHM_POOL_CREATE_BUFFER = 0
SHM_XRGB8888 = 1
XDG_WM_BASE_GET_SURFACE = 2
XDG_WM_BASE_PING = 0
XDG_WM_BASE_PONG = 3
XDG_SURFACE_GET_TOPLEVEL = 1
XDG_SURFACE_CONFIGURE = 0
XDG_SURFACE_ACK_CONFIGURE = 4
XDG_TOPLEVEL_SET_APP_ID = 3
XDG_TOPLEVEL_SET_FULLSCREEN = 11
ACTIVATION_GET_TOKEN = 1
ACTIVATION_ACTIVATE = 2
TOKEN_SET_SERIAL = 0
TOKEN_SET_APP_ID = 1
TOKEN_SET_SURFACE = 2
TOKEN_COMMIT = 3
TOKEN_DONE = 0
MANAGER_TOPLEVEL = 0
HANDLE_APP_ID = 1
HANDLE_ACTIVATE = 4
WINDOW_WIDTH = 320
WINDOW_HEIGHT = 240
PIXEL_BYTES = 4
SOURCE_COLOR = 0x00609CE0
TARGET_COLOR = 0x00BE5CB8
PENDING_COLOR = 0x00DCA34C
PENDING_RGB = ((PENDING_COLOR >> 16) & 255, (PENDING_COLOR >> 8) & 255, PENDING_COLOR & 255)
TOKEN_EXPIRY_WAIT_SECONDS = 5.2
MINIMUM_SELECTED_TEXT_PIXELS = 50
SELECTION_BLUE_DOMINANCE = 50
SELECTION_MINIMUM_BLUE = 150
LAUNCHED_EDITOR_TEXT = "activation"
WL_SURFACE_COMMIT = 6
WL_SURFACE_ATTACH = 1
WL_SURFACE_DAMAGE = 2
KEYBOARD_ENTER = 1
KEYBOARD_LEAVE = 2
POINTER_BUTTON = 3
BUTTON_PRESSED = 1
INVALID_SERIAL_OFFSET = 100_000
NO_OBJECT = 0


class ActivationClient:
    def __init__(self, application_id: str, color: int, map_immediately: bool = True, fullscreen: bool = False) -> None:
        self.connection = WaylandConnection(desktop.compositor_socket_path())
        self.application_id = application_id
        self.color = color
        self.focused = False
        self.last_press_serial = None
        self.last_release_serial = None
        self.descriptor = os.memfd_create(application_id)
        self.compositor = self.connection.bind("wl_compositor")
        self.shell = self.connection.bind("xdg_wm_base")
        self.shm = self.connection.bind("wl_shm")
        self.activation = self.connection.bind("xdg_activation_v1")
        self.seat = self.connection.bind("wl_seat")
        self.keyboard = self.connection.new_object_id()
        self.pointer = self.connection.new_object_id()
        self.connection.send(self.seat, WL_SEAT_GET_KEYBOARD, struct.pack("<I", self.keyboard))
        self.connection.send(self.seat, WL_SEAT_GET_POINTER, struct.pack("<I", self.pointer))
        self.surface = self.connection.new_object_id()
        self.connection.send(self.compositor, WL_COMPOSITOR_CREATE_SURFACE, struct.pack("<I", self.surface))
        self.xdg_surface = self.connection.new_object_id()
        self.connection.send(self.shell, XDG_WM_BASE_GET_SURFACE, struct.pack("<II", self.xdg_surface, self.surface))
        self.toplevel = self.connection.new_object_id()
        self.connection.send(self.xdg_surface, XDG_SURFACE_GET_TOPLEVEL, struct.pack("<I", self.toplevel))
        self.connection.send(self.toplevel, XDG_TOPLEVEL_SET_APP_ID, encoded_string(application_id))
        if fullscreen:
            self.connection.send(self.toplevel, XDG_TOPLEVEL_SET_FULLSCREEN, struct.pack("<I", NO_OBJECT))
        self.connection.send(self.surface, WL_SURFACE_COMMIT)
        self.drain()
        if map_immediately:
            self.map()

    def handle(self, event: tuple[int, int, bytes]) -> None:
        object_id, opcode, arguments = event
        if object_id == self.xdg_surface and opcode == XDG_SURFACE_CONFIGURE:
            self.connection.send(self.xdg_surface, XDG_SURFACE_ACK_CONFIGURE, arguments)
        if object_id == self.shell and opcode == XDG_WM_BASE_PING:
            self.connection.send(self.shell, XDG_WM_BASE_PONG, arguments)
        if object_id == self.keyboard and opcode == KEYBOARD_ENTER:
            self.focused = True
        if object_id == self.keyboard and opcode == KEYBOARD_LEAVE:
            self.focused = False
        if object_id == self.pointer and opcode == POINTER_BUTTON:
            serial, timestamp, button, state = struct.unpack("<4I", arguments)
            if state == BUTTON_PRESSED:
                self.last_press_serial = serial
            else:
                self.last_release_serial = serial

    def drain(self) -> list[tuple[int, int, bytes]]:
        events = self.connection.round_trip()
        for event in events:
            self.handle(event)
        return events

    def map(self) -> None:
        pixels = struct.pack("<I", self.color) * WINDOW_WIDTH * WINDOW_HEIGHT
        os.write(self.descriptor, pixels)
        pool = self.connection.new_object_id()
        buffer = self.connection.new_object_id()
        self.connection.send(self.shm, WL_SHM_CREATE_POOL, struct.pack("<II", pool, len(pixels)), [self.descriptor])
        self.connection.send(pool, WL_SHM_POOL_CREATE_BUFFER, struct.pack("<IiiiiI", buffer, 0, WINDOW_WIDTH, WINDOW_HEIGHT, WINDOW_WIDTH * PIXEL_BYTES, SHM_XRGB8888))
        self.connection.send(self.surface, WL_SURFACE_ATTACH, struct.pack("<Iii", buffer, 0, 0))
        self.connection.send(self.surface, WL_SURFACE_DAMAGE, struct.pack("<iiii", 0, 0, WINDOW_WIDTH, WINDOW_HEIGHT))
        self.connection.send(self.surface, WL_SURFACE_COMMIT)
        self.drain()

    def token(self, serial: int | None, application_id: str | None = None) -> str:
        token_id = self.connection.new_object_id()
        self.connection.send(self.activation, ACTIVATION_GET_TOKEN, struct.pack("<I", token_id))
        if serial is not None:
            self.connection.send(token_id, TOKEN_SET_SERIAL, struct.pack("<II", serial, self.seat))
        if application_id is not None:
            self.connection.send(token_id, TOKEN_SET_APP_ID, encoded_string(application_id))
        self.connection.send(token_id, TOKEN_SET_SURFACE, struct.pack("<I", self.surface))
        self.connection.send(token_id, TOKEN_COMMIT)
        for object_id, opcode, arguments in self.drain():
            if object_id == token_id and opcode == TOKEN_DONE:
                return decoded_string(arguments, 0)[0]
        raise RuntimeError("the activation token was not returned")

    def activate(self, token: str) -> None:
        self.connection.send(self.activation, ACTIVATION_ACTIVATE, encoded_string(token) + struct.pack("<I", self.surface))
        self.drain()

    def close(self) -> None:
        self.connection.close()
        os.close(self.descriptor)


def color_bounds(screen: Image.Image, color: int) -> tuple[int, int, int, int] | None:
    expected = ((color >> 16) & 255, (color >> 8) & 255, color & 255)
    pixels = screen.load()
    matches = [(x, y) for y in range(screen.height) for x in range(screen.width) if pixels[x, y] == expected]
    if not matches:
        return None
    return min(x for x, y in matches), min(y for x, y in matches), max(x for x, y in matches), max(y for x, y in matches)


def click_client(scenario: desktop.Scenario, client: ActivationClient) -> int:
    screen = scenario.wait_for_settled("the activation test window is visible", lambda screen: color_bounds(screen, client.color) is not None)
    previous_serial = client.last_press_serial
    desktop.move_pointer(desktop.center_of(color_bounds(screen, client.color)))
    desktop.send_pointer_button("PRESSED")
    desktop.send_pointer_button("RELEASED")
    deadline = time.monotonic() + desktop.STEP_TIMEOUT_SECONDS
    while time.monotonic() < deadline:
        client.drain()
        if client.last_press_serial is not None and client.last_press_serial != previous_serial and client.focused:
            return client.last_press_serial
        time.sleep(desktop.POLL_INTERVAL_SECONDS)
    raise RuntimeError(f"the client did not receive the real click and focus: {client.application_id}, serial {client.last_press_serial}, focused {client.focused}")


def expect_focus(focused: ActivationClient, others: list[ActivationClient], description: str) -> None:
    for client in [focused, *others]:
        client.drain()
    if not focused.focused or any(client.focused for client in others):
        raise RuntimeError(f"{description}: expected {focused.application_id}, focus states {[(client.application_id, client.focused) for client in [focused, *others]]}")
    print(f"ok: {description}", flush=True)


def run_scenario(scenario: desktop.Scenario, compositor: subprocess.Popen) -> None:
    desktop.move_pointer(desktop.LEFT_MONITOR_CENTER)
    desktop.fill_host_with_compositor_window()
    scenario.wait_for_settled("the initial calculator is ready on the left monitor", lambda screen: desktop.shows_window(screen, desktop.LEFT_MONITOR))
    desktop.move_pointer(desktop.RIGHT_MONITOR_CENTER)
    source = ActivationClient("activation-source", SOURCE_COLOR)
    serial = click_client(scenario, source)
    expect_focus(source, [], "the source received keyboard focus from its click")
    target = ActivationClient("activation-target", TARGET_COLOR)
    pending = None
    try:
        expect_focus(source, [target], "a background app mapping a new window cannot steal focus")
        for token in ["unknown-token", source.token(None), source.token(serial + INVALID_SERIAL_OFFSET), target.token(serial)]:
            target.activate(token)
            expect_focus(source, [target], "unsolicited or forged activation cannot steal focus")
        manager = target.connection.bind("zwlr_foreign_toplevel_manager_v1")
        app_handles = {}
        for object_id, opcode, arguments in target.drain():
            if object_id == manager and opcode == MANAGER_TOPLEVEL:
                app_handles[struct.unpack("<I", arguments)[0]] = None
            if object_id in app_handles and opcode == HANDLE_APP_ID:
                app_handles[object_id] = decoded_string(arguments, 0)[0]
        target_handle = next(handle for handle, application_id in app_handles.items() if application_id == target.application_id)
        target.connection.send(target_handle, HANDLE_ACTIVATE, struct.pack("<I", target.seat))
        target.drain()
        expect_focus(source, [target], "foreign window management cannot bypass activation focus protection")
        token = source.token(serial, target.application_id)
        target.activate(token)
        expect_focus(target, [source], "a click-authorized token activates another app")
        click_client(scenario, source)
        target.activate(token)
        expect_focus(source, [target], "a used token cannot be replayed")
        token = source.token(click_client(scenario, source), "a-different-application")
        target.activate(token)
        expect_focus(source, [target], "a token bound to another application cannot steal focus")
        click_client(scenario, source)
        target.activate(source.token(source.last_release_serial, target.application_id))
        expect_focus(target, [source], "the real click-release serial can authorize toolkit activation")
        serial = click_client(scenario, source)
        token = source.token(serial, target.application_id)
        click_client(scenario, target)
        click_client(scenario, source)
        target.activate(token)
        expect_focus(source, [target], "changing focus invalidates an unused token even after returning")
        token = source.token(click_client(scenario, source), target.application_id)
        time.sleep(TOKEN_EXPIRY_WAIT_SECONDS)
        target.activate(token)
        expect_focus(source, [target], "expired tokens cannot steal focus")
        pending = ActivationClient("activation-pending", PENDING_COLOR, map_immediately=False)
        token = source.token(click_client(scenario, source), pending.application_id)
        pending.activate(token)
        pending.map()
        expect_focus(pending, [source, target], "activation before mapping is honored when the buffer arrives")
    finally:
        if pending is not None:
            pending.close()
        target.close()
        source.close()
    scenario.wait_for_settled("the raw clients close before checking the launcher", lambda screen: desktop.shows_wallpaper(screen, desktop.RIGHT_MONITOR))
    desktop.move_pointer(desktop.RIGHT_MONITOR_CENTER)
    desktop.press_keys(desktop.KEY_LEFT_ALT, desktop.KEY_RETURN)
    scenario.wait_for_settled("the compositor launches the real text editor on the focused monitor", lambda screen: desktop.shows_window(screen, desktop.LEFT_MONITOR))
    desktop.type_text(LAUNCHED_EDITOR_TEXT)
    desktop.press_keys(desktop.KEY_LEFT_CTRL, desktop.KEY_A)
    desktop.press_keys(desktop.KEY_LEFT_CTRL, desktop.KEY_C)
    def text_is_selected(screen: Image.Image) -> bool:
        bounds = desktop.window_bounds(screen, desktop.LEFT_MONITOR)
        if bounds is None:
            return False
        pixels = screen.crop(bounds).get_flattened_data()
        selected = sum(1 for red, green, blue in pixels if blue > SELECTION_MINIMUM_BLUE and blue - red > SELECTION_BLUE_DOMINANCE)
        return selected >= MINIMUM_SELECTED_TEXT_PIXELS
    scenario.wait_for_settled("the intentionally launched editor receives typed and selected text", text_is_selected)
    print("ok: a compositor-launched text editor receives focus and real typed text", flush=True)
    fullscreen = ActivationClient("activation-fullscreen", PENDING_COLOR, fullscreen=True)
    try:
        scenario.wait_for_settled(
            "a background app's fullscreen window still shows on its monitor's new workspace",
            lambda screen: desktop.bounds_of_color(screen, PENDING_RGB) == desktop.LEFT_MONITOR,
        )
        fullscreen.drain()
        if fullscreen.focused:
            raise RuntimeError("a background app mapping a fullscreen window must not steal keyboard focus")
        print("ok: a background app's fullscreen window shows without stealing focus", flush=True)
    finally:
        fullscreen.close()
    compositor.terminate()
    compositor.wait()
