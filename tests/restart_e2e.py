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
SAME_WINDOWS_MAXIMUM_WALLPAPER_RATIO_DIFFERENCE = 0.02
SECOND_WINDOW_MINIMUM_COVERED_RATIO = 0.05
LOG_LINE_OF_A_RESTART = "restarted, keeping the apps that were open"
LOG_LINE_OF_A_REOPENED_APP = "reopening "


def window_log() -> str:
    return (Path(os.environ["XDG_STATE_HOME"]) / "champ-de-mars" / "window.log").read_text()


def wait_for_another_restart(restarts_so_far: int) -> None:
    deadline = time.monotonic() + desktop.STEP_TIMEOUT_SECONDS
    while window_log().count(LOG_LINE_OF_A_RESTART) <= restarts_so_far:
        if time.monotonic() > deadline:
            raise TimeoutError("the compositor never said it restarted")
        time.sleep(desktop.POLL_INTERVAL_SECONDS)


def application_process_ids() -> list[int]:
    process_ids = []
    for program in ("gnome-calculator", "gnome-text-editor"):
        found = subprocess.run(["pgrep", "-f", f"(^|/){program}( |$)"], capture_output=True, text=True)
        process_ids += sorted(int(process_id) for process_id in found.stdout.split())
    return process_ids


def run_scenario(scenario: desktop.Scenario, supervisor: subprocess.Popen) -> None:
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
    processes_before = application_process_ids()
    if not processes_before:
        raise RuntimeError("the apps aren't running before the restart")
    compositor_process_id = desktop.compositor_process_id(supervisor)

    restarts_so_far = window_log().count(LOG_LINE_OF_A_RESTART)
    os.kill(compositor_process_id, signal.SIGUSR1)
    wait_for_another_restart(restarts_so_far)
    if desktop.compositor_process_id(supervisor) != compositor_process_id:
        raise RuntimeError("the compositor started again as another process instead of restarting in place")
    print("ok: the same compositor process rebuilt its backend", flush=True)
    if application_process_ids() != processes_before:
        raise RuntimeError("the apps were started again instead of kept")
    print("ok: the apps kept running with their windows", flush=True)
    if LOG_LINE_OF_A_REOPENED_APP in window_log():
        raise RuntimeError("the log says an app was reopened")

    desktop.fill_host_with_compositor_window()
    desktop.move_pointer(desktop.LEFT_MONITOR_CENTER)
    scenario.wait_for_settled(
        "after the restart the calculator and the editor are still there",
        lambda screen: abs(desktop.wallpaper_ratio(screen, desktop.LEFT_MONITOR) - both_apps_wallpaper_ratio)
        <= SAME_WINDOWS_MAXIMUM_WALLPAPER_RATIO_DIFFERENCE,
    )

    restarts_so_far = window_log().count(LOG_LINE_OF_A_RESTART)
    os.kill(desktop.compositor_process_id(supervisor), signal.SIGABRT)
    wait_for_another_restart(restarts_so_far)
    if desktop.compositor_process_id(supervisor) != compositor_process_id:
        raise RuntimeError("SIGABRT started the compositor again as another process instead of keeping it")
    if application_process_ids() != processes_before:
        raise RuntimeError("SIGABRT started the apps again instead of keeping them")
    if LOG_LINE_OF_A_REOPENED_APP in window_log():
        raise RuntimeError("the log says an app was reopened after SIGABRT")
    print("ok: SIGABRT rebuilt the backend and kept the apps", flush=True)
    desktop.fill_host_with_compositor_window()
    desktop.move_pointer(desktop.LEFT_MONITOR_CENTER)
    scenario.wait_for_settled(
        "after SIGABRT the calculator and the editor are still there",
        lambda screen: abs(desktop.wallpaper_ratio(screen, desktop.LEFT_MONITOR) - both_apps_wallpaper_ratio)
        <= SAME_WINDOWS_MAXIMUM_WALLPAPER_RATIO_DIFFERENCE,
    )

    desktop.press_keys(desktop.KEY_LEFT_ALT, desktop.KEY_PAGE_DOWN)
    scenario.wait_for_settled(
        "the keyboard still reaches the restarted compositor",
        lambda screen: desktop.shows_wallpaper(screen, desktop.LEFT_MONITOR),
    )

    os.kill(desktop.compositor_process_id(supervisor), signal.SIGTERM)
    supervisor.wait(timeout=desktop.STEP_TIMEOUT_SECONDS)
    print("ok: the restarted compositor ends when asked to", flush=True)
