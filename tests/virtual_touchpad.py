import os
import sys
import time
from dataclasses import dataclass

from evdev import AbsInfo, UInput
from evdev import ecodes as codes

COMMAND_PIPE = "/run/champ-de-mars-e2e-touchpad"
COMMAND_PIPE_MODE = 0o666
UNITS_PER_MILLIMETRE = 40
TOUCHPAD_WIDTH_MILLIMETRES = 110
TOUCHPAD_HEIGHT_MILLIMETRES = 70
TOUCHPAD_WIDTH = TOUCHPAD_WIDTH_MILLIMETRES * UNITS_PER_MILLIMETRE
TOUCHPAD_HEIGHT = TOUCHPAD_HEIGHT_MILLIMETRES * UNITS_PER_MILLIMETRE
SLOT_COUNT = 5
LARGEST_TRACKING_ID = 65535
LIFTED_TRACKING_ID = -1
FINGER_COUNT = 3
FINGER_SPACING_MILLIMETRES = 18
FRAME_INTERVAL_SECONDS = 0.01
USB_BUS = 0x03
BUSTYPE_VENDOR_PRODUCT = (USB_BUS, 0x1234, 0x5678)


@dataclass
class Swipe:
    right_millimetres: float
    down_millimetres: float
    frame_count: int
    lifts_at_the_end: bool


SWIPES = {
    "up": Swipe(0, -25, 10, True),
    "down": Swipe(0, 25, 10, True),
    "left": Swipe(-50, 0, 15, True),
    "right": Swipe(50, 0, 15, True),
    "hold-partway-up": Swipe(0, -12, 80, False),
    "hold-partway-left": Swipe(-14, 0, 80, False),
}


PLAYLIST = [
    "up",
    "up",
    "down",
    "down",
    "hold-partway-up",
    "lift",
    "hold-partway-left",
    "lift",
    "left",
    "right",
]


def absolute_axis(largest_value: int) -> AbsInfo:
    return AbsInfo(value=0, min=0, max=largest_value, fuzz=0, flat=0, resolution=UNITS_PER_MILLIMETRE)


def create_touchpad() -> UInput:
    capabilities = {
        codes.EV_KEY: [
            codes.BTN_LEFT,
            codes.BTN_TOUCH,
            codes.BTN_TOOL_FINGER,
            codes.BTN_TOOL_DOUBLETAP,
            codes.BTN_TOOL_TRIPLETAP,
            codes.BTN_TOOL_QUADTAP,
        ],
        codes.EV_ABS: [
            (codes.ABS_X, absolute_axis(TOUCHPAD_WIDTH)),
            (codes.ABS_Y, absolute_axis(TOUCHPAD_HEIGHT)),
            (codes.ABS_MT_SLOT, AbsInfo(0, 0, SLOT_COUNT - 1, 0, 0, 0)),
            (codes.ABS_MT_TRACKING_ID, AbsInfo(0, 0, LARGEST_TRACKING_ID, 0, 0, 0)),
            (codes.ABS_MT_POSITION_X, absolute_axis(TOUCHPAD_WIDTH)),
            (codes.ABS_MT_POSITION_Y, absolute_axis(TOUCHPAD_HEIGHT)),
        ],
    }
    bustype, vendor, product = BUSTYPE_VENDOR_PRODUCT
    return UInput(
        capabilities,
        name="champ-de-mars e2e touchpad",
        bustype=bustype,
        vendor=vendor,
        product=product,
        input_props=[codes.INPUT_PROP_POINTER, codes.INPUT_PROP_BUTTONPAD],
    )


