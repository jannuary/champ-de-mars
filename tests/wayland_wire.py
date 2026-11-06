"""A bare Wayland client, for doing what real clients would never do to the compositor."""

import os
import select
import socket
import struct
import tempfile
from pathlib import Path

WL_DISPLAY_ID = 1
WL_DISPLAY_SYNC = 0
WL_DISPLAY_GET_REGISTRY = 1
WL_DISPLAY_ERROR = 0
WL_REGISTRY_GLOBAL = 0
WL_REGISTRY_BIND = 0
WL_CALLBACK_DONE = 0
WL_COMPOSITOR_CREATE_SURFACE = 0
SESSION_LOCK_MANAGER_LOCK = 1
SESSION_LOCK_FINISHED = 1
SESSION_LOCK_GET_LOCK_SURFACE = 1
SESSION_LOCK_UNLOCK_AND_DESTROY = 2
SECURITY_CONTEXT_MANAGER_CREATE_LISTENER = 1
SECURITY_CONTEXT_COMMIT = 4

WL_SHM_CREATE_POOL = 0
WL_SHM_POOL_CREATE_BUFFER = 0
WL_SURFACE_ATTACH = 1
WL_SURFACE_COMMIT = 6
WL_SHM_FORMAT_ARGB8888 = 0
INPUT_METHOD_MANAGER_GET_INPUT_METHOD = 0
INPUT_METHOD_COMMIT_STRING = 0
INPUT_METHOD_COMMIT = 3
INPUT_METHOD_GET_INPUT_POPUP_SURFACE = 4
INPUT_METHOD_ACTIVATE = 0
INPUT_METHOD_SURROUNDING_TEXT = 2
INPUT_METHOD_DONE = 5
BYTES_PER_PIXEL = 4
WL_SEAT_GET_POINTER = 0
WL_POINTER_MOTION = 2
XDG_WM_BASE_GET_XDG_SURFACE = 2
XDG_WM_BASE_PONG = 3
XDG_WM_BASE_PING = 0
XDG_SURFACE_GET_TOPLEVEL = 1
XDG_SURFACE_ACK_CONFIGURE = 4
XDG_SURFACE_CONFIGURE = 0
POINTER_CONSTRAINTS_LOCK_POINTER = 1
POINTER_CONSTRAINT_PERSISTENT_LIFETIME = 2
POINTER_CONSTRAINT_DESTROY = 0
POINTER_CONSTRAINT_ACTIVATED = 0
RELATIVE_POINTER_MANAGER_GET_RELATIVE_POINTER = 1
RELATIVE_POINTER_MOTION = 0
NO_OBJECT = 0
FIXED_POINT_UNITS_PER_PIXEL = 256

HEADER_BYTES = 8
WORD_BYTES = 4
BYTES_READ_AT_ONCE = 65536
REPLY_TIMEOUT_SECONDS = 5.0
LISTEN_BACKLOG = 1
FIRST_CLIENT_OBJECT_ID = 2

SESSION_LOCK_MANAGER_INTERFACE = "ext_session_lock_manager_v1"
SECURITY_CONTEXT_MANAGER_INTERFACE = "wp_security_context_manager_v1"
INPUT_METHOD_MANAGER_INTERFACE = "zwp_input_method_manager_v2"
POINTER_CONSTRAINTS_INTERFACE = "zwp_pointer_constraints_v1"
RELATIVE_POINTER_MANAGER_INTERFACE = "zwp_relative_pointer_manager_v1"
VIRTUAL_KEYBOARD_MANAGER_INTERFACE = "zwp_virtual_keyboard_manager_v1"
PRIVILEGED_INTERFACES = {
    INPUT_METHOD_MANAGER_INTERFACE,
    VIRTUAL_KEYBOARD_MANAGER_INTERFACE,
    "zwlr_screencopy_manager_v1",
    "zwlr_layer_shell_v1",
    SESSION_LOCK_MANAGER_INTERFACE,
    SECURITY_CONTEXT_MANAGER_INTERFACE,
    "ext_workspace_manager_v1",
    "zwlr_foreign_toplevel_manager_v1",
}


def encoded_string(text: str) -> bytes:
    with_terminator = text.encode() + b"\0"
    padding = -len(with_terminator) % WORD_BYTES
    return struct.pack("<I", len(with_terminator)) + with_terminator + b"\0" * padding


def decoded_string(arguments: bytes, offset: int) -> tuple[str, int]:
    length = struct.unpack_from("<I", arguments, offset)[0]
    start = offset + WORD_BYTES
    text = arguments[start : start + length - 1].decode()
    padding = -length % WORD_BYTES
    return text, start + length + padding


