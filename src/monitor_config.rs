//! Reads the monitor arrangement GNOME saves in `~/.config/monitors.xml`.

use std::{collections::BTreeSet, path::PathBuf};

use smithay::utils::{Logical, Point, Transform};

const MONITORS_FILE: &str = "monitors.xml";
const DEFAULT_SCALE: f64 = 1.0;

#[derive(Clone, Debug, PartialEq)]
pub struct ModeSetting {
    pub width: i32,
    pub height: i32,
    pub refresh_hertz: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MonitorSetting {
    pub connector: String,
    pub location: Point<i32, Logical>,
    pub scale: f64,
    pub transform: Transform,
    pub mode: Option<ModeSetting>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct MonitorConfiguration {
    pub monitors: Vec<MonitorSetting>,
    pub disabled: Vec<String>,
}

impl MonitorConfiguration {
    fn connectors(&self) -> BTreeSet<&str> {
        self.monitors
            .iter()
            .map(|monitor| monitor.connector.as_str())
            .chain(self.disabled.iter().map(String::as_str))
            .collect()
    }

    pub fn setting_for(&self, connector: &str) -> Option<&MonitorSetting> {
        self.monitors
            .iter()
            .find(|monitor| monitor.connector == connector)
    }

    pub fn disables(&self, connector: &str) -> bool {
        self.disabled.iter().any(|disabled| disabled == connector)
    }
}

/// The saved configuration for exactly these connected displays, if GNOME has one.
pub fn configuration_for<'configurations>(
    configurations: &'configurations [MonitorConfiguration],
    connected: &[&str],
) -> Option<&'configurations MonitorConfiguration> {
    let connected: BTreeSet<&str> = connected.iter().copied().collect();
    configurations
        .iter()
        .find(|configuration| configuration.connectors() == connected)
}

fn monitors_file() -> Option<PathBuf> {
    let config_home = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))?;
    Some(config_home.join(MONITORS_FILE))
}

pub fn read_gnome_monitor_configurations() -> Vec<MonitorConfiguration> {
    let Some(path) = monitors_file() else {
        return Vec::new();
    };
    let Ok(contents) = std::fs::read_to_string(&path) else {
        return Vec::new();
    };
    parse_monitor_configurations(&contents)
        .inspect_err(|parse_error| {
            tracing::warn!("ignoring {}: {parse_error}", path.display());
        })
        .unwrap_or_default()
}

fn child<'tree, 'input>(
    node: roxmltree::Node<'tree, 'input>,
    name: &str,
) -> Option<roxmltree::Node<'tree, 'input>> {
    node.children()
        .find(|candidate| candidate.has_tag_name(name))
}

fn child_text<'tree>(node: roxmltree::Node<'tree, '_>, name: &str) -> Option<&'tree str> {
    child(node, name)?.text().map(str::trim)
}

fn transform_from(node: Option<roxmltree::Node>) -> Transform {
    let Some(node) = node else {
        return Transform::Normal;
    };
    let flipped = child_text(node, "flipped") == Some("yes");
    match (child_text(node, "rotation").unwrap_or("normal"), flipped) {
        ("left", false) => Transform::_90,
        ("upside_down", false) => Transform::_180,
        ("right", false) => Transform::_270,
        ("normal", true) => Transform::Flipped,
        ("left", true) => Transform::Flipped90,
        ("upside_down", true) => Transform::Flipped180,
        ("right", true) => Transform::Flipped270,
        _ => Transform::Normal,
    }
}

fn mode_from(node: roxmltree::Node) -> Option<ModeSetting> {
    let mode = child(node, "mode")?;
    Some(ModeSetting {
        width: child_text(mode, "width")?.parse().ok()?,
        height: child_text(mode, "height")?.parse().ok()?,
        refresh_hertz: child_text(mode, "rate")?.parse().ok()?,
    })
}

fn connector_of(node: roxmltree::Node) -> Option<String> {
    let spec = child(node, "monitorspec")?;
    child_text(spec, "connector").map(str::to_string)
}

fn configuration_from(node: roxmltree::Node) -> MonitorConfiguration {
    let positions_are_logical = child_text(node, "layoutmode") == Some("logical");
    let mut configuration = MonitorConfiguration::default();
    for logical_monitor in node
        .children()
        .filter(|child| child.has_tag_name("logicalmonitor"))
    {
        let scale = child_text(logical_monitor, "scale")
            .and_then(|scale| scale.parse::<f64>().ok())
            .filter(|scale| *scale > 0.0)
            .unwrap_or(DEFAULT_SCALE);
        let coordinate = |name| {
            let value: f64 = child_text(logical_monitor, name)
                .and_then(|value| value.parse().ok())
                .unwrap_or_default();
            let logical = if positions_are_logical {
                value
            } else {
                value / scale
            };
            logical.round() as i32
        };
        let location = Point::from((coordinate("x"), coordinate("y")));
        let transform = transform_from(child(logical_monitor, "transform"));
        for monitor in logical_monitor
            .children()
            .filter(|child| child.has_tag_name("monitor"))
        {
            let Some(connector) = connector_of(monitor) else {
                continue;
            };
            configuration.monitors.push(MonitorSetting {
                connector,
                location,
                scale,
                transform,
                mode: mode_from(monitor),
            });
        }
    }
    if let Some(disabled) = child(node, "disabled") {
        configuration.disabled.extend(
            disabled
                .children()
                .filter(|child| child.has_tag_name("monitorspec"))
                .filter_map(|spec| child_text(spec, "connector").map(str::to_string)),
        );
    }
    configuration
}

