use std::{
    collections::{BTreeSet, HashMap},
    path::PathBuf,
};

use smithay::utils::{Logical, Point, Transform};

const MONITORS_FILE: &str = "monitors.xml";
const DEFAULT_SCALE: f64 = 1.0;
const DETAIL_GNOME_NEVER_SAVED: &str = "unknown";

#[derive(Clone)]
struct MonitorIdentity {
    vendor: String,
    product: String,
    serial: String,
}

impl MonitorIdentity {
    fn never_saved() -> Self {
        Self {
            vendor: DETAIL_GNOME_NEVER_SAVED.to_string(),
            product: DETAIL_GNOME_NEVER_SAVED.to_string(),
            serial: DETAIL_GNOME_NEVER_SAVED.to_string(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ModeSetting {
    pub width: i32,
    pub height: i32,
    pub refresh_hertz: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MonitorSetting {
    pub connector: String,
    pub is_primary: bool,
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
        let is_primary = child_text(logical_monitor, "primary") == Some("yes");
        for monitor in logical_monitor
            .children()
            .filter(|child| child.has_tag_name("monitor"))
        {
            let Some(connector) = connector_of(monitor) else {
                continue;
            };
            configuration.monitors.push(MonitorSetting {
                connector,
                is_primary,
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

fn connectors_in(configuration_node: roxmltree::Node) -> BTreeSet<String> {
    configuration_node
        .descendants()
        .filter(|node| node.has_tag_name("monitorspec"))
        .filter_map(|spec| child_text(spec, "connector").map(str::to_string))
        .collect()
}

fn identities_saved_in(document: &roxmltree::Document) -> HashMap<String, MonitorIdentity> {
    document
        .descendants()
        .filter(|node| node.has_tag_name("monitorspec"))
        .filter_map(|spec| {
            let identity = MonitorIdentity {
                vendor: child_text(spec, "vendor")?.to_string(),
                product: child_text(spec, "product")?.to_string(),
                serial: child_text(spec, "serial")?.to_string(),
            };
            Some((child_text(spec, "connector")?.to_string(), identity))
        })
        .collect()
}

fn escaped(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn monitor_spec_xml(connector: &str, identities: &HashMap<String, MonitorIdentity>) -> String {
    let identity = identities
        .get(connector)
        .cloned()
        .unwrap_or_else(MonitorIdentity::never_saved);
    format!(
        "<monitorspec><connector>{}</connector><vendor>{}</vendor><product>{}</product><serial>{}</serial></monitorspec>",
        escaped(connector),
        escaped(&identity.vendor),
        escaped(&identity.product),
        escaped(&identity.serial),
    )
}

fn transform_xml(transform: Transform) -> String {
    let (rotation, flipped) = match transform {
        Transform::Normal => ("normal", "no"),
        Transform::_90 => ("left", "no"),
        Transform::_180 => ("upside_down", "no"),
        Transform::_270 => ("right", "no"),
        Transform::Flipped => ("normal", "yes"),
        Transform::Flipped90 => ("left", "yes"),
        Transform::Flipped180 => ("upside_down", "yes"),
        Transform::Flipped270 => ("right", "yes"),
    };
    format!("<transform><rotation>{rotation}</rotation><flipped>{flipped}</flipped></transform>")
}

fn logical_monitor_xml(
    monitor: &MonitorSetting,
    is_primary: bool,
    identities: &HashMap<String, MonitorIdentity>,
) -> String {
    let primary = if is_primary {
        "<primary>yes</primary>"
    } else {
        ""
    };
    let mode = monitor
        .mode
        .as_ref()
        .map(|mode| {
            format!(
                "<mode><width>{}</width><height>{}</height><rate>{:.3}</rate></mode>",
                mode.width, mode.height, mode.refresh_hertz
            )
        })
        .unwrap_or_default();
    format!(
        "    <logicalmonitor><x>{}</x><y>{}</y><scale>{}</scale>{primary}{}<monitor>{}{mode}</monitor></logicalmonitor>\n",
        monitor.location.x,
        monitor.location.y,
        monitor.scale,
        transform_xml(monitor.transform),
        monitor_spec_xml(&monitor.connector, identities),
    )
}

fn configuration_xml(
    configuration: &MonitorConfiguration,
    identities: &HashMap<String, MonitorIdentity>,
) -> String {
    let any_primary = configuration
        .monitors
        .iter()
        .any(|monitor| monitor.is_primary);
    let logical_monitors: String = configuration
        .monitors
        .iter()
        .enumerate()
        .map(|(position, monitor)| {
            logical_monitor_xml(
                monitor,
                monitor.is_primary || (!any_primary && position == 0),
                identities,
            )
        })
        .collect();
    let disabled_specs: String = configuration
        .disabled
        .iter()
        .map(|connector| monitor_spec_xml(connector, identities))
        .collect();
    let disabled = match disabled_specs.is_empty() {
        true => String::new(),
        false => format!("    <disabled>{disabled_specs}</disabled>\n"),
    };
    format!(
        "  <configuration>\n    <layoutmode>logical</layoutmode>\n{logical_monitors}{disabled}  </configuration>\n"
    )
}

fn monitors_xml_with(saved_before: &str, configuration: &MonitorConfiguration) -> String {
    let connectors: BTreeSet<String> = configuration
        .connectors()
        .into_iter()
        .map(str::to_string)
        .collect();
    let document = roxmltree::Document::parse(saved_before).ok();
    let identities = document
        .as_ref()
        .map(identities_saved_in)
        .unwrap_or_default();
    let kept_from_before: String = document
        .iter()
        .flat_map(|document| document.root_element().children())
        .filter(roxmltree::Node::is_element)
        .filter(|node| !node.has_tag_name("configuration") || connectors_in(*node) != connectors)
        .map(|node| format!("  {}\n", &saved_before[node.range()]))
        .collect();
    format!(
        "<monitors version=\"2\">\n{kept_from_before}{}</monitors>\n",
        configuration_xml(configuration, &identities)
    )
}

pub fn save_gnome_monitor_configuration(configuration: &MonitorConfiguration) {
    let Some(path) = monitors_file() else {
        return;
    };
    let saved_before = std::fs::read_to_string(&path).unwrap_or_default();
    let saved_now = monitors_xml_with(&saved_before, configuration);
    if let Err(write_error) = std::fs::write(&path, saved_now) {
        tracing::warn!(
            "failed to save the display arrangement to {}: {write_error}",
            path.display()
        );
    }
}
