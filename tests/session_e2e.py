#!/usr/bin/env python3
import os
import platform
import shutil
import socket
import struct
import subprocess
import sys
import tempfile
import time
import zlib
from dataclasses import dataclass
from pathlib import Path

from virtual_touchpad import COMMAND_PIPE, PLAYLIST

REPOSITORY_ROOT = Path(__file__).resolve().parent.parent
COMPOSITOR_BINARY = REPOSITORY_ROOT / "target" / "release" / "champ-de-mars"
ARTIFACTS_DIRECTORY = REPOSITORY_ROOT / "target" / "e2e"
GUEST_USER = os.environ["USER"]
KERNEL_RELEASE = platform.release()
KERNEL_IMAGE = Path(f"/boot/vmlinuz-{KERNEL_RELEASE}")
HOST_MODULES_DIRECTORY = Path(f"/lib/modules/{KERNEL_RELEASE}/kernel")
INITRAMFS_MODULES = [
    "fs/netfs/netfs.ko.xz",
    "net/9p/9pnet.ko.xz",
    "net/9p/9pnet_virtio.ko.xz",
    "fs/9p/9p.ko.xz",
    "fs/overlayfs/overlay.ko.xz",
]
INITRAMFS_PROGRAMS = ["bash", "mount", "switch_root", "mkdir", "cp", "kmod"]
SERVICES_DISABLED_IN_GUEST = [
    "gdm.service",
    "getty@tty1.service",
    "autovt@tty1.service",
    "serial-getty@ttyS0.service",
    "kmsconvt@tty1.service",
    "NetworkManager.service",
    "NetworkManager-wait-online.service",
    "firewalld.service",
    "abrtd.service",
    "ModemManager.service",
    "bluetooth.service",
    "cups.service",
    "libvirtd.service",
    "sshd.service",
    "systemd-suspend.service",
]
EXECUTABLE_WITHOUT_SETUID_MODE = 0o755
COMPOSITOR_READY_LOG_LINE = "listening on WAYLAND_DISPLAY"
GUEST_MEMORY_MEGABYTES = 4096
GUEST_CPU_COUNT = 4

WALLPAPER_GUEST_PATH = "/champ-de-mars-e2e-wallpaper.png"
WALLPAPER_WIDTH = 200
WALLPAPER_HEIGHT = 100
WALLPAPER_CROPPED_BAND_WIDTH = 10
WALLPAPER_CROPPED_BAND_PIXEL = bytes((200, 30, 30))
BACKGROUND_PIXEL = bytes((40, 120, 90))
BACKGROUND_COLOR_TOLERANCE = 1
EMPTY_DESKTOP_MINIMUM_BACKGROUND_RATIO = 0.99
MAXIMIZED_WINDOW_MAXIMUM_BACKGROUND_RATIO = 0.01
SECOND_WINDOW_MINIMUM_COVERED_RATIO = 0.1
SAME_SCREEN_MAXIMUM_DIFFERENCE_RATIO = 0.03
SETTLED_SCREEN_MAXIMUM_DIFFERENCE_RATIO = 0.002
TYPED_TEXT_MINIMUM_DIFFERENCE_RATIO = 0.0001

BOOT_TIMEOUT_SECONDS = 180
OUTPUT_ARRANGEMENT_CLIENT = REPOSITORY_ROOT / "tests" / "output_arrangement_client.py"
SMALLER_MODE_WIDTH = 1024
SMALLER_MODE_HEIGHT = 768
GNOME_DISPLAY_SETTINGS_CLIENT = REPOSITORY_ROOT / "tests" / "gnome_display_settings_client.js"
VIRTUAL_TOUCHPAD = REPOSITORY_ROOT / "tests" / "virtual_touchpad.py"
LARGER_SCALE = 2
UNSCALED = 1
GNOME_SETTINGS_SAVED_LOG_LINE = f"GNOME display settings saved scale {UNSCALED} and kept 1 other arrangement"
ARRANGEMENT_OF_OTHER_DISPLAYS = """<monitors version="2">
  <configuration>
    <layoutmode>logical</layoutmode>
    <logicalmonitor>
      <x>0</x>
      <y>0</y>
      <scale>1</scale>
      <primary>yes</primary>
      <monitor>
        <monitorspec>
          <connector>DP-9</connector>
          <vendor>ABC</vendor>
          <product>Elsewhere</product>
          <serial>0x00000001</serial>
        </monitorspec>
        <mode>
          <width>1920</width>
          <height>1080</height>
          <rate>60.000</rate>
        </mode>
      </monitor>
    </logicalmonitor>
  </configuration>
</monitors>
"""
IDLE_SECONDS_BEFORE_DISPLAYS_POWER_OFF = 30
IDLE_SECONDS_BEFORE_SUSPEND = 50
POWER_OFF_LOG_LINE = "off while idle"
POWER_ON_LOG_LINE = "back on"
SUSPEND_LOG_LINE = "asking systemd to suspend"
STEP_TIMEOUT_SECONDS = 60
POLL_INTERVAL_SECONDS = 1.0
POPUP_ANIMATION_SECONDS = 2.0
KEY_HOLD_MILLISECONDS = 150
MONITOR_REPLY_SETTLE_SECONDS = 0.2
POINTER_STEP_PIXELS = 60
POINTER_STEP_MAXIMUM_COUNT = 30