pub fn parse_monitor_configurations(xml: &str) -> Result<Vec<MonitorConfiguration>, String> {
    let document = roxmltree::Document::parse(xml).map_err(|error| error.to_string())?;
    Ok(document
        .root_element()
        .children()
        .filter(|child| child.has_tag_name("configuration"))
        .map(configuration_from)
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    const LAPTOP_AND_DOCK: &str = r#"
<monitors version="2">
  <configuration>
    <layoutmode>logical</layoutmode>
    <logicalmonitor>
      <x>0</x>
      <y>0</y>
      <scale>1.5</scale>
      <primary>yes</primary>
      <monitor>
        <monitorspec>
          <connector>eDP-1</connector>
          <vendor>BOE</vendor>
          <product>0x0a1c</product>
          <serial>0x00000000</serial>
        </monitorspec>
        <mode>
          <width>2256</width>
          <height>1504</height>
          <rate>59.999</rate>
        </mode>
      </monitor>
    </logicalmonitor>
    <logicalmonitor>
      <x>1504</x>
      <y>0</y>
      <scale>1</scale>
      <transform>
        <rotation>left</rotation>
        <flipped>no</flipped>
      </transform>
      <monitor>
        <monitorspec>
          <connector>DP-3</connector>
          <vendor>DEL</vendor>
          <product>DELL U2720Q</product>
          <serial>ABC</serial>
        </monitorspec>
        <mode>
          <width>3840</width>
          <height>2160</height>
          <rate>60.000</rate>
        </mode>
      </monitor>
    </logicalmonitor>
  </configuration>
  <configuration>
    <logicalmonitor>
      <x>0</x>
      <y>0</y>
      <scale>2</scale>
      <primary>yes</primary>
      <monitor>
        <monitorspec>
          <connector>eDP-1</connector>
          <vendor>BOE</vendor>
          <product>0x0a1c</product>
          <serial>0x00000000</serial>
        </monitorspec>
        <mode>
          <width>2256</width>
          <height>1504</height>
          <rate>59.999</rate>
        </mode>
      </monitor>
    </logicalmonitor>
    <logicalmonitor>
      <x>4512</x>
      <y>0</y>
      <scale>2</scale>
      <monitor>
        <monitorspec>
          <connector>HDMI-A-1</connector>
          <vendor>GSM</vendor>
          <product>LG</product>
          <serial>1</serial>
        </monitorspec>
        <mode>
          <width>1920</width>
          <height>1080</height>
          <rate>60.000</rate>
        </mode>
      </monitor>
    </logicalmonitor>
    <disabled>
      <monitorspec>
        <connector>DP-3</connector>
        <vendor>DEL</vendor>
        <product>DELL U2720Q</product>
        <serial>ABC</serial>
      </monitorspec>
    </disabled>
  </configuration>
</monitors>
"#;

    #[test]
    fn reads_scale_mode_position_and_rotation() {
        let configurations = parse_monitor_configurations(LAPTOP_AND_DOCK).unwrap();
        assert_eq!(configurations.len(), 2);
        let laptop = configurations[0].setting_for("eDP-1").unwrap();
        assert_eq!(laptop.scale, 1.5);
        assert_eq!(laptop.location, Point::from((0, 0)));
        assert_eq!(
            laptop.mode,
            Some(ModeSetting {
                width: 2256,
                height: 1504,
                refresh_hertz: 59.999
            })
        );
        let dock = configurations[0].setting_for("DP-3").unwrap();
        assert_eq!(dock.location, Point::from((1504, 0)));
        assert_eq!(dock.transform, Transform::_90);
    }

    #[test]
    fn physical_positions_become_logical() {
        let configurations = parse_monitor_configurations(LAPTOP_AND_DOCK).unwrap();
        let tv = configurations[1].setting_for("HDMI-A-1").unwrap();
        assert_eq!(tv.location, Point::from((2256, 0)));
        assert!(configurations[1].disables("DP-3"));
    }

    #[test]
    fn picks_the_configuration_for_exactly_the_connected_displays() {
        let configurations = parse_monitor_configurations(LAPTOP_AND_DOCK).unwrap();
        let docked = configuration_for(&configurations, &["DP-3", "eDP-1"]).unwrap();
        assert!(docked.setting_for("DP-3").is_some());
        let with_tv = configuration_for(&configurations, &["eDP-1", "HDMI-A-1", "DP-3"]).unwrap();
        assert!(with_tv.disables("DP-3"));
        assert!(configuration_for(&configurations, &["eDP-1"]).is_none());
    }

    #[test]
    fn rejects_broken_files() {
        assert!(parse_monitor_configurations("<monitors><configuration>").is_err());
    }
}