class WaylandConnection:
    def __init__(self, socket_path: Path) -> None:
        self.connection = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        self.connection.connect(str(socket_path))
        self.next_object_id = FIRST_CLIENT_OBJECT_ID
        self.unread_bytes = b""
        self.globals: dict[str, tuple[int, int]] = {}
        self.registry_id = self.new_object_id()
        self.send(WL_DISPLAY_ID, WL_DISPLAY_GET_REGISTRY, struct.pack("<I", self.registry_id))
        self.round_trip()

    def new_object_id(self) -> int:
        object_id = self.next_object_id
        self.next_object_id += 1
        return object_id

    def send(self, object_id: int, opcode: int, arguments: bytes = b"", file_descriptors: list[int] | None = None) -> None:
        size = HEADER_BYTES + len(arguments)
        message = struct.pack("<II", object_id, size << 16 | opcode) + arguments
        socket.send_fds(self.connection, [message], file_descriptors or [])

    def next_event(self) -> tuple[int, int, bytes] | None:
        while True:
            if len(self.unread_bytes) >= HEADER_BYTES:
                object_id, size_and_opcode = struct.unpack_from("<II", self.unread_bytes)
                size = size_and_opcode >> 16
                if len(self.unread_bytes) >= size:
                    arguments = self.unread_bytes[HEADER_BYTES:size]
                    self.unread_bytes = self.unread_bytes[size:]
                    return object_id, size_and_opcode & 0xFFFF, arguments
            readable, _, _ = select.select([self.connection], [], [], REPLY_TIMEOUT_SECONDS)
            if not readable:
                raise TimeoutError("the compositor did not answer")
            received = self.connection.recv(BYTES_READ_AT_ONCE)
            if not received:
                return None
            self.unread_bytes += received

    def round_trip(self) -> list[tuple[int, int, bytes]]:
        callback_id = self.new_object_id()
        self.send(WL_DISPLAY_ID, WL_DISPLAY_SYNC, struct.pack("<I", callback_id))
        events = []
        while (event := self.next_event()) is not None:
            object_id, opcode, arguments = event
            if object_id == callback_id and opcode == WL_CALLBACK_DONE:
                return events
            if object_id == WL_DISPLAY_ID and opcode == WL_DISPLAY_ERROR:
                raise ConnectionError("the compositor reported a protocol error")
            if object_id == self.registry_id and opcode == WL_REGISTRY_GLOBAL:
                self.remember_global(arguments)
            events.append(event)
        raise ConnectionError("the compositor closed the connection")

    def remember_global(self, arguments: bytes) -> None:
        name = struct.unpack_from("<I", arguments)[0]
        interface, offset = decoded_string(arguments, WORD_BYTES)
        version = struct.unpack_from("<I", arguments, offset)[0]
        self.globals[interface] = (name, version)

    def bind(self, interface: str) -> int:
        name, version = self.globals[interface]
        object_id = self.new_object_id()
        arguments = struct.pack("<I", name) + encoded_string(interface) + struct.pack("<II", version, object_id)
        self.send(self.registry_id, WL_REGISTRY_BIND, arguments)
        return object_id

    def close(self) -> None:
        self.connection.close()


def ask_to_lock(client: WaylandConnection) -> tuple[int, bool]:
    manager_id = client.bind(SESSION_LOCK_MANAGER_INTERFACE)
    lock_id = client.new_object_id()
    client.send(manager_id, SESSION_LOCK_MANAGER_LOCK, struct.pack("<I", lock_id))
    events = client.round_trip()
    return lock_id, (lock_id, SESSION_LOCK_FINISHED, b"") in events


def claim_lock_surface(client: WaylandConnection, lock_id: int) -> None:
    compositor_id = client.bind("wl_compositor")
    output_id = client.bind("wl_output")
    surface_id = client.new_object_id()
    client.send(compositor_id, WL_COMPOSITOR_CREATE_SURFACE, struct.pack("<I", surface_id))
    lock_surface_id = client.new_object_id()
    client.send(lock_id, SESSION_LOCK_GET_LOCK_SURFACE, struct.pack("<III", lock_surface_id, surface_id, output_id))
    client.round_trip()


def try_to_unlock_with_a_refused_lock(socket_path: Path) -> None:
    client = WaylandConnection(socket_path)
    lock_id, was_refused = ask_to_lock(client)
    if not was_refused:
        raise RuntimeError("a second client was allowed to take the lock")
    claim_lock_surface(client, lock_id)
    client.send(lock_id, SESSION_LOCK_UNLOCK_AND_DESTROY)
    try:
        client.round_trip()
    except ConnectionError:
        pass
    client.close()


