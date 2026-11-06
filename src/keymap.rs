use std::path::PathBuf;

use smithay::{
    input::keyboard::{KeyboardTarget, XkbConfig},
    utils::SERIAL_COUNTER,
};

use crate::state::Desktop;

const SYSTEM_KEYBOARD_CONFIG_PATH: &str = "/etc/X11/xorg.conf.d/00-keyboard.conf";

#[derive(Default)]
pub struct SystemKeymap {
    layout: String,
    variant: String,
    options: Option<String>,
}

impl SystemKeymap {
    pub fn load() -> Self {
        let xkb_environment_takes_priority = std::env::var_os("XKB_DEFAULT_LAYOUT").is_some();
        if xkb_environment_takes_priority {
            return Self::default();
        }

        let config_text = std::fs::read_to_string(SYSTEM_KEYBOARD_CONFIG_PATH).unwrap_or_default();
        Self {
            layout: read_xorg_option(&config_text, "XkbLayout").unwrap_or_default(),
            variant: read_xorg_option(&config_text, "XkbVariant").unwrap_or_default(),
            options: read_xorg_option(&config_text, "XkbOptions"),
        }
    }

    pub fn as_xkb_config(&self) -> XkbConfig<'_> {
        XkbConfig {
            layout: &self.layout,
            variant: &self.variant,
            options: self.options.clone(),
            ..XkbConfig::default()
        }
    }
}

fn read_xorg_option(config_text: &str, option_name: &str) -> Option<String> {
    let option_prefix = format!("Option \"{option_name}\" \"");
    config_text.lines().find_map(|line| {
        let value_with_closing_quote = line.trim().strip_prefix(&option_prefix)?;
        Some(value_with_closing_quote.strip_suffix('"')?.to_string())
    })
}

fn keyboard_layout_state_path(desktop: &Desktop) -> Option<PathBuf> {
    let runtime_directory = std::env::var_os("XDG_RUNTIME_DIR")?;
    let socket_name = desktop.socket_name.to_string_lossy();
    Some(
        PathBuf::from(runtime_directory)
            .join(format!("champ-de-mars-{socket_name}.keyboard-layout")),
    )
}

impl Desktop {
    // Smithay sends modifiers only along with a forwarded key, so a modifier whose
    // key the compositor keeps, such as Super, would otherwise leave clients stale.
    pub fn send_modifiers_to_keyboard_focus(&mut self) {
        let keyboard = self.seat.get_keyboard().unwrap();
        let Some(focus) = keyboard.current_focus() else {
            return;
        };
        let seat = self.seat.clone();
        focus.modifiers(
            &seat,
            self,
            keyboard.modifier_state(),
            SERIAL_COUNTER.next_serial(),
        );
    }

    pub fn cycle_keyboard_layout(&mut self) {
        let keyboard = self.seat.get_keyboard().unwrap();
        keyboard.with_xkb_state(self, |mut xkb_context| xkb_context.cycle_next_layout());
    }

    pub fn publish_keyboard_layout(&mut self) {
        let keyboard = self.seat.get_keyboard().unwrap();
        let active_layout = keyboard.with_xkb_state(self, |xkb_context| {
            xkb_context.xkb().lock().unwrap().active_layout().0
        });
        if self.published_keyboard_layout == Some(active_layout) {
            return;
        }
        self.published_keyboard_layout = Some(active_layout);
        let Some(path) = keyboard_layout_state_path(self) else {
            return;
        };
        if let Err(write_error) = std::fs::write(&path, active_layout.to_string()) {
            tracing::warn!("failed to publish the keyboard layout: {write_error}");
        }
    }
}
