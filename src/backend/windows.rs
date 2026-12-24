//! Windows: capture the device with the Interception driver
//! (https://github.com/oblitum/Interception), which can tell keyboards apart
//! and swallow their input. interception.dll is loaded at runtime so the app
//! still starts (and can explain what's missing) when it isn't installed.

use crate::config::DeviceKind;
use crate::engine::{spawn_engine, spawn_output, KeyState, Output, Shared};
use crate::keys::{Key, MOUSE_BACK, MOUSE_FORWARD, MOUSE_LEFT, MOUSE_MIDDLE, MOUSE_RIGHT};
use anyhow::{anyhow, Result};
use libloading::Library;
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

type Context = *mut c_void;
type Predicate = unsafe extern "C" fn(device: i32) -> i32;

const KEY_UP: u16 = 0x01;
const KEY_E0: u16 = 0x02;
const KEY_E1: u16 = 0x04;
const FILTER_KEY_ALL: u16 = 0xFFFF;
const MAX_KEYBOARD: i32 = 10;

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct KeyStroke {
    code: u16,
    state: u16,
    information: u32,
}

struct Api {
    _lib: Library,
    create_context: unsafe extern "C" fn() -> Context,
    set_filter: unsafe extern "C" fn(Context, Predicate, u16),
    wait_with_timeout: unsafe extern "C" fn(Context, u32) -> i32,
    send: unsafe extern "C" fn(Context, i32, *const c_void, u32) -> i32,
    receive: unsafe extern "C" fn(Context, i32, *mut c_void, u32) -> i32,
    get_hardware_id: unsafe extern "C" fn(Context, i32, *mut c_void, u32) -> u32,
}

impl Api {
    fn load() -> Result<Api> {
        unsafe {
            let lib = Library::new("interception.dll").map_err(|e| {
                anyhow!("interception.dll not found ({e}). Put it next to orbmap.exe — see README")
            })?;
            macro_rules! sym {
                ($n:literal) => {
                    *lib.get($n).map_err(|e| anyhow!("interception.dll: {e}"))?
                };
            }
            Ok(Api {
                create_context: sym!(b"interception_create_context\0"),
                set_filter: sym!(b"interception_set_filter\0"),
                wait_with_timeout: sym!(b"interception_wait_with_timeout\0"),
                send: sym!(b"interception_send\0"),
                receive: sym!(b"interception_receive\0"),
                get_hardware_id: sym!(b"interception_get_hardware_id\0"),
                _lib: lib,
            })
        }
    }

    fn context(&self) -> Result<Ctx> {
        let c = unsafe { (self.create_context)() };
        if c.is_null() {
            return Err(anyhow!(
                "Interception driver is not installed (or needs a reboot) — see README"
            ));
        }
        Ok(Ctx(c))
    }

    fn hardware_id(&self, ctx: &Ctx, dev: i32) -> String {
        let mut buf = [0u16; 512];
        let n = unsafe {
            (self.get_hardware_id)(ctx.0, dev, buf.as_mut_ptr().cast(), (buf.len() * 2) as u32)
        } as usize;
        let n = (n / 2).min(buf.len());
        // Multi-string; first entry is the most specific id.
        let s = &buf[..n];
        let end = s.iter().position(|&c| c == 0).unwrap_or(s.len());
        String::from_utf16_lossy(&s[..end])
    }
}

/// Interception contexts are plain handles; we only use each from one thread.
struct Ctx(Context);
unsafe impl Send for Ctx {}

unsafe extern "C" fn is_keyboard(device: i32) -> i32 {
    (1..=MAX_KEYBOARD).contains(&device) as i32
}

/// Which configured device type a hardware id belongs to.
fn matches(hwid: &str, ids: &[(u16, u16, DeviceKind)]) -> Option<DeviceKind> {
    let h = hwid.to_ascii_uppercase();
    ids.iter()
        .find(|(v, p, _)| h.contains(&format!("VID_{v:04X}&PID_{p:04X}")))
        .map(|&(_, _, k)| k)
}

fn active_status(seen: &[Option<i32>; 2]) -> String {
    let parts: Vec<String> = DeviceKind::ALL
        .into_iter()
        .filter_map(|k| seen[k.index()].map(|d| format!("{} (keyboard #{d})", k.name())))
        .collect();
    format!("Remapping active: {}", parts.join(", "))
}

struct WinOutput {
    api: Arc<Api>,
    ctx: Ctx,
    device: Arc<AtomicI32>,
}

