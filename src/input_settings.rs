//! Follows GNOME's keyboard, mouse and touchpad settings.

use std::{
    collections::HashMap,
    io::{BufRead, BufReader},
    process::{Command, Stdio},
};

use smithay::reexports::{
    calloop::{
        LoopHandle,
        channel::{self, Event as ChannelEvent, Sender},
    },
    input::{AccelProfile, ClickMethod, Device, DeviceCapability, ScrollMethod, SendEventsMode},
};

use crate::{logind::end_with_the_compositor, state::Desktop};

const KEYBOARD_SCHEMA: &str = "org.gnome.desktop.peripherals.keyboard";
const MOUSE_SCHEMA: &str = "org.gnome.desktop.peripherals.mouse";
const TOUCHPAD_SCHEMA: &str = "org.gnome.desktop.peripherals.touchpad";
const WATCHED_SCHEMAS: [&str; 3] = [KEYBOARD_SCHEMA, MOUSE_SCHEMA, TOUCHPAD_SCHEMA];
const MILLISECONDS_PER_SECOND: u32 = 1000;
const LOWEST_POINTER_SPEED: f64 = -1.0;
const HIGHEST_POINTER_SPEED: f64 = 1.0;

/// GNOME's own defaults, used for anything it doesn't say.
const DEFAULT_REPEAT_DELAY_MILLISECONDS: u32 = 500;
const DEFAULT_REPEAT_INTERVAL_MILLISECONDS: u32 = 30;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct KeyboardSettings {
    pub repeats: bool,
    pub repeat_delay_milliseconds: u32,
    pub repeat_interval_milliseconds: u32,
}

