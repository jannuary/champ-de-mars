import os
import signal
import subprocess

import nested_e2e as desktop

KEY_F10 = 68
POINTER_STOPS_AFTER_THE_APP_DIED = [(200, 200), (400, 300), (600, 400)]


def run_scenario(scenario: desktop.Scenario, supervisor: subprocess.Popen) -> None:
    desktop.move_pointer(desktop.LEFT_MONITOR_CENTER)
    desktop.fill_host_with_compositor_window()
    calculator_alone = scenario.wait_for_settled(
        "the calculator opens", lambda screen: desktop.shows_window(screen, desktop.LEFT_MONITOR)
    )
    desktop.press_keys(KEY_F10)
    scenario.wait_for_settled(
        "F10 opens the calculator's menu",
        lambda screen: not desktop.monitor_matches(calculator_alone, screen, desktop.LEFT_MONITOR),
    )

    compositor_process_id = desktop.compositor_process_id(supervisor)
    calculator = subprocess.run(
        ["pgrep", "-x", "-P", str(compositor_process_id), "gnome-calculato"], capture_output=True, text=True, check=True
    )
    os.kill(int(calculator.stdout.split()[0]), signal.SIGKILL)
    scenario.wait_for_settled(
        "the calculator dies with its menu open", lambda screen: desktop.shows_wallpaper(screen, desktop.LEFT_MONITOR)
    )
    for pointer_stop in POINTER_STOPS_AFTER_THE_APP_DIED:
        desktop.move_pointer(pointer_stop)

    desktop.press_keys(desktop.KEY_LEFT_ALT, desktop.KEY_RETURN)
    scenario.wait_for_settled(
        "moving the pointer afterwards leaves a compositor that still opens the editor",
        lambda screen: desktop.shows_window(screen, desktop.LEFT_MONITOR),
    )
    if desktop.compositor_process_id(supervisor) != compositor_process_id:
        raise RuntimeError("the compositor had to be started again")
    print("ok: it is still the same compositor", flush=True)