@dataclass
class Screen:
    width: int
    height: int
    pixels: bytes

    @property
    def pixel_count(self) -> int:
        return self.width * self.height

    def background_ratio(self) -> float:
        background_pixel_count = sum(
            1
            for offset in range(0, len(self.pixels), 3)
            if all(
                abs(self.pixels[offset + channel] - BACKGROUND_PIXEL[channel]) <= BACKGROUND_COLOR_TOLERANCE
                for channel in range(3)
            )
        )
        return background_pixel_count / self.pixel_count

    def difference_ratio(self, other: "Screen") -> float:
        different_pixel_count = sum(
            1
            for offset in range(0, len(self.pixels), 3)
            if self.pixels[offset : offset + 3] != other.pixels[offset : offset + 3]
        )
        return different_pixel_count / self.pixel_count


def read_ppm(path: Path) -> Screen:
    data = path.read_bytes()
    magic, width, height, _maximum_value, pixels = data.split(maxsplit=4)
    assert magic == b"P6"
    return Screen(int(width), int(height), pixels)


def copy_program_with_libraries(program_name: str, initramfs_root: Path) -> None:
    program_path = Path(shutil.which(program_name) or "").resolve()
    copied_program = initramfs_root / "usr/bin" / program_name
    shutil.copy(program_path, copied_program)
    copied_program.chmod(EXECUTABLE_WITHOUT_SETUID_MODE)
    linked_libraries = subprocess.run(["ldd", program_path], capture_output=True, text=True, check=True).stdout
    for line in linked_libraries.splitlines():
        library_path = next((word for word in line.split() if word.startswith("/")), None)
        if library_path is not None:
            shutil.copy2(Path(library_path).resolve(), initramfs_root / "usr/lib64" / Path(library_path).name)


def png_chunk(chunk_type: bytes, chunk_data: bytes) -> bytes:
    checksum = zlib.crc32(chunk_type + chunk_data)
    return struct.pack(">I", len(chunk_data)) + chunk_type + chunk_data + struct.pack(">I", checksum)


def write_wallpaper_wider_than_display(path: Path) -> None:
    png_signature = b"\x89PNG\r\n\x1a\n"
    eight_bit_rgb_header = struct.pack(">IIBBBBB", WALLPAPER_WIDTH, WALLPAPER_HEIGHT, 8, 2, 0, 0, 0)
    no_filter_byte = b"\x00"
    middle_width = WALLPAPER_WIDTH - 2 * WALLPAPER_CROPPED_BAND_WIDTH
    row = (
        no_filter_byte
        + WALLPAPER_CROPPED_BAND_PIXEL * WALLPAPER_CROPPED_BAND_WIDTH
        + BACKGROUND_PIXEL * middle_width
        + WALLPAPER_CROPPED_BAND_PIXEL * WALLPAPER_CROPPED_BAND_WIDTH
    )
    path.write_bytes(
        png_signature
        + png_chunk(b"IHDR", eight_bit_rgb_header)
        + png_chunk(b"IDAT", zlib.compress(row * WALLPAPER_HEIGHT))
        + png_chunk(b"IEND", b"")
    )


