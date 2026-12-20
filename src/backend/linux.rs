//! Linux: grab the device's evdev nodes exclusively and re-emit through uinput.

use crate::engine::{spawn_engine, spawn_output, KeyEvent, KeyState, Output, Shared};
use crate::keys::{Key, MOUSE_BACK, MOUSE_FORWARD, MOUSE_LEFT, MOUSE_MIDDLE, MOUSE_RIGHT};
use anyhow::{Context, Result};
use evdev::uinput::{VirtualDevice, VirtualDeviceBuilder};
use evdev::{AttributeSet, Device, EventType, InputEvent, InputEventKind, RelativeAxisType};
use std::collections::HashSet;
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

fn is_target(dev: &Device, ids: &[(u16, u16)]) -> bool {
    let id = dev.input_id();
    ids.contains(&(id.vendor(), id.product()))
        && dev.supported_keys().map_or(false, |k| {
            k.contains(evdev::Key::KEY_TAB) || k.contains(evdev::Key::KEY_A)
        })
}

pub fn start(shared: Arc<Shared>) -> Result<()> {
    let out = spawn_output(LinuxOutput::new()?);
    let input = spawn_engine(shared.clone(), out);
    let open: Arc<Mutex<HashSet<PathBuf>>> = Default::default();

    std::thread::Builder::new().name("orbmap-scan".into()).spawn(move || loop {
        let ids = shared.config.read().unwrap().device_ids();
        let mut last_err = None;
        for (path, mut dev) in evdev::enumerate() {
            if open.lock().unwrap().contains(&path) || !is_target(&dev, &ids) {
                continue;
            }
            if let Err(e) = dev.grab() {
                last_err = Some(format!("cannot grab {} ({e}) — is another remapper running?", path.display()));
                continue;
            }
            open.lock().unwrap().insert(path.clone());
            let (open, input) = (open.clone(), input.clone());
            std::thread::spawn(move || {
                read_loop(dev, input);
                open.lock().unwrap().remove(&path);
            });
        }
        let n = open.lock().unwrap().len();
        shared.set_status(match (n, last_err) {
            (_, Some(e)) => e,
            (0, None) => "Waiting for device (plugged in? udev rule installed?)".into(),
            (n, None) => format!("Remapping active ({n} input node{})", if n == 1 { "" } else { "s" }),
        });
        std::thread::sleep(Duration::from_secs(2));
    })?;
    Ok(())
}

fn read_loop(mut dev: Device, input: Sender<KeyEvent>) {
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
                if input.send((Key(k.code()), state)).is_err() {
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
