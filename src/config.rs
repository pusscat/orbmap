use crate::keys::Key;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// What a physical key does when pressed. A key with no entry passes through unchanged.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    /// Swallow the key entirely.
    Disabled,
    /// Press these keys (in order) while held, release in reverse. One key = simple remap.
    Keys(Vec<Key>),
    /// Play a sequence once on press.
    Macro(Vec<MacroStep>),
    /// While held, use the profile's `hypershift` bindings.
    Hypershift,
    /// Switch to the next profile.
    NextProfile,
    /// Switch to the named profile.
    Profile(String),
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum MacroStep {
    Tap(Key),
    Press(Key),
    Release(Key),
    /// Milliseconds.
    Delay(u64),
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Profile {
    pub name: String,
    /// Bindings, keyed by the key code the device sends by default.
    #[serde(default)]
    pub keys: BTreeMap<Key, Action>,
    /// Bindings used while a Hypershift key is held. Unbound keys fall back to `keys`.
    #[serde(default)]
    pub hypershift: BTreeMap<Key, Action>,
}

impl Profile {
    pub fn new(name: impl Into<String>) -> Self {
        Profile { name: name.into(), keys: BTreeMap::new(), hypershift: BTreeMap::new() }
    }
}

/// The supported device types. Each has its own profiles.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum DeviceKind {
    Orbweaver,
    Scimitar,
}

impl DeviceKind {
    pub const ALL: [DeviceKind; 2] = [DeviceKind::Orbweaver, DeviceKind::Scimitar];

    pub fn name(self) -> &'static str {
        match self {
            DeviceKind::Orbweaver => "Orbweaver",
            DeviceKind::Scimitar => "Scimitar",
        }
    }

    pub fn index(self) -> usize {
        self as usize
    }

    /// USB "vendor:product" ids recognised when the config doesn't list any.
    pub fn default_ids(self) -> &'static [&'static str] {
        match self {
            DeviceKind::Orbweaver => &["1532:0207"], // Razer Orbweaver Chroma
            DeviceKind::Scimitar => &[
                "1b1c:1b1e", // Scimitar RGB
                "1b1c:1b3e", // Scimitar Pro RGB
                "1b1c:1b8b", // Scimitar RGB Elite
                "1b1c:1bdb", // Scimitar Elite Wireless (cable)
                "1b1c:1bdc", // Scimitar Elite Wireless (receiver)
                "1b1c:2b22", // Scimitar Elite
            ],
        }
    }
}

/// Settings for one device type.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct DeviceConfig {
    /// USB "vendor:product" ids (hex). When absent, the built-in list is used.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub devices: Option<Vec<String>>,
    #[serde(default)]
    pub active_profile: String,
    #[serde(default, rename = "profile")]
    pub profiles: Vec<Profile>,
}

impl Default for DeviceConfig {
    fn default() -> Self {
        DeviceConfig { devices: None, active_profile: "Default".into(), profiles: vec![Profile::new("Default")] }
    }
}

impl DeviceConfig {
    /// Ensure there is at least one profile and the active one exists.
    pub fn normalize(&mut self) {
        if self.profiles.is_empty() {
            self.profiles.push(Profile::new("Default"));
        }
        if !self.profiles.iter().any(|p| p.name == self.active_profile) {
            self.active_profile = self.profiles[0].name.clone();
        }
    }

    pub fn active_index(&self) -> usize {
        self.profiles
            .iter()
            .position(|p| p.name == self.active_profile)
            .unwrap_or(0)
    }

    pub fn active(&self) -> Option<&Profile> {
        self.profiles.get(self.active_index())
    }

    /// Parsed (vendor, product) pairs.
    pub fn ids(&self, kind: DeviceKind) -> Vec<(u16, u16)> {
        let parse = |s: &str| {
            let (v, p) = s.split_once(':')?;
            Some((u16::from_str_radix(v.trim(), 16).ok()?, u16::from_str_radix(p.trim(), 16).ok()?))
        };
        match &self.devices {
            Some(list) => list.iter().filter_map(|s| parse(s)).collect(),
            None => kind.default_ids().iter().filter_map(|s| parse(s)).collect(),
        }
    }
}

/// The whole config file. The Orbweaver's settings sit at the top level (as in
/// earlier versions); other devices get their own table, e.g. `[scimitar]`.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct Config {
    #[serde(flatten)]
    pub orbweaver: DeviceConfig,
    #[serde(default)]
    pub scimitar: DeviceConfig,
}