impl KeyboardSettings {
    /// Repeat rate and delay as `wl_keyboard` wants them. A rate of 0 turns repeat off.
    pub fn repeat_rate_and_delay(&self) -> (i32, i32) {
        let rate = match self.repeats {
            true => MILLISECONDS_PER_SECOND / self.repeat_interval_milliseconds.max(1),
            false => 0,
        };
        (rate as i32, self.repeat_delay_milliseconds as i32)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PointerAcceleration {
    Default,
    Flat,
    Adaptive,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MouseSettings {
    pub natural_scroll: bool,
    pub speed: f64,
    pub acceleration: PointerAcceleration,
    pub left_handed: bool,
    pub middle_click_emulation: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TouchpadClicking {
    Default,
    None,
    BottomAreas,
    FingerCount,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TouchpadEnabled {
    Always,
    Never,
    WithoutExternalMouse,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TouchpadHandedness {
    LikeMouse,
    Left,
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TouchpadSettings {
    pub enabled: TouchpadEnabled,
    pub tap_to_click: bool,
    pub tap_and_drag: bool,
    pub natural_scroll: bool,
    pub two_finger_scrolling: bool,
    pub edge_scrolling: bool,
    pub disable_while_typing: bool,
    pub speed: f64,
    pub clicking: TouchpadClicking,
    pub handedness: TouchpadHandedness,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct InputSettings {
    pub keyboard: KeyboardSettings,
    pub mouse: MouseSettings,
    pub touchpad: TouchpadSettings,
}

impl Default for InputSettings {
    fn default() -> Self {
        Self::from_values(&HashMap::new())
    }
}

type SchemaValues = HashMap<(String, String), String>;

fn value<'values>(values: &'values SchemaValues, schema: &str, key: &str) -> Option<&'values str> {
    values
        .get(&(schema.to_string(), key.to_string()))
        .map(String::as_str)
}

fn boolean(values: &SchemaValues, schema: &str, key: &str, default: bool) -> bool {
    value(values, schema, key)
        .and_then(|text| text.parse().ok())
        .unwrap_or(default)
}

/// GSettings prints unsigned integers with their type, as in `uint32 500`.
fn milliseconds(values: &SchemaValues, schema: &str, key: &str, default: u32) -> u32 {
    value(values, schema, key)
        .and_then(|text| text.split_whitespace().last()?.parse().ok())
        .unwrap_or(default)
}

fn speed(values: &SchemaValues, schema: &str) -> f64 {
    value(values, schema, "speed")
        .and_then(|text| text.parse::<f64>().ok())
        .filter(|speed| speed.is_finite())
        .unwrap_or_default()
        .clamp(LOWEST_POINTER_SPEED, HIGHEST_POINTER_SPEED)
}

fn text<'values>(values: &'values SchemaValues, schema: &str, key: &str) -> &'values str {
    value(values, schema, key).unwrap_or_default()
}

impl InputSettings {
    fn from_values(values: &SchemaValues) -> Self {
        let keyboard = KeyboardSettings {
            repeats: boolean(values, KEYBOARD_SCHEMA, "repeat", true),
            repeat_delay_milliseconds: milliseconds(
                values,
                KEYBOARD_SCHEMA,
                "delay",
                DEFAULT_REPEAT_DELAY_MILLISECONDS,
            ),
            repeat_interval_milliseconds: milliseconds(
                values,
                KEYBOARD_SCHEMA,
                "repeat-interval",
                DEFAULT_REPEAT_INTERVAL_MILLISECONDS,
            ),
        };
        let mouse = MouseSettings {
            natural_scroll: boolean(values, MOUSE_SCHEMA, "natural-scroll", false),
            speed: speed(values, MOUSE_SCHEMA),
            acceleration: match text(values, MOUSE_SCHEMA, "accel-profile") {
                "flat" => PointerAcceleration::Flat,
                "adaptive" => PointerAcceleration::Adaptive,
                _ => PointerAcceleration::Default,
            },
            left_handed: boolean(values, MOUSE_SCHEMA, "left-handed", false),
            middle_click_emulation: boolean(values, MOUSE_SCHEMA, "middle-click-emulation", false),
        };
        let touchpad = TouchpadSettings {
            enabled: match text(values, TOUCHPAD_SCHEMA, "send-events") {
                "disabled" => TouchpadEnabled::Never,
                "disabled-on-external-mouse" => TouchpadEnabled::WithoutExternalMouse,
                _ => TouchpadEnabled::Always,
            },
            tap_to_click: boolean(values, TOUCHPAD_SCHEMA, "tap-to-click", false),
            tap_and_drag: boolean(values, TOUCHPAD_SCHEMA, "tap-and-drag", true),
            natural_scroll: boolean(values, TOUCHPAD_SCHEMA, "natural-scroll", true),
            two_finger_scrolling: boolean(
                values,
                TOUCHPAD_SCHEMA,
                "two-finger-scrolling-enabled",
                true,
            ),
            edge_scrolling: boolean(values, TOUCHPAD_SCHEMA, "edge-scrolling-enabled", false),
            disable_while_typing: boolean(values, TOUCHPAD_SCHEMA, "disable-while-typing", true),
            speed: speed(values, TOUCHPAD_SCHEMA),
            clicking: match text(values, TOUCHPAD_SCHEMA, "click-method") {
                "none" => TouchpadClicking::None,
                "areas" => TouchpadClicking::BottomAreas,
                "fingers" => TouchpadClicking::FingerCount,
                _ => TouchpadClicking::Default,
            },
            handedness: match text(values, TOUCHPAD_SCHEMA, "left-handed") {
                "left" => TouchpadHandedness::Left,
                "right" => TouchpadHandedness::Right,
                _ => TouchpadHandedness::LikeMouse,
            },
        };
        Self {
            keyboard,
            mouse,
            touchpad,
        }
    }

    fn read() -> Self {
        let mut values = SchemaValues::new();
        for schema in WATCHED_SCHEMAS {
            if let Ok(output) = Command::new("gsettings")
                .args(["list-recursively", schema])
                .stderr(Stdio::null())
                .output()
            {
                parse_listed_values(&String::from_utf8_lossy(&output.stdout), &mut values);
            }
        }
        Self::from_values(&values)
    }
}

/// Reads `gsettings list-recursively` lines, such as `org.gnome.x key 'value'`.
fn parse_listed_values(listing: &str, values: &mut SchemaValues) {
    for line in listing.lines() {
        let mut parts = line.splitn(3, ' ');
        let (Some(schema), Some(key), Some(value)) = (parts.next(), parts.next(), parts.next())
        else {
            continue;
        };
        let value = value.trim().trim_matches('\'').to_string();
        values.insert((schema.to_string(), key.to_string()), value);
    }
}

fn is_touchpad(device: &Device) -> bool {
    device.config_tap_finger_count() > 0
}

fn report_failure(device_name: &str, setting: &str, result: Result<(), impl std::fmt::Debug>) {
    if let Err(config_error) = result {
        tracing::debug!("{device_name} doesn't take the {setting} setting: {config_error:?}");
    }
}

fn configure_touchpad(device: &mut Device, settings: &InputSettings) {
    let name = device.name().to_string();
    let touchpad = settings.touchpad;
    let modes = device.config_send_events_modes();
    let mode = match touchpad.enabled {
        TouchpadEnabled::Never if modes.contains(SendEventsMode::DISABLED) => {
            SendEventsMode::DISABLED
        }
        TouchpadEnabled::WithoutExternalMouse
            if modes.contains(SendEventsMode::DISABLED_ON_EXTERNAL_MOUSE) =>
        {
            SendEventsMode::DISABLED_ON_EXTERNAL_MOUSE
        }
        _ => SendEventsMode::ENABLED,
    };
    report_failure(
        &name,
        "send-events",
        device.config_send_events_set_mode(mode),
    );
    report_failure(
        &name,
        "tap-to-click",
        device.config_tap_set_enabled(touchpad.tap_to_click),
    );
    report_failure(
        &name,
        "tap-and-drag",
        device.config_tap_set_drag_enabled(touchpad.tap_and_drag),
    );
    if device.config_scroll_has_natural_scroll() {
        report_failure(
            &name,
            "natural-scroll",
            device.config_scroll_set_natural_scroll_enabled(touchpad.natural_scroll),
        );
    }
    let scroll_methods = device.config_scroll_methods();
    let scroll_method =
        if touchpad.two_finger_scrolling && scroll_methods.contains(&ScrollMethod::TwoFinger) {
            ScrollMethod::TwoFinger
        } else if touchpad.edge_scrolling && scroll_methods.contains(&ScrollMethod::Edge) {
            ScrollMethod::Edge
        } else {
            ScrollMethod::NoScroll
        };
    report_failure(
        &name,
        "scrolling",
        device.config_scroll_set_method(scroll_method),
    );
    if device.config_dwt_is_available() {
        report_failure(
            &name,
            "disable-while-typing",
            device.config_dwt_set_enabled(touchpad.disable_while_typing),
        );
    }
    if device.config_accel_is_available() {
        report_failure(
            &name,
            "speed",
            device.config_accel_set_speed(touchpad.speed),
        );
    }
    let click_method = match touchpad.clicking {
        TouchpadClicking::BottomAreas => Some(ClickMethod::ButtonAreas),
        TouchpadClicking::FingerCount => Some(ClickMethod::Clickfinger),
        TouchpadClicking::Default | TouchpadClicking::None => device.config_click_default_method(),
    };
    if let Some(click_method) = click_method
        && device.config_click_methods().contains(&click_method)
    {
        report_failure(
            &name,
            "click-method",
            device.config_click_set_method(click_method),
        );
    }
    if device.config_left_handed_is_available() {
        let left_handed = match touchpad.handedness {
            TouchpadHandedness::Left => true,
            TouchpadHandedness::Right => false,
            TouchpadHandedness::LikeMouse => settings.mouse.left_handed,
        };
        report_failure(
            &name,
            "left-handed",
            device.config_left_handed_set(left_handed),
        );
    }
}

fn configure_mouse(device: &mut Device, mouse: &MouseSettings) {
    let name = device.name().to_string();
    if device.config_scroll_has_natural_scroll() {
        report_failure(
            &name,
            "natural-scroll",
            device.config_scroll_set_natural_scroll_enabled(mouse.natural_scroll),
        );
    }
    if device.config_accel_is_available() {
        report_failure(&name, "speed", device.config_accel_set_speed(mouse.speed));
        let profile = match mouse.acceleration {
            PointerAcceleration::Flat => Some(AccelProfile::Flat),
            PointerAcceleration::Adaptive => Some(AccelProfile::Adaptive),
            PointerAcceleration::Default => device.config_accel_default_profile(),
        };
        if let Some(profile) = profile
            && device.config_accel_profiles().contains(&profile)
        {
            report_failure(
                &name,
                "accel-profile",
                device.config_accel_set_profile(profile),
            );
        }
    }
    if device.config_left_handed_is_available() {
        report_failure(
            &name,
            "left-handed",
            device.config_left_handed_set(mouse.left_handed),
        );
    }
    if device.config_middle_emulation_is_available() {
        report_failure(
            &name,
            "middle-click-emulation",
            device.config_middle_emulation_set_enabled(mouse.middle_click_emulation),
        );
    }
}

fn configure_device(device: &mut Device, settings: &InputSettings) {
    if !device.has_capability(DeviceCapability::Pointer) {
        return;
    }
    match is_touchpad(device) {
        true => configure_touchpad(device, settings),
        false => configure_mouse(device, &settings.mouse),
    }
}

fn send_settings_whenever_schema_changes(schema: &str, settings_sender: Sender<InputSettings>) {
    let mut monitor_command = Command::new("gsettings");
    monitor_command
        .args(["monitor", schema])
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    end_with_the_compositor(&mut monitor_command);
    let mut monitor = match monitor_command.spawn() {
        Ok(monitor) => monitor,
        Err(spawn_error) => {
            tracing::warn!("failed to watch {schema}: {spawn_error}");
            return;
        }
    };
    let Some(monitor_output) = monitor.stdout.take() else {
        return;
    };
    let _ = settings_sender.send(InputSettings::read());
    for _changed_key in BufReader::new(monitor_output).lines() {
        let _ = settings_sender.send(InputSettings::read());
    }
    let _ = monitor.wait();
}

pub fn watch_input_settings(loop_handle: &LoopHandle<'static, Desktop>) {
    let (settings_sender, settings_receiver) = channel::channel();
    let inserted = loop_handle.insert_source(settings_receiver, |event, _, desktop| {
        if let ChannelEvent::Msg(settings) = event {
            desktop.apply_input_settings(settings);
        }
    });
    if let Err(insert_error) = inserted {
        tracing::warn!("failed to watch the keyboard, mouse and touchpad settings: {insert_error}");
        return;
    }
    for schema in WATCHED_SCHEMAS {
        let settings_sender = settings_sender.clone();
        std::thread::spawn(move || send_settings_whenever_schema_changes(schema, settings_sender));
    }
}

impl Desktop {
    fn apply_input_settings(&mut self, settings: InputSettings) {
        if self.input_settings == settings {
            return;
        }
        if self.input_settings.keyboard != settings.keyboard {
            let (rate, delay) = settings.keyboard.repeat_rate_and_delay();
            self.seat
                .get_keyboard()
                .unwrap()
                .change_repeat_info(rate, delay);
        }
        self.input_settings = settings;
        for device in &mut self.input_devices {
            configure_device(device, &settings);
        }
    }

    pub fn input_device_added(&mut self, mut device: Device) {
        configure_device(&mut device, &self.input_settings);
        self.input_devices.push(device);
    }

    pub fn input_device_removed(&mut self, device: &Device) {
        self.input_devices.retain(|known| known != device);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LISTING: &str = "\
org.gnome.desktop.peripherals.keyboard repeat true
org.gnome.desktop.peripherals.keyboard delay uint32 250
org.gnome.desktop.peripherals.keyboard repeat-interval uint32 20
org.gnome.desktop.peripherals.touchpad tap-to-click true
org.gnome.desktop.peripherals.touchpad natural-scroll false
org.gnome.desktop.peripherals.touchpad speed 0.25
org.gnome.desktop.peripherals.touchpad send-events 'disabled-on-external-mouse'
org.gnome.desktop.peripherals.touchpad click-method 'fingers'
org.gnome.desktop.peripherals.touchpad left-handed 'mouse'
org.gnome.desktop.peripherals.mouse accel-profile 'flat'
org.gnome.desktop.peripherals.mouse speed -3.0
org.gnome.desktop.peripherals.mouse left-handed true
";

    fn parsed(listing: &str) -> InputSettings {
        let mut values = SchemaValues::new();
        parse_listed_values(listing, &mut values);
        InputSettings::from_values(&values)
    }

    #[test]
    fn reads_gsettings_listing() {
        let settings = parsed(LISTING);
        assert_eq!(settings.keyboard.repeat_rate_and_delay(), (50, 250));
        assert!(settings.touchpad.tap_to_click);
        assert!(!settings.touchpad.natural_scroll);
        assert_eq!(settings.touchpad.speed, 0.25);
        assert_eq!(
            settings.touchpad.enabled,
            TouchpadEnabled::WithoutExternalMouse
        );
        assert_eq!(settings.touchpad.clicking, TouchpadClicking::FingerCount);
        assert_eq!(settings.touchpad.handedness, TouchpadHandedness::LikeMouse);
        assert_eq!(settings.mouse.acceleration, PointerAcceleration::Flat);
        assert_eq!(settings.mouse.speed, LOWEST_POINTER_SPEED);
        assert!(settings.mouse.left_handed);
    }

    #[test]
    fn falls_back_to_gnome_defaults() {
        let settings = parsed("");
        assert_eq!(settings.keyboard.repeat_rate_and_delay(), (33, 500));
        assert!(!settings.touchpad.tap_to_click);
        assert!(settings.touchpad.natural_scroll);
        assert!(settings.touchpad.two_finger_scrolling);
        assert!(!settings.mouse.natural_scroll);
    }

    #[test]
    fn turning_repeat_off_sends_rate_zero() {
        let settings = parsed("org.gnome.desktop.peripherals.keyboard repeat false\n");
        assert_eq!(settings.keyboard.repeat_rate_and_delay().0, 0);
    }
}