def write_guest_files(guest_files_root: Path) -> None:
    systemd_directory = guest_files_root / "etc/systemd/system"
    systemd_directory.mkdir(parents=True)
    for service_name in SERVICES_DISABLED_IN_GUEST:
        (systemd_directory / service_name).symlink_to("/dev/null")

    (guest_files_root / "etc/fstab").write_text("")
    locked_accounts = f"root:!:1::::::\n{GUEST_USER}:!:1::::::\n"
    (guest_files_root / "etc/shadow").write_text(locked_accounts)
    (guest_files_root / "etc/gshadow").write_text("")

    write_wallpaper_wider_than_display(guest_files_root / WALLPAPER_GUEST_PATH.lstrip("/"))
    settings_directory = guest_files_root / "guest-config/glib-2.0/settings"
    settings_directory.mkdir(parents=True)
    (guest_files_root / "guest-config/monitors.xml").write_text(ARRANGEMENT_OF_OTHER_DISPLAYS)
    (settings_directory / "keyfile").write_text(f"""
[org/gnome/desktop/background]
picture-uri='file://{WALLPAPER_GUEST_PATH}'

[org/gnome/desktop/session]
idle-delay=uint32 {IDLE_SECONDS_BEFORE_DISPLAYS_POWER_OFF}

[org/gnome/desktop/screensaver]
lock-enabled=false

[org/gnome/settings-daemon/plugins/power]
sleep-inactive-ac-timeout={IDLE_SECONDS_BEFORE_SUSPEND}
sleep-inactive-ac-type='suspend'

[org/gnome/settings-daemon/plugins/media-keys]
custom-keybindings=['/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/editor/', '/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/smaller-mode/', '/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/larger-scale/', '/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/gnome-unscaled/', '/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/restart/', '/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/abort-recovery/', '/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/crash/', '/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/touchpad/']

[org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/editor]
binding='<Super>Return'
command='gnome-text-editor --standalone'

[org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/smaller-mode]
name='smaller mode'
binding='<Super>F9'
command='python3 {OUTPUT_ARRANGEMENT_CLIENT} mode {SMALLER_MODE_WIDTH}x{SMALLER_MODE_HEIGHT}'

[org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/larger-scale]
name='larger scale'
binding='<Super>F8'
command='python3 {OUTPUT_ARRANGEMENT_CLIENT} scale {LARGER_SCALE}'

[org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/gnome-unscaled]
name='unscaled through GNOME Settings'
binding='<Super>F7'
command='gjs {GNOME_DISPLAY_SETTINGS_CLIENT} {UNSCALED}'

[org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/restart]
name='restart the compositor in place'
binding='<Super>F4'
command='pkill --signal USR1 --exact {COMPOSITOR_BINARY.name}'

[org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/abort-recovery]
name='recover from SIGABRT'
binding='<Super>F3'
command='pkill --signal ABRT --exact {COMPOSITOR_BINARY.name}'

[org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/crash]
name='crash the compositor'
binding='<Super>F6'
command='pkill --signal SEGV --newest --exact {COMPOSITOR_BINARY.name}'

[org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/touchpad]
name='play the next touchpad swipe'
binding='<Super>F5'
command='sh -c "echo next > {COMMAND_PIPE}"'
""")

    (systemd_directory / "champ-de-mars-under-test.service").write_text(f"""
[Unit]
After=systemd-user-sessions.service systemd-logind.service dbus.service plymouth-quit-wait.service plymouth-quit.service

[Service]
Type=idle
User={GUEST_USER}
PAMName=login
TTYPath=/dev/tty1
TTYVTDisallocate=no
StandardInput=tty-fail
StandardOutput=file:/dev/ttyS0
StandardError=inherit
UtmpIdentifier=tty1
UtmpMode=user
WorkingDirectory=/home/{GUEST_USER}
Environment=XKB_DEFAULT_LAYOUT=us
Environment=GTK_A11Y=none
Environment=XDG_CONFIG_HOME=/tmp/guest-config
Environment=XDG_DATA_HOME=/tmp/guest-data
Environment=XDG_CACHE_HOME=/tmp/guest-cache
Environment=XDG_STATE_HOME=/tmp/guest-state
Environment=GSETTINGS_BACKEND=keyfile
ExecStartPre=/bin/cp -r /guest-config /tmp/guest-config
ExecStart={COMPOSITOR_BINARY} --session -- gnome-calculator
ExecStopPost=+/bin/sh -c 'echo COMPOSITOR_EXIT_STATUS=$$EXIT_STATUS > /dev/ttyS0'

[Install]
WantedBy=multi-user.target
""")
    (systemd_directory / "champ-de-mars-e2e-touchpad.service").write_text(f"""
[Unit]
Before=champ-de-mars-under-test.service

[Service]
ExecStart=/usr/bin/python3 {VIRTUAL_TOUCHPAD}
StandardOutput=file:/dev/ttyS0
StandardError=inherit
""")
    wants_directory = systemd_directory / "multi-user.target.wants"
    wants_directory.mkdir()
    (wants_directory / "champ-de-mars-e2e-touchpad.service").symlink_to(
        "/etc/systemd/system/champ-de-mars-e2e-touchpad.service"
    )
    (wants_directory / "champ-de-mars-under-test.service").symlink_to(
        "/etc/systemd/system/champ-de-mars-under-test.service"
    )