impl Config {
    pub fn default_path() -> PathBuf {
        dirs::config_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("orbmap")
            .join("config.toml")
    }

    /// Load, or create a default config file if none exists.
    pub fn load_or_create(path: &Path) -> Result<Config> {
        if !path.exists() {
            let c = Config::default();
            c.save(path)?;
            return Ok(c);
        }
        let text = std::fs::read_to_string(path)
            .with_context(|| format!("reading {}", path.display()))?;
        let mut c: Config =
            toml::from_str(&text).with_context(|| format!("parsing {}", path.display()))?;
        c.normalize();
        Ok(c)
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let text = toml::to_string_pretty(self)?;
        let tmp = path.with_extension("toml.tmp");
        std::fs::write(&tmp, text)?;
        std::fs::rename(&tmp, path)?;
        Ok(())
    }

    pub fn normalize(&mut self) {
        for k in DeviceKind::ALL {
            self.device_mut(k).normalize();
        }
    }

    pub fn device(&self, kind: DeviceKind) -> &DeviceConfig {
        match kind {
            DeviceKind::Orbweaver => &self.orbweaver,
            DeviceKind::Scimitar => &self.scimitar,
        }
    }

    pub fn device_mut(&mut self, kind: DeviceKind) -> &mut DeviceConfig {
        match kind {
            DeviceKind::Orbweaver => &mut self.orbweaver,
            DeviceKind::Scimitar => &mut self.scimitar,
        }
    }

    /// Which device type a USB id belongs to, if any.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub fn kind_of(&self, vendor: u16, product: u16) -> Option<DeviceKind> {
        DeviceKind::ALL
            .into_iter()
            .find(|&k| self.device(k).ids(k).contains(&(vendor, product)))
    }

    /// All (vendor, product, kind) triples to capture.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn all_ids(&self) -> Vec<(u16, u16, DeviceKind)> {
        DeviceKind::ALL
            .into_iter()
            .flat_map(|k| self.device(k).ids(k).into_iter().map(move |(v, p)| (v, p, k)))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip() {
        let mut c = Config::default();
        let p = &mut c.orbweaver.profiles[0];
        p.keys.insert(Key::from_name("Grave").unwrap(), Action::Keys(vec![Key::from_name("F13").unwrap()]));
        p.keys.insert(Key::from_name("1").unwrap(), Action::Disabled);
        p.keys.insert(Key::from_name("CapsLock").unwrap(), Action::Hypershift);
        p.keys.insert(
            Key::from_name("Q").unwrap(),
            Action::Macro(vec![MacroStep::Tap(Key::from_name("H").unwrap()), MacroStep::Delay(50)]),
        );
        p.hypershift.insert(Key::from_name("Tab").unwrap(), Action::Profile("Other".into()));
        c.orbweaver.devices = Some(vec!["1532:0207".into()]);
        c.scimitar.profiles[0].keys.insert(Key::from_name("1").unwrap(), Action::Keys(vec![Key::from_name("F1").unwrap()]));
        c.scimitar.profiles.push(Profile::new("MMO"));
        let s = toml::to_string_pretty(&c).unwrap();
        let back: Config = toml::from_str(&s).unwrap();
        assert_eq!(c, back, "\n{s}");
    }

    #[test]
    fn parses_example() {
        let text = include_str!("../config.example.toml");
        let c: Config = toml::from_str(text).unwrap();
        assert!(!c.orbweaver.profiles.is_empty());
    }

    #[test]
    fn old_config_without_scimitar_section() {
        let text = "devices = [\"1532:0207\"]\nactive_profile = \"A\"\n[[profile]]\nname = \"A\"\n[profile.keys]\nQ = { keys = [\"F1\"] }\n";
        let mut c: Config = toml::from_str(text).unwrap();
        c.normalize();
        assert_eq!(c.orbweaver.active_profile, "A");
        assert_eq!(c.scimitar.profiles.len(), 1);
        assert_eq!(c.kind_of(0x1532, 0x0207), Some(DeviceKind::Orbweaver));
        assert_eq!(c.kind_of(0x1b1c, 0x2b22), Some(DeviceKind::Scimitar));
        assert_eq!(c.kind_of(0x1234, 0x5678), None);
    }
}
