import os
import signal
import subprocess
import time
from pathlib import Path

import nested_e2e as desktop

EDITOR_DESKTOP_FILE = "org.gnome.TextEditor.desktop"
# The stock desktop file starts the editor through D-Bus, where it would open on the host shell instead.
EDITOR_DESKTOP_ENTRY = f"""[Desktop Entry]
Type=Application
Name=Editor
Exec={desktop.EDITOR_COMMAND}
"""
SHORTEST_RUN_WORTH_RESTARTING_SECONDS = 30
SAME_WINDOWS_MAXIMUM_WALLPAPER_RATIO_DIFFERENCE = 0.02
SECOND_WINDOW_MINIMUM_COVERED_RATIO = 0.05
LOG_LINES_OF_A_RECOVERED_CRASH = [
    "the compositor crashed (signal: 6 (SIGABRT)",
    "reopening org.gnome.Calculator, which was open before the crash",
    "reopening org.gnome.TextEditor, which was open before the crash",
]


def wait_for_replacement_compositor(supervisor: subprocess.Popen, crashed_process_id: int) -> None:
    deadline = time.monotonic() + desktop.STEP_TIMEOUT_SECONDS
    while desktop.compositor_process_id(supervisor) in (None, crashed_process_id):
        if time.monotonic() > deadline:
            raise TimeoutError("no compositor replaced the crashed one")
        time.sleep(desktop.POLL_INTERVAL_SECONDS)


def run_scenario(scenario: desktop.Scenario, supervisor: subprocess.Popen) -> None:
    started_at = time.monotonic()
    applications_directory = Path(os.environ["XDG_DATA_HOME"]) / "applications"
    applications_directory.mkdir(parents=True, exist_ok=True)
    (applications_directory / EDITOR_DESKTOP_FILE).write_text(EDITOR_DESKTOP_ENTRY)
    desktop.move_pointer(desktop.LEFT_MONITOR_CENTER)
    desktop.fill_host_with_compositor_window()
    calculator_alone = scenario.wait_for_settled(
        "the calculator opens", lambda screen: desktop.shows_window(screen, desktop.LEFT_MONITOR)
    )
    calculator_alone_wallpaper_ratio = desktop.wallpaper_ratio(calculator_alone, desktop.LEFT_MONITOR)
    desktop.press_keys(desktop.KEY_LEFT_ALT, desktop.KEY_RETURN)
    both_apps = scenario.wait_for_settled(
        "the editor opens next to the calculator",
        lambda screen: calculator_alone_wallpaper_ratio - desktop.wallpaper_ratio(screen, desktop.LEFT_MONITOR)
        > SECOND_WINDOW_MINIMUM_COVERED_RATIO,
    )
    both_apps_wallpaper_ratio = desktop.wallpaper_ratio(both_apps, desktop.LEFT_MONITOR)

    time.sleep(max(0, SHORTEST_RUN_WORTH_RESTARTING_SECONDS - (time.monotonic() - started_at)))
    crashed_process_id = desktop.compositor_process_id(supervisor)
    os.kill(crashed_process_id, signal.SIGABRT)
    wait_for_replacement_compositor(supervisor, crashed_process_id)
    desktop.fill_host_with_compositor_window()
    desktop.move_pointer(desktop.LEFT_MONITOR_CENTER)
    scenario.wait_for_settled(
        "after an abort the compositor is back with the calculator and the editor",
        lambda screen: abs(desktop.wallpaper_ratio(screen, desktop.LEFT_MONITOR) - both_apps_wallpaper_ratio)
        <= SAME_WINDOWS_MAXIMUM_WALLPAPER_RATIO_DIFFERENCE,
    )

    log = (Path(os.environ["XDG_STATE_HOME"]) / "champ-de-mars" / "window.log").read_text()
    for log_line in LOG_LINES_OF_A_RECOVERED_CRASH:
        if log_line not in log:
            raise RuntimeError(f"the log doesn't say: {log_line}")
    print("ok: the log file tells about the crash and the reopened apps", flush=True)

    os.kill(desktop.compositor_process_id(supervisor), signal.SIGTERM)
    supervisor.wait(timeout=desktop.STEP_TIMEOUT_SECONDS)
    print("ok: a compositor asked to end isn't started again", flush=True)