def build_initramfs(work_directory: Path) -> Path:
    initramfs_root = work_directory / "initramfs"
    for directory in ["usr/bin", "usr/lib64", "proc", "sys", "dev", "modules", "guest-files"]:
        (initramfs_root / directory).mkdir(parents=True)
    (initramfs_root / "bin").symlink_to("usr/bin")
    (initramfs_root / "lib64").symlink_to("usr/lib64")
    (initramfs_root / "usr/bin/insmod").symlink_to("kmod")

    for program_name in INITRAMFS_PROGRAMS:
        copy_program_with_libraries(program_name, initramfs_root)
    for module_path in INITRAMFS_MODULES:
        shutil.copy2(HOST_MODULES_DIRECTORY / module_path, initramfs_root / "modules")

    write_guest_files(initramfs_root / "guest-files")

    module_loads = "\n".join(f"insmod /modules/{Path(module).name}" for module in INITRAMFS_MODULES)
    init_script = initramfs_root / "init"
    init_script.write_text(f"""#!/bin/bash
export PATH=/usr/bin
mount -t proc proc /proc
mount -t sysfs sysfs /sys
mount -t devtmpfs devtmpfs /dev
{module_loads}
mkdir -p /mnt/host /mnt/writable /newroot
mount -t 9p -o trans=virtio,version=9p2000.L,ro,msize=1048576,cache=loose hostroot /mnt/host
mount -t tmpfs tmpfs /mnt/writable
mkdir -p /mnt/writable/upper /mnt/writable/work
mount -t overlay overlay -o lowerdir=/mnt/host,upperdir=/mnt/writable/upper,workdir=/mnt/writable/work,index=off,xino=off,metacopy=off,redirect_dir=off /newroot
cp -a /guest-files/. /newroot/
exec switch_root /newroot /usr/lib/systemd/systemd
""")
    init_script.chmod(0o755)

    initramfs_image = work_directory / "initramfs.cpio"
    file_list = subprocess.run(
        ["find", ".", "-print0"], cwd=initramfs_root, capture_output=True, check=True
    ).stdout
    with initramfs_image.open("wb") as image:
        subprocess.run(
            ["cpio", "--null", "-o", "-H", "newc", "--quiet", "--owner", "0:0"],
            cwd=initramfs_root,
            input=file_list,
            stdout=image,
            check=True,
        )
    return initramfs_image


class VirtualMachine:
    def __init__(self, work_directory: Path) -> None:
        self.work_directory = work_directory
        self.monitor_path = work_directory / "monitor.sock"
        self.serial_log = ARTIFACTS_DIRECTORY / "serial.log"
        self.screen_dump = work_directory / "screen.ppm"
        self.process = subprocess.Popen(
            [
                "qemu-system-x86_64",
                "-machine", "q35,accel=kvm",
                "-cpu", "host",
                "-m", str(GUEST_MEMORY_MEGABYTES),
                "-smp", str(GUEST_CPU_COUNT),
                "-nic", "none",
                "-display", "none",
                "-vga", "none",
                "-device", "virtio-vga",
                "-device", "virtio-keyboard-pci",
                "-device", "virtio-mouse-pci",
                "-serial", f"file:{self.serial_log}",
                "-monitor", f"unix:{self.monitor_path},server=on,wait=off",
                "-virtfs", "local,path=/,mount_tag=hostroot,security_model=none,readonly=on,multidevs=remap",
                "-kernel", str(KERNEL_IMAGE),
                "-initrd", str(build_initramfs(work_directory)),
                "-append", "console=ttyS0 selinux=0 audit=0 systemd.unit=multi-user.target systemd.firstboot=off rw",
            ],
        )
        self.wait_for_monitor()

    def wait_for_monitor(self) -> None:
        deadline = time.monotonic() + STEP_TIMEOUT_SECONDS
        while not self.monitor_path.exists():
            if time.monotonic() > deadline:
                raise TimeoutError("the QEMU monitor socket never appeared")
            time.sleep(POLL_INTERVAL_SECONDS)

    def run_monitor_command(self, command: str) -> None:
        with socket.socket(socket.AF_UNIX) as monitor:
            monitor.connect(str(self.monitor_path))
            monitor.sendall(f"{command}\n".encode())
            time.sleep(MONITOR_REPLY_SETTLE_SECONDS)

    def press_keys(self, key_combination: str) -> None:
        self.run_monitor_command(f"sendkey {key_combination} {KEY_HOLD_MILLISECONDS}")

    def move_pointer_diagonally(self) -> None:
        self.run_monitor_command(f"mouse_move {POINTER_STEP_PIXELS} {POINTER_STEP_PIXELS}")

    def click_pointer(self) -> None:
        left_button_mask = 1
        no_buttons_mask = 0
        self.run_monitor_command(f"mouse_button {left_button_mask}")
        self.run_monitor_command(f"mouse_button {no_buttons_mask}")

    def capture_screen(self) -> Screen | None:
        self.screen_dump.unlink(missing_ok=True)
        self.run_monitor_command(f"screendump {self.screen_dump}")
        if not self.screen_dump.exists() or self.screen_dump.stat().st_size == 0:
            return None
        return read_ppm(self.screen_dump)

    def save_screenshot(self, name: str) -> None:
        self.run_monitor_command(f"screendump {ARTIFACTS_DIRECTORY / name}.png -f png")

    def serial_output(self) -> str:
        return self.serial_log.read_text(errors="replace")

    def stop(self) -> None:
        self.process.terminate()
        self.process.wait()


