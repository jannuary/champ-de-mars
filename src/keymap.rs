use smithay::input::keyboard::XkbConfig;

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
