#!/usr/bin/env python3
"""Asks the compositor for a display mode or scale, as wlr-randr would."""
import os
import struct
import sys
from pathlib import Path

sys.dont_write_bytecode = True

from wayland_wire import FIXED_POINT_UNITS_PER_PIXEL, WaylandConnection

MANAGER_INTERFACE = "zwlr_output_manager_v1"
MANAGER_HEAD = 0
MANAGER_DONE = 1
MANAGER_CREATE_CONFIGURATION = 0
HEAD_MODE = 3
MODE_SIZE = 0
CONFIGURATION_ENABLE_HEAD = 0
CONFIGURATION_APPLY = 2
CONFIGURATION_SUCCEEDED = 0
CONFIGURATION_HEAD_SET_MODE = 0
CONFIGURATION_HEAD_SET_SCALE = 4


def apply(wanted_size: tuple[int, int] | None, wanted_scale: float | None) -> bool:
    socket_path = Path(os.environ["XDG_RUNTIME_DIR"]) / os.environ["WAYLAND_DISPLAY"]
    connection = WaylandConnection(socket_path)
    manager = connection.bind(MANAGER_INTERFACE)
    heads: list[int] = []
    mode_sizes: dict[int, tuple[int, int]] = {}
    serial = 0
    for object_id, opcode, arguments in connection.round_trip():
        if object_id == manager and opcode == MANAGER_HEAD:
            heads.append(struct.unpack("<I", arguments)[0])
        if object_id == manager and opcode == MANAGER_DONE:
            serial = struct.unpack("<I", arguments)[0]
        if object_id in heads and opcode == HEAD_MODE:
            mode_sizes[struct.unpack("<I", arguments)[0]] = (0, 0)
        if object_id in mode_sizes and opcode == MODE_SIZE:
            mode_sizes[object_id] = struct.unpack("<ii", arguments)

    configuration = connection.new_object_id()
    connection.send(manager, MANAGER_CREATE_CONFIGURATION, struct.pack("<II", configuration, serial))
    configuration_head = connection.new_object_id()
    connection.send(configuration, CONFIGURATION_ENABLE_HEAD, struct.pack("<II", configuration_head, heads[0]))
    if wanted_size is not None:
        mode = next(mode for mode, size in mode_sizes.items() if size == wanted_size)
        connection.send(configuration_head, CONFIGURATION_HEAD_SET_MODE, struct.pack("<I", mode))
    if wanted_scale is not None:
        connection.send(configuration_head, CONFIGURATION_HEAD_SET_SCALE, struct.pack("<i", int(wanted_scale * FIXED_POINT_UNITS_PER_PIXEL)))
    connection.send(configuration, CONFIGURATION_APPLY)
    return any(object_id == configuration and opcode == CONFIGURATION_SUCCEEDED for object_id, opcode, _ in connection.round_trip())


def main() -> int:
    setting, value = sys.argv[1:3]
    if setting == "mode":
        width, height = value.split("x")
        return 0 if apply((int(width), int(height)), None) else 1
    return 0 if apply(None, float(value)) else 1


if __name__ == "__main__":
    sys.exit(main())
