import os
import struct
import subprocess
import time

from nested_e2e import Scenario, compositor_socket_path, fill_host_with_compositor_window
from wayland_wire import WaylandConnection

WL_COMPOSITOR_CREATE_SURFACE = 0
WL_SHM_CREATE_POOL = 0
WL_SHM_POOL_CREATE_BUFFER = 0
WL_SURFACE_DESTROY = 0
WL_SURFACE_ATTACH = 1
WL_SURFACE_DAMAGE = 2
XDG_WM_BASE_GET_SURFACE = 2
XDG_WM_BASE_PING = 0
XDG_WM_BASE_PONG = 3
XDG_SURFACE_GET_TOPLEVEL = 1
PRESENTATION_CLOCK_ID = 0
TEST_PIXEL_XRGB = 0x0060A0E0
NANOSECONDS_PER_SECOND = 1_000_000_000
BUFFER_WIDTH = 320
BUFFER_HEIGHT = 240
PIXEL_BYTES = 4
SHM_XRGB8888 = 1
SURFACE_COMMIT = 6
PRESENTATION_FEEDBACK_REQUEST = 1
PRESENTATION_PRESENTED = 1
PRESENTATION_DISCARDED = 2
XDG_SURFACE_CONFIGURE = 0
XDG_SURFACE_ACK_CONFIGURE = 4
MONOTONIC_TIMESTAMP_TOLERANCE_SECONDS = 5


def run_scenario(scenario: Scenario, compositor: subprocess.Popen) -> None:
    fill_host_with_compositor_window()
    client = WaylandConnection(compositor_socket_path())
    buffer_descriptor = os.memfd_create("presentation-e2e")
    try:
        compositor_id = client.bind("wl_compositor")
        shell_id = client.bind("xdg_wm_base")
        shm_id = client.bind("wl_shm")
        presentation_id = client.bind("wp_presentation")
        events = client.round_trip()
        clocks = [struct.unpack("<I", arguments)[0] for object_id, opcode, arguments in events if object_id == presentation_id and opcode == PRESENTATION_CLOCK_ID]
        if clocks != [time.CLOCK_MONOTONIC]:
            raise RuntimeError(f"presentation must advertise CLOCK_MONOTONIC, got {clocks}")
        surface_id = client.new_object_id()
        client.send(compositor_id, WL_COMPOSITOR_CREATE_SURFACE, struct.pack("<I", surface_id))
        xdg_surface_id = client.new_object_id()
        client.send(shell_id, XDG_WM_BASE_GET_SURFACE, struct.pack("<II", xdg_surface_id, surface_id))
        toplevel_id = client.new_object_id()
        client.send(xdg_surface_id, XDG_SURFACE_GET_TOPLEVEL, struct.pack("<I", toplevel_id))
        client.send(surface_id, SURFACE_COMMIT)
        configured = False
        while not configured:
            for object_id, opcode, arguments in client.round_trip():
                if object_id == xdg_surface_id and opcode == XDG_SURFACE_CONFIGURE:
                    client.send(xdg_surface_id, XDG_SURFACE_ACK_CONFIGURE, arguments)
                    configured = True
        pixel_data = struct.pack("<I", TEST_PIXEL_XRGB) * BUFFER_WIDTH * BUFFER_HEIGHT
        os.write(buffer_descriptor, pixel_data)
        pool_id = client.new_object_id()
        client.send(shm_id, WL_SHM_CREATE_POOL, struct.pack("<II", pool_id, len(pixel_data)), [buffer_descriptor])
        buffer_id = client.new_object_id()
        stride = BUFFER_WIDTH * PIXEL_BYTES
        client.send(pool_id, WL_SHM_POOL_CREATE_BUFFER, struct.pack("<IiiiiI", buffer_id, 0, BUFFER_WIDTH, BUFFER_HEIGHT, stride, SHM_XRGB8888))
        feedback_id = client.new_object_id()
        client.send(presentation_id, PRESENTATION_FEEDBACK_REQUEST, struct.pack("<II", surface_id, feedback_id))
        client.send(surface_id, WL_SURFACE_ATTACH, struct.pack("<Iii", buffer_id, 0, 0))
        client.send(surface_id, WL_SURFACE_DAMAGE, struct.pack("<iiii", 0, 0, BUFFER_WIDTH, BUFFER_HEIGHT))
        client.send(surface_id, SURFACE_COMMIT)
        while True:
            object_id, opcode, arguments = client.next_event()
            if object_id == xdg_surface_id and opcode == XDG_SURFACE_CONFIGURE:
                client.send(xdg_surface_id, XDG_SURFACE_ACK_CONFIGURE, arguments)
            if object_id == shell_id and opcode == XDG_WM_BASE_PING:
                client.send(shell_id, XDG_WM_BASE_PONG, arguments)
            if object_id != feedback_id:
                continue
            if opcode == PRESENTATION_DISCARDED:
                raise RuntimeError("the displayed buffer was discarded")
            if opcode == PRESENTATION_PRESENTED:
                seconds_high, seconds_low, nanoseconds, refresh, sequence_high, sequence_low, flags = struct.unpack("<7I", arguments)
                timestamp = (seconds_high << 32 | seconds_low) + nanoseconds / NANOSECONDS_PER_SECOND
                if abs(timestamp - time.monotonic()) > MONOTONIC_TIMESTAMP_TOLERANCE_SECONDS:
                    raise RuntimeError(f"presentation timestamp {timestamp} is not monotonic clock time")
                if flags != 0 or refresh != 0:
                    raise RuntimeError("nested submission must not claim hardware presentation timing")
                print("ok: a real shared-memory window receives monotonic presentation feedback without false hardware flags", flush=True)
                break
        hidden_surface_id = client.new_object_id()
        client.send(compositor_id, WL_COMPOSITOR_CREATE_SURFACE, struct.pack("<I", hidden_surface_id))
        discarded_id = client.new_object_id()
        client.send(presentation_id, PRESENTATION_FEEDBACK_REQUEST, struct.pack("<II", hidden_surface_id, discarded_id))
        client.send(hidden_surface_id, SURFACE_COMMIT)
        client.send(hidden_surface_id, WL_SURFACE_DESTROY)
        while True:
            object_id, opcode, arguments = client.next_event()
            if object_id == discarded_id:
                if opcode != PRESENTATION_DISCARDED:
                    raise RuntimeError("a destroyed surface must discard its presentation feedback")
                print("ok: destroying an undisplayed surface discards its feedback", flush=True)
                break
    finally:
        os.close(buffer_descriptor)
        client.close()
    compositor.terminate()
    compositor.wait()