impl Output for WinOutput {
    fn emit(&mut self, key: Key, state: KeyState) {
        if key.is_mouse_button() {
            if state != KeyState::Repeat {
                send_mouse(key.0, state == KeyState::Down);
            }
            return;
        }
        let Some((sc, e0)) = key.to_win() else { return };
        let mut flags = if state == KeyState::Up { KEY_UP } else { 0 };
        if e0 {
            flags |= KEY_E0;
        }
        let stroke = KeyStroke { code: sc, state: flags, information: 0 };
        let dev = self.device.load(Ordering::Relaxed);
        unsafe { (self.api.send)(self.ctx.0, dev, (&stroke as *const KeyStroke).cast(), 1) };
    }
}

fn send_mouse(code: u16, down: bool) {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
    let (flags, data) = match (code, down) {
        (MOUSE_LEFT, true) => (MOUSEEVENTF_LEFTDOWN, 0),
        (MOUSE_LEFT, false) => (MOUSEEVENTF_LEFTUP, 0),
        (MOUSE_RIGHT, true) => (MOUSEEVENTF_RIGHTDOWN, 0),
        (MOUSE_RIGHT, false) => (MOUSEEVENTF_RIGHTUP, 0),
        (MOUSE_MIDDLE, true) => (MOUSEEVENTF_MIDDLEDOWN, 0),
        (MOUSE_MIDDLE, false) => (MOUSEEVENTF_MIDDLEUP, 0),
        (MOUSE_BACK, true) => (MOUSEEVENTF_XDOWN, 1),
        (MOUSE_BACK, false) => (MOUSEEVENTF_XUP, 1),
        (MOUSE_FORWARD, true) => (MOUSEEVENTF_XDOWN, 2),
        (MOUSE_FORWARD, false) => (MOUSEEVENTF_XUP, 2),
        _ => return,
    };
    let input = INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT { dx: 0, dy: 0, mouseData: data, dwFlags: flags, time: 0, dwExtraInfo: 0 },
        },
    };
    unsafe { SendInput(1, &input, std::mem::size_of::<INPUT>() as i32) };
}

pub fn start(shared: Arc<Shared>) -> Result<()> {
    let api = Arc::new(Api::load()?);
    let in_ctx = api.context()?;
    let out_ctx = api.context()?;
    let device = Arc::new(AtomicI32::new(1));

    let out = spawn_output(WinOutput { api: api.clone(), ctx: out_ctx, device: device.clone() });
    let input = spawn_engine(shared.clone(), out);

    shared.set_status("Waiting for a device (press a key on it)");
    std::thread::Builder::new().name("orbmap-capture".into()).spawn(move || {
        let ctx = in_ctx;
        unsafe { (api.set_filter)(ctx.0, is_keyboard, FILTER_KEY_ALL) };
        // device index -> (device type, checked at)
        let mut cache: HashMap<i32, (Option<DeviceKind>, Instant)> = HashMap::new();
        // Interception device index last seen for each device type.
        let mut seen: [Option<i32>; 2] = [None; 2];
        loop {
            let dev = unsafe { (api.wait_with_timeout)(ctx.0, 1000) };
            if dev <= 0 {
                continue;
            }
            let mut s = KeyStroke::default();
            let n = unsafe { (api.receive)(ctx.0, dev, (&mut s as *mut KeyStroke).cast(), 1) };
            if n <= 0 {
                continue;
            }
            let pass = |s: &KeyStroke| unsafe {
                (api.send)(ctx.0, dev, (s as *const KeyStroke).cast(), 1);
            };

            let target = match cache.get(&dev) {
                Some(&(t, at)) if at.elapsed() < Duration::from_secs(5) => t,
                _ => {
                    let ids = shared.config.read().unwrap().all_ids();
                    let t = matches(&api.hardware_id(&ctx, dev), &ids);
                    cache.insert(dev, (t, Instant::now()));
                    t
                }
            };
            let Some(kind) = target else {
                pass(&s);
                continue;
            };
            if s.state & KEY_E1 != 0 {
                pass(&s);
                continue;
            }
            match Key::from_win(s.code, s.state & KEY_E0 != 0) {
                Some(k) => {
                    device.store(dev, Ordering::Relaxed);
                    if seen[kind.index()] != Some(dev) {
                        seen[kind.index()] = Some(dev);
                        shared.set_status(active_status(&seen));
                    }
                    let st = if s.state & KEY_UP != 0 { KeyState::Up } else { KeyState::Down };
                    if input.send((kind, k, st)).is_err() {
                        pass(&s);
                    }
                }
                None => pass(&s),
            }
        }
    })?;
    Ok(())
}

pub fn list_devices() -> Result<()> {
    let api = Api::load()?;
    let ctx = api.context()?;
    let ids = crate::config::Config::default().all_ids();
    for dev in 1..=MAX_KEYBOARD {
        let id = api.hardware_id(&ctx, dev);
        if !id.is_empty() {
            match matches(&id, &ids) {
                Some(k) => println!("keyboard #{dev}: {id}  <- {}", k.name()),
                None => println!("keyboard #{dev}: {id}"),
            }
        }
    }
    Ok(())
}