def wait_for_screen(machine: VirtualMachine, description: str, condition, timeout: float = STEP_TIMEOUT_SECONDS) -> Screen:
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        screen = machine.capture_screen()
        if screen is not None and condition(screen):
            print(f"ok: {description}", flush=True)
            return screen
        time.sleep(POLL_INTERVAL_SECONDS)
    machine.save_screenshot("failure")
    raise TimeoutError(f"timed out waiting until {description}; see {ARTIFACTS_DIRECTORY}")


def window_is_maximized(screen: Screen) -> bool:
    return screen.background_ratio() < MAXIMIZED_WINDOW_MAXIMUM_BACKGROUND_RATIO


def desktop_is_empty(screen: Screen) -> bool:
    return screen.background_ratio() > EMPTY_DESKTOP_MINIMUM_BACKGROUND_RATIO


def shows_windows_in_the_mosaic(screen: Screen) -> bool:
    return not window_is_maximized(screen) and not desktop_is_empty(screen)


def wait_for_settled_screen(machine: VirtualMachine, description: str, condition=lambda screen: True) -> Screen:
    previous_screen: list[Screen] = []

    def matches_previous(screen: Screen) -> bool:
        is_settled = bool(previous_screen) and screen.difference_ratio(previous_screen[-1]) < SETTLED_SCREEN_MAXIMUM_DIFFERENCE_RATIO
        previous_screen.append(screen)
        return is_settled and condition(screen)

    return wait_for_screen(machine, description, matches_previous)


RESTART_AFTER_CRASH_LOG_LINE = "the compositor crashed (signal: 11 (SIGSEGV)"
RESTART_IN_PLACE_LOG_LINE = "restarted, keeping the apps that were open"


def wait_for_new_log_line(machine: VirtualMachine, log_line: str, description: str, lines_so_far: int | None = None) -> None:
    if lines_so_far is None:
        lines_so_far = machine.serial_output().count(log_line)
    deadline = time.monotonic() + STEP_TIMEOUT_SECONDS
    while machine.serial_output().count(log_line) == lines_so_far:
        if time.monotonic() > deadline:
            raise TimeoutError(f"timed out waiting until {description}")
        time.sleep(POLL_INTERVAL_SECONDS)
    print(f"ok: {description}", flush=True)


def wait_for_log_line(machine: VirtualMachine, log_line: str, description: str) -> None:
    deadline = time.monotonic() + STEP_TIMEOUT_SECONDS
    while log_line not in machine.serial_output():
        if time.monotonic() > deadline:
            raise TimeoutError(f"timed out waiting until {description}")
        time.sleep(POLL_INTERVAL_SECONDS)
    print(f"ok: {description}", flush=True)


def wait_for_compositor_to_start(machine: VirtualMachine) -> None:
    deadline = time.monotonic() + BOOT_TIMEOUT_SECONDS
    while COMPOSITOR_READY_LOG_LINE not in machine.serial_output():
        if time.monotonic() > deadline:
            raise TimeoutError("the compositor never started in the guest")
        time.sleep(POLL_INTERVAL_SECONDS)
    print("ok: the compositor started inside a real logind session", flush=True)


def click_until_calculator_reacts(machine: VirtualMachine, calculator_screen: Screen) -> Screen:
    for _ in range(POINTER_STEP_MAXIMUM_COUNT):
        machine.move_pointer_diagonally()
        machine.click_pointer()
        time.sleep(POLL_INTERVAL_SECONDS)
        screen = machine.capture_screen()
        if screen is not None and screen.difference_ratio(calculator_screen) > SETTLED_SCREEN_MAXIMUM_DIFFERENCE_RATIO:
            print("ok: pointer motion and clicks press a calculator button", flush=True)
            return wait_for_settled_screen(machine, "the calculator reacted to the click", window_is_maximized)
    machine.save_screenshot("failure")
    raise TimeoutError("clicking across the calculator never changed it")


