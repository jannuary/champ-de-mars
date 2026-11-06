use std::error::Error;

use smithay::input::keyboard::{Keysym, KeysymHandle, keysyms, xkb};

use crate::{state::Desktop, wallpaper::read_gnome_setting};

const MEDIA_KEYS_SCHEMA: &str = "org.gnome.settings-daemon.plugins.media-keys";
const CUSTOM_SHORTCUT_PATHS_KEY: &str = "custom-keybindings";
const CUSTOM_SHORTCUT_SCHEMA: &str =
    "org.gnome.settings-daemon.plugins.media-keys.custom-keybinding";
const BINDING_KEY: &str = "binding";
const COMMAND_KEY: &str = "command";
const MOD_ACCELERATOR: &str = "<Super>";
const SHIFT_ACCELERATOR: &str = "<Shift>";
const ANY_OTHER_ACCELERATOR_START: char = '<';
const GVARIANT_STRING_QUOTE: char = '\'';
const SHELL: &str = "sh";
const SHELL_COMMAND_FLAG: &str = "-c";

const DEFAULT_SINK: &str = "@DEFAULT_AUDIO_SINK@";
const DEFAULT_SOURCE: &str = "@DEFAULT_AUDIO_SOURCE@";
const MAXIMUM_VOLUME: &str = "1.0";
const VOLUME_STEP: &str = "5%";
const BRIGHTNESS_STEP: &str = "5%";
const MINIMUM_BRIGHTNESS: &str = "1";

pub struct CustomShortcut {
    keysym: Keysym,
    needs_shift: bool,
    command: String,
}

pub fn load_custom_shortcuts() -> Vec<CustomShortcut> {
    read_gnome_setting(MEDIA_KEYS_SCHEMA, CUSTOM_SHORTCUT_PATHS_KEY)
        .inspect_err(|read_error| tracing::warn!("no custom shortcuts: {read_error}"))
        .unwrap_or_default()
        .split(GVARIANT_STRING_QUOTE)
        .skip(1)
        .step_by(2)
        .filter_map(|settings_path| {
            read_custom_shortcut(settings_path)
                .inspect_err(|read_error| {
                    tracing::warn!("ignoring custom shortcut {settings_path}: {read_error}")
                })
                .ok()
        })
        .collect()
}

fn read_custom_shortcut(settings_path: &str) -> Result<CustomShortcut, Box<dyn Error>> {
    let schema = format!("{CUSTOM_SHORTCUT_SCHEMA}:{settings_path}");
    let binding = read_gnome_setting(&schema, BINDING_KEY)?;
    let (keysym, needs_shift) = parse_binding(&binding)
        .ok_or_else(|| format!("{binding:?} isn't Super, maybe Shift, and one key"))?;
    Ok(CustomShortcut {
        keysym,
        needs_shift,
        command: read_gnome_setting(&schema, COMMAND_KEY)?,
    })
}

fn parse_binding(binding: &str) -> Option<(Keysym, bool)> {
    let key_name = binding
        .replace(MOD_ACCELERATOR, "")
        .replace(SHIFT_ACCELERATOR, "");
    if !binding.contains(MOD_ACCELERATOR) || key_name.contains(ANY_OTHER_ACCELERATOR_START) {
        return None;
    }
    let keysym = xkb::keysym_from_name(&key_name, xkb::KEYSYM_NO_FLAGS);
    if keysym.raw() == keysyms::KEY_NoSymbol {
        return None;
    }
    Some((keysym, binding.contains(SHIFT_ACCELERATOR)))
}

pub fn media_key_command(keysym: Keysym) -> Option<String> {
    let command = match keysym.raw() {
        keysyms::KEY_XF86AudioRaiseVolume => {
            format!("wpctl set-volume -l {MAXIMUM_VOLUME} {DEFAULT_SINK} {VOLUME_STEP}+")
        }
        keysyms::KEY_XF86AudioLowerVolume => {
            format!("wpctl set-volume {DEFAULT_SINK} {VOLUME_STEP}-")
        }
        keysyms::KEY_XF86AudioMute => format!("wpctl set-mute {DEFAULT_SINK} toggle"),
        keysyms::KEY_XF86AudioMicMute => format!("wpctl set-mute {DEFAULT_SOURCE} toggle"),
        keysyms::KEY_XF86AudioPlay => "playerctl play-pause".to_string(),
        keysyms::KEY_XF86AudioPause => "playerctl pause".to_string(),
        keysyms::KEY_XF86AudioStop => "playerctl stop".to_string(),
        keysyms::KEY_XF86AudioNext => "playerctl next".to_string(),
        keysyms::KEY_XF86AudioPrev => "playerctl previous".to_string(),
        keysyms::KEY_XF86MonBrightnessUp => {
            format!("brightnessctl set {BRIGHTNESS_STEP}+")
        }
        keysyms::KEY_XF86MonBrightnessDown => {
            format!("brightnessctl --min-value={MINIMUM_BRIGHTNESS} set {BRIGHTNESS_STEP}-")
        }
        _ => return None,
    };
    Some(command)
}

impl Desktop {
    pub fn custom_shortcut_command(
        &self,
        keysym_handle: &KeysymHandle<'_>,
        shift_is_held: bool,
    ) -> Option<String> {
        self.custom_shortcuts
            .iter()
            .find(|shortcut| {
                shortcut.needs_shift == shift_is_held
                    && keysym_handle.raw_syms().contains(&shortcut.keysym)
            })
            .map(|shortcut| shortcut.command.clone())
    }

    pub fn run_custom_shortcut(&mut self, command: String) {
        self.spawn_command(&[SHELL.to_string(), SHELL_COMMAND_FLAG.to_string(), command]);
    }
}