def globals_of_a_sandboxed_client(socket_path: Path) -> set[str]:
    creator = WaylandConnection(socket_path)
    manager_id = creator.bind(SECURITY_CONTEXT_MANAGER_INTERFACE)
    with tempfile.TemporaryDirectory(dir=socket_path.parent) as listener_directory:
        listener_path = Path(listener_directory) / "wayland"
        listener = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        listener.bind(str(listener_path))
        listener.listen(LISTEN_BACKLOG)
        close_read_end, close_write_end = os.pipe()
        context_id = creator.new_object_id()
        creator.send(
            manager_id,
            SECURITY_CONTEXT_MANAGER_CREATE_LISTENER,
            struct.pack("<I", context_id),
            [listener.fileno(), close_read_end],
        )
        creator.send(context_id, SECURITY_CONTEXT_COMMIT)
        creator.round_trip()
        sandboxed = WaylandConnection(listener_path)
        visible_globals = set(sandboxed.globals)
        sandboxed.close()
        os.close(close_write_end)
        os.close(close_read_end)
        listener.close()
    creator.close()
    return visible_globals


class InputMethodClient:
    def __init__(self, socket_path: Path) -> None:
        self.client = WaylandConnection(socket_path)
        seat_id = self.client.bind("wl_seat")
        manager_id = self.client.bind(INPUT_METHOD_MANAGER_INTERFACE)
        self.input_method_id = self.client.new_object_id()
        self.client.send(manager_id, INPUT_METHOD_MANAGER_GET_INPUT_METHOD, struct.pack("<II", seat_id, self.input_method_id))
        self.done_count = 0
        self.is_active = False
        self.surrounding_text = ""
        self.wait_for_events()

    def wait_for_events(self) -> None:
        for object_id, opcode, arguments in self.client.round_trip():
            if object_id != self.input_method_id:
                continue
            if opcode == INPUT_METHOD_SURROUNDING_TEXT:
                self.surrounding_text = decoded_string(arguments, 0)[0]
            if opcode == INPUT_METHOD_ACTIVATE:
                self.is_active = True
            if opcode == INPUT_METHOD_DONE:
                self.done_count += 1

    def commit_string(self, text: str) -> None:
        self.client.send(self.input_method_id, INPUT_METHOD_COMMIT_STRING, encoded_string(text))
        self.client.send(self.input_method_id, INPUT_METHOD_COMMIT, struct.pack("<I", self.done_count))
        self.client.round_trip()

    def show_popup(self, width: int, height: int, argb_pixel: bytes) -> None:
        compositor_id = self.client.bind("wl_compositor")
        shm_id = self.client.bind("wl_shm")
        surface_id = self.client.new_object_id()
        self.client.send(compositor_id, WL_COMPOSITOR_CREATE_SURFACE, struct.pack("<I", surface_id))
        popup_id = self.client.new_object_id()
        self.client.send(self.input_method_id, INPUT_METHOD_GET_INPUT_POPUP_SURFACE, struct.pack("<II", popup_id, surface_id))
        stride = width * BYTES_PER_PIXEL
        size = stride * height
        memory = os.memfd_create("input-method-popup")
        os.write(memory, argb_pixel * (width * height))
        pool_id = self.client.new_object_id()
        self.client.send(shm_id, WL_SHM_CREATE_POOL, struct.pack("<Ii", pool_id, size), [memory])
        buffer_id = self.client.new_object_id()
        self.client.send(pool_id, WL_SHM_POOL_CREATE_BUFFER, struct.pack("<IiiiiI", buffer_id, 0, width, height, stride, WL_SHM_FORMAT_ARGB8888))
        self.client.send(surface_id, WL_SURFACE_ATTACH, struct.pack("<Iii", buffer_id, 0, 0))
        self.client.send(surface_id, WL_SURFACE_COMMIT)
        self.client.round_trip()
        os.close(memory)

    def close(self) -> None:
        self.client.close()


