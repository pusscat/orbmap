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

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Config {
    /// USB "vendor:product" ids (hex) of devices to remap.
    #[serde(default = "default_devices")]
    pub devices: Vec<String>,
    #[serde(default)]
    pub active_profile: String,
    #[serde(default, rename = "profile")]
    pub profiles: Vec<Profile>,
}

fn default_devices() -> Vec<String> {
    vec!["1532:0207".into()] // Razer Orbweaver Chroma
}

impl Default for Config {
    fn default() -> Self {
        Config {
            devices: default_devices(),
            active_profile: "Default".into(),
            profiles: vec![Profile::new("Default")],
        }
    }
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
    pub fn device_ids(&self) -> Vec<(u16, u16)> {
        self.devices
            .iter()
            .filter_map(|s| {
                let (v, p) = s.split_once(':')?;
                Some((u16::from_str_radix(v.trim(), 16).ok()?, u16::from_str_radix(p.trim(), 16).ok()?))
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip() {
        let mut c = Config::default();
        let p = &mut c.profiles[0];
        p.keys.insert(Key::from_name("Grave").unwrap(), Action::Keys(vec![Key::from_name("F13").unwrap()]));
        p.keys.insert(Key::from_name("1").unwrap(), Action::Disabled);
        p.keys.insert(Key::from_name("CapsLock").unwrap(), Action::Hypershift);
        p.keys.insert(
            Key::from_name("Q").unwrap(),
            Action::Macro(vec![MacroStep::Tap(Key::from_name("H").unwrap()), MacroStep::Delay(50)]),
        );
        p.hypershift.insert(Key::from_name("Tab").unwrap(), Action::Profile("Other".into()));
        let s = toml::to_string_pretty(&c).unwrap();
        let back: Config = toml::from_str(&s).unwrap();
        assert_eq!(c, back, "\n{s}");
    }

    #[test]
    fn parses_example() {
        let text = include_str!("../config.example.toml");
        let c: Config = toml::from_str(text).unwrap();
        assert!(!c.profiles.is_empty());
    }
}
