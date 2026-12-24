//! Linux: grab the device's evdev nodes exclusively and re-emit through uinput.

use crate::config::{Config, DeviceKind};
use crate::engine::{spawn_engine, spawn_output, DeviceEvent, KeyState, Output, Shared};
use crate::keys::{Key, MOUSE_BACK, MOUSE_FORWARD, MOUSE_LEFT, MOUSE_MIDDLE, MOUSE_RIGHT};
use anyhow::{Context, Result};
use evdev::uinput::{VirtualDevice, VirtualDeviceBuilder};
use evdev::{AttributeSet, Device, EventType, InputEvent, InputEventKind, RelativeAxisType};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::Duration;

struct LinuxOutput {
    kbd: VirtualDevice,
    mouse: VirtualDevice,
}

impl LinuxOutput {
    fn new() -> Result<Self> {
        let hint = "cannot open /dev/uinput — install the udev rule from packaging/linux (see README)";

        let mut keys = AttributeSet::<evdev::Key>::new();
        for code in 1..0x100u16 {
            keys.insert(evdev::Key::new(code));
        }
        let kbd = VirtualDeviceBuilder::new()
            .context(hint)?
            .name("orbmap virtual keyboard")
            .with_keys(&keys)?
            .build()
            .context(hint)?;

        // Separate pointer device so libinput classifies both correctly.
        let mut buttons = AttributeSet::<evdev::Key>::new();
        for code in [MOUSE_LEFT, MOUSE_RIGHT, MOUSE_MIDDLE, MOUSE_BACK, MOUSE_FORWARD] {
            buttons.insert(evdev::Key::new(code));
        }
        let mut rel = AttributeSet::<RelativeAxisType>::new();
        rel.insert(RelativeAxisType::REL_X);
        rel.insert(RelativeAxisType::REL_Y);
        let mouse = VirtualDeviceBuilder::new()?
            .name("orbmap virtual pointer")
            .with_keys(&buttons)?
            .with_relative_axes(&rel)?
            .build()
            .context(hint)?;
        Ok(LinuxOutput { kbd, mouse })
    }
}

impl Output for LinuxOutput {
    fn emit(&mut self, key: Key, state: KeyState) {
        let value = match state {
            KeyState::Up => 0,
            KeyState::Down => 1,
            KeyState::Repeat => 2,
        };
        let ev = InputEvent::new(EventType::KEY, key.0, value);
        let dev = if key.is_mouse_button() {
            if state == KeyState::Repeat {
                return;
            }
            &mut self.mouse
        } else {
            &mut self.kbd
        };
        if let Err(e) = dev.emit(&[ev]) {
            crate::log(format!("uinput write failed: {e}"));
        }
    }
}

/// The device type of a keyboard node we should grab, if any.
fn target_kind(dev: &Device, cfg: &Config) -> Option<DeviceKind> {
    let id = dev.input_id();
    let kind = cfg.kind_of(id.vendor(), id.product())?;
    let has_keys = dev.supported_keys().map_or(false, |k| {
        k.contains(evdev::Key::KEY_1) || k.contains(evdev::Key::KEY_TAB) || k.contains(evdev::Key::KEY_A)
    });
    // Never grab a node that also moves the pointer (the Scimitar's mouse
    // interface): we only re-emit keys, so the cursor would freeze.
    let moves = dev.supported_relative_axes().map_or(false, |r| r.iter().next().is_some());
    (has_keys && !moves).then_some(kind)
}

pub fn start(shared: Arc<Shared>) -> Result<()> {
    let out = spawn_output(LinuxOutput::new()?);
    let input = spawn_engine(shared.clone(), out);
    let open: Arc<Mutex<HashMap<PathBuf, DeviceKind>>> = Default::default();

    std::thread::Builder::new().name("orbmap-scan".into()).spawn(move || loop {
        let cfg = shared.config.read().unwrap().clone();
        let mut last_err = None;
        for (path, mut dev) in evdev::enumerate() {
            if open.lock().unwrap().contains_key(&path) {
                continue;
            }
            let Some(kind) = target_kind(&dev, &cfg) else { continue };
            if let Err(e) = dev.grab() {
                last_err = Some(format!("cannot grab {} ({e}) — is another remapper running?", path.display()));
                continue;
            }
            open.lock().unwrap().insert(path.clone(), kind);
            let (open, input) = (open.clone(), input.clone());
            std::thread::spawn(move || {
                read_loop(dev, kind, input);
                open.lock().unwrap().remove(&path);
            });
        }
        let active: Vec<&str> = {
            let open = open.lock().unwrap();
            DeviceKind::ALL.into_iter().filter(|k| open.values().any(|v| v == k)).map(|k| k.name()).collect()
        };
        shared.set_status(match last_err {
            Some(e) => e,
            None if active.is_empty() => "Waiting for a device (plugged in? udev rule installed?)".into(),
            None => format!("Remapping active: {}", active.join(", ")),
        });
        std::thread::sleep(Duration::from_secs(2));
    })?;
    Ok(())
}

fn read_loop(mut dev: Device, kind: DeviceKind, input: Sender<DeviceEvent>) {
    loop {
        let events = match dev.fetch_events() {
            Ok(ev) => ev,
            Err(_) => return, // unplugged
        };
        for ev in events {
            if let InputEventKind::Key(k) = ev.kind() {
                let state = match ev.value() {
                    0 => KeyState::Up,
                    1 => KeyState::Down,
                    _ => KeyState::Repeat,
                };
                if input.send((kind, Key(k.code()), state)).is_err() {
                    return;
                }
            }
        }
    }
}

pub fn list_devices() -> Result<()> {
    for (path, dev) in evdev::enumerate() {
        let id = dev.input_id();
        println!(
            "{}  {:04x}:{:04x}  {}",
            path.display(),
            id.vendor(),
            id.product(),
            dev.name().unwrap_or("?")
        );
    }
    println!("(only devices you have permission to open are listed)");
    Ok(())
}