class PointerConstraintClient:
    def __init__(self, socket_path: Path, width: int, height: int, argb_pixel: bytes) -> None:
        self.client = WaylandConnection(socket_path)
        self.wm_base_id = self.client.bind("xdg_wm_base")
        compositor_id = self.client.bind("wl_compositor")
        shm_id = self.client.bind("wl_shm")
        seat_id = self.client.bind("wl_seat")
        self.constraints_id = self.client.bind(POINTER_CONSTRAINTS_INTERFACE)
        relative_manager_id = self.client.bind(RELATIVE_POINTER_MANAGER_INTERFACE)
        self.pointer_id = self.client.new_object_id()
        self.client.send(seat_id, WL_SEAT_GET_POINTER, struct.pack("<I", self.pointer_id))
        self.relative_pointer_id = self.client.new_object_id()
        self.client.send(relative_manager_id, RELATIVE_POINTER_MANAGER_GET_RELATIVE_POINTER, struct.pack("<II", self.relative_pointer_id, self.pointer_id))
        self.surface_id = self.client.new_object_id()
        self.client.send(compositor_id, WL_COMPOSITOR_CREATE_SURFACE, struct.pack("<I", self.surface_id))
        self.xdg_surface_id = self.client.new_object_id()
        self.client.send(self.wm_base_id, XDG_WM_BASE_GET_XDG_SURFACE, struct.pack("<II", self.xdg_surface_id, self.surface_id))
        toplevel_id = self.client.new_object_id()
        self.client.send(self.xdg_surface_id, XDG_SURFACE_GET_TOPLEVEL, struct.pack("<I", toplevel_id))
        self.client.send(self.surface_id, WL_SURFACE_COMMIT)
        self.constraint_id = 0
        self.constraint_is_active = False
        self.pointer_motion_count = 0
        self.relative_motion = (0.0, 0.0)
        self.handle_events(self.client.round_trip(), then_map_with=(shm_id, width, height, argb_pixel))

    def handle_events(self, events: list[tuple[int, int, bytes]], then_map_with: tuple[int, int, int, bytes] | None = None) -> None:
        for object_id, opcode, arguments in events:
            if object_id == self.wm_base_id and opcode == XDG_WM_BASE_PING:
                self.client.send(self.wm_base_id, XDG_WM_BASE_PONG, arguments)
            if object_id == self.xdg_surface_id and opcode == XDG_SURFACE_CONFIGURE:
                self.client.send(self.xdg_surface_id, XDG_SURFACE_ACK_CONFIGURE, arguments)
                if then_map_with is not None:
                    self.attach_buffer(*then_map_with)
                    then_map_with = None
            if object_id == self.constraint_id and opcode == POINTER_CONSTRAINT_ACTIVATED:
                self.constraint_is_active = True
            if object_id == self.constraint_id and opcode == POINTER_CONSTRAINT_ACTIVATED + 1:
                self.constraint_is_active = False
            if object_id == self.pointer_id and opcode == WL_POINTER_MOTION:
                self.pointer_motion_count += 1
            if object_id == self.relative_pointer_id and opcode == RELATIVE_POINTER_MOTION:
                delta_x, delta_y = struct.unpack_from("<ii", arguments, 8)
                self.relative_motion = (
                    self.relative_motion[0] + delta_x / FIXED_POINT_UNITS_PER_PIXEL,
                    self.relative_motion[1] + delta_y / FIXED_POINT_UNITS_PER_PIXEL,
                )

    def attach_buffer(self, shm_id: int, width: int, height: int, argb_pixel: bytes) -> None:
        stride = width * BYTES_PER_PIXEL
        memory = os.memfd_create("pointer-constraint-window")
        os.write(memory, argb_pixel * (width * height))
        pool_id = self.client.new_object_id()
        self.client.send(shm_id, WL_SHM_CREATE_POOL, struct.pack("<Ii", pool_id, stride * height), [memory])
        buffer_id = self.client.new_object_id()
        self.client.send(pool_id, WL_SHM_POOL_CREATE_BUFFER, struct.pack("<IiiiiI", buffer_id, 0, width, height, stride, WL_SHM_FORMAT_ARGB8888))
        self.client.send(self.surface_id, WL_SURFACE_ATTACH, struct.pack("<Iii", buffer_id, 0, 0))
        self.client.send(self.surface_id, WL_SURFACE_COMMIT)
        os.close(memory)

    def constrain(self, request: int) -> None:
        self.constraint_id = self.client.new_object_id()
        arguments = struct.pack("<IIIII", self.constraint_id, self.surface_id, self.pointer_id, NO_OBJECT, POINTER_CONSTRAINT_PERSISTENT_LIFETIME)
        self.client.send(self.constraints_id, request, arguments)
        self.update()

    def lock(self) -> None:
        self.constrain(POINTER_CONSTRAINTS_LOCK_POINTER)

    def release(self) -> None:
        self.client.send(self.constraint_id, POINTER_CONSTRAINT_DESTROY)
        self.constraint_is_active = False
        self.update()

    def update(self) -> None:
        self.handle_events(self.client.round_trip())

    def forget_motion(self) -> None:
        self.update()
        self.pointer_motion_count = 0
        self.relative_motion = (0.0, 0.0)

    def close(self) -> None:
        self.client.close()