def play_next_touchpad_swipe(machine: VirtualMachine, swipe_name: str) -> None:
    log_line = f"the e2e touchpad played {swipe_name}"
    lines_so_far = machine.serial_output().count(log_line)
    machine.press_keys("meta_l-f5")
    wait_for_new_log_line(machine, log_line, f"the virtual touchpad plays {swipe_name}", lines_so_far)


def differs_from(screen: Screen, *others: Screen) -> bool:
    return all(screen.difference_ratio(other) > SAME_SCREEN_MAXIMUM_DIFFERENCE_RATIO for other in others)


def check_touchpad_swipes(machine: VirtualMachine, mosaic_screen: Screen) -> None:
    def shows_the_mosaic(screen: Screen) -> bool:
        return screen.difference_ratio(mosaic_screen) <= SAME_SCREEN_MAXIMUM_DIFFERENCE_RATIO

    play_next_touchpad_swipe(machine, "up")
    overview_screen = wait_for_settled_screen(
        machine, "a quick three-finger swipe up opens the overview", lambda screen: differs_from(screen, mosaic_screen)
    )
    machine.save_screenshot("6a-overview-swiped-open")
    play_next_touchpad_swipe(machine, "up")
    wait_for_settled_screen(
        machine,
        "another swipe up goes on from the overview to the app grid",
        lambda screen: differs_from(screen, mosaic_screen, overview_screen),
    )
    machine.save_screenshot("6a-app-grid-swiped-open")
    play_next_touchpad_swipe(machine, "down")
    wait_for_settled_screen(
        machine,
        "a swipe down goes back from the app grid to the overview",
        lambda screen: screen.difference_ratio(overview_screen) <= SAME_SCREEN_MAXIMUM_DIFFERENCE_RATIO,
    )
    play_next_touchpad_swipe(machine, "down")
    wait_for_settled_screen(machine, "a quick three-finger swipe down closes the overview", shows_the_mosaic)

    play_next_touchpad_swipe(machine, "hold-partway-up")
    wait_for_settled_screen(
        machine,
        "fingers resting partway up hold the overview half open",
        lambda screen: differs_from(screen, mosaic_screen, overview_screen),
    )
    machine.save_screenshot("6b-overview-held-partway")
    play_next_touchpad_swipe(machine, "lift")
    wait_for_settled_screen(machine, "lifting resting fingers short of halfway lets the overview fall back closed", shows_the_mosaic)

    play_next_touchpad_swipe(machine, "hold-partway-left")
    wait_for_settled_screen(
        machine,
        "fingers resting partway left hold the next workspace partly slid in",
        lambda screen: differs_from(screen, mosaic_screen) and not desktop_is_empty(screen),
    )
    machine.save_screenshot("6c-workspace-held-partway")
    play_next_touchpad_swipe(machine, "lift")
    wait_for_settled_screen(machine, "lifting resting fingers short of halfway slides the calculator back", shows_the_mosaic)

    play_next_touchpad_swipe(machine, "left")
    wait_for_settled_screen(machine, "a quick three-finger swipe left goes to the empty next workspace", desktop_is_empty)
    play_next_touchpad_swipe(machine, "right")
    wait_for_settled_screen(machine, "a quick three-finger swipe right comes back to the calculator", shows_the_mosaic)