class Touchpad:
    def __init__(self) -> None:
        self.device = create_touchpad()
        self.next_tracking_id = 1
        self.finger_positions: list[tuple[int, int]] = []

    def report_positions(self) -> None:
        for slot, (x, y) in enumerate(self.finger_positions):
            self.device.write(codes.EV_ABS, codes.ABS_MT_SLOT, slot)
            self.device.write(codes.EV_ABS, codes.ABS_MT_POSITION_X, x)
            self.device.write(codes.EV_ABS, codes.ABS_MT_POSITION_Y, y)
        first_x, first_y = self.finger_positions[0]
        self.device.write(codes.EV_ABS, codes.ABS_X, first_x)
        self.device.write(codes.EV_ABS, codes.ABS_Y, first_y)
        self.device.syn()

    def put_fingers_down(self, swipe: Swipe) -> None:
        spacing = FINGER_SPACING_MILLIMETRES * UNITS_PER_MILLIMETRE
        start_x = TOUCHPAD_WIDTH // 2 - spacing - round(swipe.right_millimetres * UNITS_PER_MILLIMETRE / 2)
        start_y = TOUCHPAD_HEIGHT // 2 - round(swipe.down_millimetres * UNITS_PER_MILLIMETRE / 2)
        self.finger_positions = [(start_x + finger * spacing, start_y) for finger in range(FINGER_COUNT)]
        for slot in range(FINGER_COUNT):
            self.device.write(codes.EV_ABS, codes.ABS_MT_SLOT, slot)
            self.device.write(codes.EV_ABS, codes.ABS_MT_TRACKING_ID, self.next_tracking_id)
            self.next_tracking_id += 1
        self.device.write(codes.EV_KEY, codes.BTN_TOUCH, 1)
        self.device.write(codes.EV_KEY, codes.BTN_TOOL_TRIPLETAP, 1)
        self.report_positions()
        time.sleep(FRAME_INTERVAL_SECONDS)

    def move_fingers(self, swipe: Swipe) -> None:
        for frame in range(1, swipe.frame_count + 1):
            right = round(swipe.right_millimetres * UNITS_PER_MILLIMETRE * frame / swipe.frame_count)
            down = round(swipe.down_millimetres * UNITS_PER_MILLIMETRE * frame / swipe.frame_count)
            previous_right = round(swipe.right_millimetres * UNITS_PER_MILLIMETRE * (frame - 1) / swipe.frame_count)
            previous_down = round(swipe.down_millimetres * UNITS_PER_MILLIMETRE * (frame - 1) / swipe.frame_count)
            self.finger_positions = [
                (x + right - previous_right, y + down - previous_down) for x, y in self.finger_positions
            ]
            self.report_positions()
            time.sleep(FRAME_INTERVAL_SECONDS)

    def lift_fingers(self) -> None:
        if not self.finger_positions:
            return
        for slot in range(FINGER_COUNT):
            self.device.write(codes.EV_ABS, codes.ABS_MT_SLOT, slot)
            self.device.write(codes.EV_ABS, codes.ABS_MT_TRACKING_ID, LIFTED_TRACKING_ID)
        self.device.write(codes.EV_KEY, codes.BTN_TOUCH, 0)
        self.device.write(codes.EV_KEY, codes.BTN_TOOL_TRIPLETAP, 0)
        self.device.syn()
        self.finger_positions = []

    def play(self, command: str) -> None:
        if command == "lift":
            self.lift_fingers()
            return
        swipe = SWIPES[command]
        self.put_fingers_down(swipe)
        self.move_fingers(swipe)
        if swipe.lifts_at_the_end:
            self.lift_fingers()


def main() -> int:
    if os.path.exists(COMMAND_PIPE):
        os.unlink(COMMAND_PIPE)
    os.mkfifo(COMMAND_PIPE)
    os.chmod(COMMAND_PIPE, COMMAND_PIPE_MODE)
    touchpad = Touchpad()
    print("the e2e touchpad is ready", flush=True)
    for command in PLAYLIST:
        with open(COMMAND_PIPE) as next_step_requests:
            next_step_requests.readline()
        touchpad.play(command)
        print(f"the e2e touchpad played {command}", flush=True)
    return 0


if __name__ == "__main__":
    sys.exit(main())