def run_scenario(machine: VirtualMachine) -> None:
    wait_for_compositor_to_start(machine)
    mosaic_screen = wait_for_settled_screen(machine, "the startup calculator opens in the mosaic at its own size", shows_windows_in_the_mosaic)
    machine.save_screenshot("1-calculator-in-mosaic")

    machine.press_keys("meta_l-up")
    calculator_screen = wait_for_settled_screen(machine, "Super+Up maximizes the calculator over the whole display", window_is_maximized)
    machine.save_screenshot("2-calculator-maximized")

    for key in ["7", "asterisk", "6", "ret"]:
        machine.press_keys(key)
    calculator_screen = wait_for_screen(
        machine,
        "typing 7*6 reaches the focused calculator",
        lambda screen: screen.difference_ratio(calculator_screen) > TYPED_TEXT_MINIMUM_DIFFERENCE_RATIO,
    )
    calculator_screen = wait_for_settled_screen(machine, "the calculator shows the result", window_is_maximized)
    machine.save_screenshot("3-calculator-result")

    calculator_screen = click_until_calculator_reacts(machine, calculator_screen)
    machine.save_screenshot("4-calculator-clicked")

    machine.press_keys("f10")
    wait_for_screen(
        machine,
        "F10 opens the calculator's popup menu",
        lambda screen: screen.difference_ratio(calculator_screen) > SETTLED_SCREEN_MAXIMUM_DIFFERENCE_RATIO,
    )
    time.sleep(POPUP_ANIMATION_SECONDS)
    machine.save_screenshot("5-popup-menu-open")
    machine.press_keys("esc")
    wait_for_screen(
        machine,
        "Escape closes the popup menu",
        lambda screen: screen.difference_ratio(calculator_screen) < SETTLED_SCREEN_MAXIMUM_DIFFERENCE_RATIO,
    )

    machine.press_keys("meta_l-down")
    mosaic_screen = wait_for_settled_screen(machine, "Super+Down brings the calculator back to the mosaic", shows_windows_in_the_mosaic)
    machine.save_screenshot("6-calculator-restored")
    check_touchpad_swipes(machine, mosaic_screen)

    machine.press_keys("meta_l-ret")
    two_windows_screen = wait_for_settled_screen(
        machine,
        "Super+Return opens the text editor beside the calculator",
        lambda screen: shows_windows_in_the_mosaic(screen)
        and mosaic_screen.background_ratio() - screen.background_ratio() > SECOND_WINDOW_MINIMUM_COVERED_RATIO,
    )
    machine.save_screenshot("7-editor-beside-calculator")

    machine.press_keys("ctrl-t")
    wait_for_screen(
        machine,
        "Ctrl+T reaches the newly opened text editor",
        lambda screen: screen.difference_ratio(two_windows_screen) > TYPED_TEXT_MINIMUM_DIFFERENCE_RATIO,
    )
    two_windows_screen = wait_for_settled_screen(machine, "the editor finished opening its tab", shows_windows_in_the_mosaic)
    machine.save_screenshot("8-editor-new-tab")

    machine.press_keys("ctrl-alt-f2")
    other_virtual_terminal_screen = wait_for_screen(
        machine,
        "Ctrl+Alt+F2 leaves the session for another virtual terminal",
        lambda screen: screen.difference_ratio(two_windows_screen) > SAME_SCREEN_MAXIMUM_DIFFERENCE_RATIO,
    )
    machine.save_screenshot("9-other-virtual-terminal")

    machine.press_keys("ctrl-alt-f1")
    wait_for_settled_screen(
        machine,
        "Ctrl+Alt+F1 returns to a working session",
        lambda screen: screen.difference_ratio(two_windows_screen) < SAME_SCREEN_MAXIMUM_DIFFERENCE_RATIO,
    )
    machine.save_screenshot("10-session-restored")

    crashes_so_far = machine.serial_output().count(RESTART_AFTER_CRASH_LOG_LINE)
    machine.press_keys("meta_l-f4")
    wait_for_new_log_line(machine, RESTART_IN_PLACE_LOG_LINE, "Super+F4 restarts the compositor in place")
    wait_for_settled_screen(
        machine,
        "after the restart the calculator and the editor are still on screen",
        lambda screen: screen.difference_ratio(two_windows_screen) < SAME_SCREEN_MAXIMUM_DIFFERENCE_RATIO,
    )
    machine.save_screenshot("10-restarted-in-place")
    if machine.serial_output().count(RESTART_AFTER_CRASH_LOG_LINE) != crashes_so_far:
        raise RuntimeError("the restart crashed the compositor instead of keeping it")
    print("ok: the compositor restarted without crashing", flush=True)

    restarts_so_far = machine.serial_output().count(RESTART_IN_PLACE_LOG_LINE)
    machine.press_keys("meta_l-f3")
    wait_for_new_log_line(
        machine,
        RESTART_IN_PLACE_LOG_LINE,
        "Super+F3 recovers in place from SIGABRT",
        lines_so_far=restarts_so_far,
    )
    wait_for_settled_screen(
        machine,
        "after SIGABRT the calculator and the editor are still on screen",
        lambda screen: screen.difference_ratio(two_windows_screen) < SAME_SCREEN_MAXIMUM_DIFFERENCE_RATIO,
    )
    machine.save_screenshot("10-recovered-from-sigabrt")
    if machine.serial_output().count(RESTART_AFTER_CRASH_LOG_LINE) != crashes_so_far:
        raise RuntimeError("SIGABRT crashed the compositor instead of keeping it")
    print("ok: the compositor recovered from SIGABRT without crashing", flush=True)

    machine.press_keys("meta_l-f6")
    wait_for_new_log_line(machine, RESTART_AFTER_CRASH_LOG_LINE, "a crashed compositor is started again in the same session")
    two_windows_screen = wait_for_settled_screen(
        machine,
        "the calculator and the editor are open again after the crash",
        lambda screen: shows_windows_in_the_mosaic(screen)
        and mosaic_screen.background_ratio() - screen.background_ratio() > SECOND_WINDOW_MINIMUM_COVERED_RATIO,
    )
    machine.save_screenshot("10-recovered-from-crash")

    machine.press_keys("meta_l-q")
    wait_for_settled_screen(
        machine,
        "Super+Q closes the focused editor and leaves the calculator",
        lambda screen: shows_windows_in_the_mosaic(screen)
        and screen.background_ratio() - two_windows_screen.background_ratio() > SECOND_WINDOW_MINIMUM_COVERED_RATIO,
    )
    machine.press_keys("meta_l-q")
    wait_for_screen(machine, "closing every window reveals the wallpaper, zoomed to fill the display", desktop_is_empty)
    machine.save_screenshot("11-empty-desktop")

    unscaled_screen = wait_for_settled_screen(machine, "the empty desktop finished drawing", desktop_is_empty)
    machine.press_keys("meta_l-f8")
    wait_for_settled_screen(
        machine,
        "a display management client doubles the scale, which draws the panel larger",
        lambda screen: desktop_is_empty(screen) and screen.difference_ratio(unscaled_screen) > TYPED_TEXT_MINIMUM_DIFFERENCE_RATIO,
    )
    machine.save_screenshot("12-scale-doubled")
    machine.press_keys("meta_l-f7")
    wait_for_settled_screen(
        machine,
        "applying a scale the way GNOME's Settings does draws the desktop unscaled again",
        lambda screen: desktop_is_empty(screen) and screen.difference_ratio(unscaled_screen) <= SETTLED_SCREEN_MAXIMUM_DIFFERENCE_RATIO,
    )
    wait_for_log_line(machine, GNOME_SETTINGS_SAVED_LOG_LINE, "keeping that change saves it to GNOME's monitors.xml next to the arrangement saved for other displays")
    machine.press_keys("meta_l-f9")
    wait_for_settled_screen(
        machine,
        "a display management client switches the display to a smaller mode",
        lambda screen: (screen.width, screen.height) == (SMALLER_MODE_WIDTH, SMALLER_MODE_HEIGHT) and desktop_is_empty(screen),
    )
    machine.save_screenshot("13-smaller-mode")

    wait_for_new_log_line(machine, POWER_OFF_LOG_LINE, "an idle session powers its display off after GNOME's blank screen delay")
    machine.save_screenshot("14-display-powered-off")
    power_ons_so_far = machine.serial_output().count(POWER_ON_LOG_LINE)
    machine.press_keys("shift")
    wait_for_screen(
        machine,
        "a key press powers the display back on with the desktop on it",
        lambda screen: desktop_is_empty(screen) and machine.serial_output().count(POWER_ON_LOG_LINE) > power_ons_so_far,
    )
    wait_for_new_log_line(machine, SUSPEND_LOG_LINE, "an idle session asks systemd to suspend after GNOME's automatic suspend delay")

    machine.press_keys("meta_l-shift-e")
    deadline = time.monotonic() + STEP_TIMEOUT_SECONDS
    while "COMPOSITOR_EXIT_STATUS=0" not in machine.serial_output():
        if time.monotonic() > deadline:
            raise TimeoutError("Super+Shift+E did not exit the compositor cleanly")
        time.sleep(POLL_INTERVAL_SECONDS)
    print("ok: Super+Shift+E exits the compositor with status 0", flush=True)


def main() -> int:
    if not COMPOSITOR_BINARY.exists():
        print(f"build the compositor first: {COMPOSITOR_BINARY} is missing", file=sys.stderr)
        return 1
    shutil.rmtree(ARTIFACTS_DIRECTORY, ignore_errors=True)
    ARTIFACTS_DIRECTORY.mkdir(parents=True)

    with tempfile.TemporaryDirectory(prefix="champ-de-mars-e2e-") as work_directory:
        machine = VirtualMachine(Path(work_directory))
        try:
            run_scenario(machine)
        except TimeoutError as timeout_error:
            print(f"FAILED: {timeout_error}", file=sys.stderr)
            return 1
        finally:
            machine.stop()
    print(f"screenshots and the guest log are in {ARTIFACTS_DIRECTORY}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
