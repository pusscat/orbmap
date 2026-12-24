//! Platform-independent remapping logic.
//!
//! Backends feed physical key events in; the engine decides what to emit and
//! sends output events to the backend's output thread.

use crate::config::{Action, Config, DeviceKind, MacroStep};
use crate::keys::Key;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum KeyState {
    Up,
    Down,
    Repeat,
}

pub type KeyEvent = (Key, KeyState);
/// A physical key event from one of the devices.
pub type DeviceEvent = (DeviceKind, Key, KeyState);

/// State shared between the GUI / CLI, the engine and the backend.
pub struct Shared {
    pub config: RwLock<Config>,
    /// When false, everything passes through unchanged.
    pub enabled: AtomicBool,
    /// Last physical key pressed on a device (for the GUI's "press a key to select").
    pub last_pressed: Mutex<Option<(DeviceKind, Key, Instant)>>,
    pub press_counter: AtomicU64,
    /// Per device, indexed by `DeviceKind::index`.
    pub hypershift_active: [AtomicBool; 2],
    /// When true, device keys are only recorded (for the GUI's quick map), never emitted.
    pub capture: AtomicBool,
    /// Human-readable backend status.
    pub status: Mutex<String>,
}

impl Shared {
    pub fn new(config: Config) -> Arc<Shared> {
        Arc::new(Shared {
            config: RwLock::new(config),
            enabled: AtomicBool::new(true),
            last_pressed: Mutex::new(None),
            press_counter: AtomicU64::new(0),
            hypershift_active: [AtomicBool::new(false), AtomicBool::new(false)],
            capture: AtomicBool::new(false),
            status: Mutex::new("Startingâ€¦".into()),
        })
    }

    pub fn set_status(&self, s: impl Into<String>) {
        let s = s.into();
        let mut cur = self.status.lock().unwrap();
        if *cur != s {
            crate::log(&s);
            *cur = s;
        }
    }

    pub fn status(&self) -> String {
        self.status.lock().unwrap().clone()
    }
}

/// Something that can emit keys to the OS.
pub trait Output: Send + 'static {
    fn emit(&mut self, key: Key, state: KeyState);
}

/// Run an output sink on its own thread; returns the sender to feed it.
pub fn spawn_output(mut sink: impl Output) -> Sender<KeyEvent> {
    let (tx, rx): (Sender<KeyEvent>, Receiver<KeyEvent>) = channel();
    std::thread::Builder::new()
        .name("orbmap-output".into())
        .spawn(move || {
            for (k, s) in rx {
                sink.emit(k, s);
            }
        })
        .expect("spawn output thread");
    tx
}

/// Start the engine thread. Returns the sender backends push physical events into.
pub fn spawn_engine(shared: Arc<Shared>, out: Sender<KeyEvent>) -> Sender<DeviceEvent> {
    let (tx, rx) = channel::<DeviceEvent>();
    std::thread::Builder::new()
        .name("orbmap-engine".into())
        .spawn(move || {
            let mut e = Engine::new(shared, out);
            for (d, k, s) in rx {
                e.handle(d, k, s);
            }
        })
        .expect("spawn engine thread");
    tx
}

enum Active {
    /// Output keys currently held because of this physical key.
    Keys(Vec<Key>),
    Hypershift,
    Nothing,
}

pub struct Engine {
    shared: Arc<Shared>,
    out: Sender<KeyEvent>,
    active: HashMap<(DeviceKind, Key), Active>,
    /// How many physical keys hold each output key down (across devices).
    held: HashMap<Key, u32>,
    /// Hypershift keys held, per device.
    hypershift: [u32; 2],
}

impl Engine {
    pub fn new(shared: Arc<Shared>, out: Sender<KeyEvent>) -> Self {
        Engine { shared, out, active: HashMap::new(), held: HashMap::new(), hypershift: [0; 2] }
    }

    fn press(&mut self, k: Key) {
        let n = self.held.entry(k).or_insert(0);
        *n += 1;
        if *n == 1 {
            let _ = self.out.send((k, KeyState::Down));
        }
    }

    fn release(&mut self, k: Key) {
        match self.held.get_mut(&k) {
            Some(n) if *n > 1 => *n -= 1,
            Some(_) => {
                self.held.remove(&k);
                let _ = self.out.send((k, KeyState::Up));
            }
            None => {
                let _ = self.out.send((k, KeyState::Up));
            }
        }
    }

    fn lookup(&self, dev: DeviceKind, key: Key) -> Option<Action> {
        if !self.shared.enabled.load(Ordering::Relaxed) {
            return None;
        }
        let cfg = self.shared.config.read().unwrap();
        let p = cfg.device(dev).active()?;
        if self.hypershift[dev.index()] > 0 {
            if let Some(a) = p.hypershift.get(&key) {
                return Some(a.clone());
            }
        }
        p.keys.get(&key).cloned()
    }

    pub fn handle(&mut self, dev: DeviceKind, key: Key, mut state: KeyState) {
        let id = (dev, key);
        if state == KeyState::Down && self.active.contains_key(&id) {
            state = KeyState::Repeat; // Windows reports auto-repeat as repeated "down"
        }
        match state {
            KeyState::Down => {
                *self.shared.last_pressed.lock().unwrap() = Some((dev, key, Instant::now()));
                self.shared.press_counter.fetch_add(1, Ordering::Relaxed);

                if self.shared.capture.load(Ordering::Relaxed) {
                    self.active.insert(id, Active::Nothing);
                    return;
                }

                let active = match self.lookup(dev, key) {
                    None => {
                        self.press(key);
                        Active::Keys(vec![key])
                    }
                    Some(Action::Disabled) => Active::Nothing,
                    Some(Action::Keys(ks)) => {
                        for &k in &ks {
                            self.press(k);
                        }
                        Active::Keys(ks)
                    }
                    Some(Action::Macro(steps)) => {
                        run_macro(steps, self.out.clone());
                        Active::Nothing
                    }
                    Some(Action::Hypershift) => {
                        self.hypershift[dev.index()] += 1;
                        self.shared.hypershift_active[dev.index()].store(true, Ordering::Relaxed);
                        Active::Hypershift
                    }
                    Some(Action::NextProfile) => {
                        let mut cfg = self.shared.config.write().unwrap();
                        let cfg = cfg.device_mut(dev);
                        if !cfg.profiles.is_empty() {
                            let i = (cfg.active_index() + 1) % cfg.profiles.len();
                            cfg.active_profile = cfg.profiles[i].name.clone();
                        }
                        Active::Nothing
                    }
                    Some(Action::Profile(name)) => {
                        let mut cfg = self.shared.config.write().unwrap();
                        let cfg = cfg.device_mut(dev);
                        if cfg.profiles.iter().any(|p| p.name == name) {
                            cfg.active_profile = name;
                        }
                        Active::Nothing
                    }
                };
                self.active.insert(id, active);
            }
            KeyState::Repeat => {
                if let Some(Active::Keys(ks)) = self.active.get(&id) {
                    if let Some(&last) = ks.last() {
                        let _ = self.out.send((last, KeyState::Repeat));
                    }
                }
            }
            KeyState::Up => match self.active.remove(&id) {
                Some(Active::Keys(ks)) => {
                    for &k in ks.iter().rev() {
                        self.release(k);
                    }
                }
                Some(Active::Hypershift) => {
                    let h = &mut self.hypershift[dev.index()];
                    *h = h.saturating_sub(1);
                    self.shared.hypershift_active[dev.index()].store(*h > 0, Ordering::Relaxed);
                }
                Some(Active::Nothing) => {}
                // Key was already down when we started: let its release through.
                None => {
                    let _ = self.out.send((key, KeyState::Up));
                }
            },
        }
    }
}

fn run_macro(steps: Vec<MacroStep>, out: Sender<KeyEvent>) {
    std::thread::spawn(move || {
        // Small gap so games polling at frame rate see each event.
        let gap = Duration::from_millis(8);
        for step in steps {
            match step {
                MacroStep::Tap(k) => {
                    let _ = out.send((k, KeyState::Down));
                    std::thread::sleep(gap);
                    let _ = out.send((k, KeyState::Up));
                    std::thread::sleep(gap);
                }
                MacroStep::Press(k) => {
                    let _ = out.send((k, KeyState::Down));
                    std::thread::sleep(gap);
                }
                MacroStep::Release(k) => {
                    let _ = out.send((k, KeyState::Up));
                    std::thread::sleep(gap);
                }
                MacroStep::Delay(ms) => std::thread::sleep(Duration::from_millis(ms)),
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Profile;

    const O: DeviceKind = DeviceKind::Orbweaver;
    const S: DeviceKind = DeviceKind::Scimitar;

    fn k(n: &str) -> Key {
        Key::from_name(n).unwrap()
    }

    fn setup(p: Profile) -> (Engine, Receiver<KeyEvent>) {
        let mut cfg = Config::default();
        cfg.orbweaver.active_profile = p.name.clone();
        cfg.orbweaver.profiles = vec![p];
        let (tx, rx) = channel();
        (Engine::new(Shared::new(cfg), tx), rx)
    }

    fn drain(rx: &Receiver<KeyEvent>) -> Vec<KeyEvent> {
        rx.try_iter().collect()
    }

    #[test]
    fn passthrough_and_chord() {
        let mut p = Profile::new("P");
        p.keys.insert(k("Tab"), Action::Keys(vec![k("LeftCtrl"), k("C")]));
        let (mut e, rx) = setup(p);
        e.handle(O, k("A"), KeyState::Down);
        e.handle(O, k("A"), KeyState::Up);
        assert_eq!(drain(&rx), vec![(k("A"), KeyState::Down), (k("A"), KeyState::Up)]);
        e.handle(O, k("Tab"), KeyState::Down);
        e.handle(O, k("Tab"), KeyState::Up);
        assert_eq!(
            drain(&rx),
            vec![
                (k("LeftCtrl"), KeyState::Down),
                (k("C"), KeyState::Down),
                (k("C"), KeyState::Up),
                (k("LeftCtrl"), KeyState::Up)
            ]
        );
    }

    #[test]
    fn hypershift_layer_and_release_order() {
        let mut p = Profile::new("P");
        p.keys.insert(k("CapsLock"), Action::Hypershift);
        p.keys.insert(k("Q"), Action::Keys(vec![k("1")]));
        p.hypershift.insert(k("Q"), Action::Keys(vec![k("F1")]));
        let (mut e, rx) = setup(p);
        e.handle(O, k("CapsLock"), KeyState::Down);
        e.handle(O, k("Q"), KeyState::Down);
        e.handle(O, k("CapsLock"), KeyState::Up); // released before Q
        e.handle(O, k("Q"), KeyState::Up);
        assert_eq!(drain(&rx), vec![(k("F1"), KeyState::Down), (k("F1"), KeyState::Up)]);
        e.handle(O, k("Q"), KeyState::Down);
        assert_eq!(drain(&rx), vec![(k("1"), KeyState::Down)]);
    }

    #[test]
    fn shared_output_key_refcount() {
        let mut p = Profile::new("P");
        p.keys.insert(k("Z"), Action::Keys(vec![k("LeftShift")]));
        p.keys.insert(k("X"), Action::Keys(vec![k("LeftShift")]));
        let (mut e, rx) = setup(p);
        e.handle(O, k("Z"), KeyState::Down);
        e.handle(O, k("X"), KeyState::Down);
        e.handle(O, k("Z"), KeyState::Up);
        assert_eq!(drain(&rx), vec![(k("LeftShift"), KeyState::Down)]);
        e.handle(O, k("X"), KeyState::Up);
        assert_eq!(drain(&rx), vec![(k("LeftShift"), KeyState::Up)]);
    }

    #[test]
    fn capture_records_but_emits_nothing() {
        let (mut e, rx) = setup(Profile::new("P"));
        e.shared.capture.store(true, Ordering::Relaxed);
        e.handle(O, k("Q"), KeyState::Down);
        e.handle(O, k("Q"), KeyState::Down);
        e.handle(O, k("Q"), KeyState::Up);
        assert!(drain(&rx).is_empty());
        assert_eq!(e.shared.last_pressed.lock().unwrap().map(|(_, k, _)| k), Some(k("Q")));
        assert_eq!(e.shared.press_counter.load(Ordering::Relaxed), 1);
        e.shared.capture.store(false, Ordering::Relaxed);
        e.handle(O, k("Q"), KeyState::Down);
        assert_eq!(drain(&rx), vec![(k("Q"), KeyState::Down)]);
    }

    #[test]
    fn disabled_and_repeat() {
        let mut p = Profile::new("P");
        p.keys.insert(k("W"), Action::Disabled);
        let (mut e, rx) = setup(p);
        e.handle(O, k("W"), KeyState::Down);
        e.handle(O, k("W"), KeyState::Up);
        e.handle(O, k("E"), KeyState::Down);
        e.handle(O, k("E"), KeyState::Down); // windows-style repeat
        assert_eq!(drain(&rx), vec![(k("E"), KeyState::Down), (k("E"), KeyState::Repeat)]);
    }

    #[test]
    fn devices_have_separate_bindings_and_hypershift() {
        let mut p = Profile::new("P");
        p.keys.insert(k("1"), Action::Keys(vec![k("F1")]));
        p.keys.insert(k("CapsLock"), Action::Hypershift);
        let (mut e, rx) = setup(p);
        {
            let mut cfg = e.shared.config.write().unwrap();
            let s = &mut cfg.scimitar.profiles[0];
            s.keys.insert(k("1"), Action::Keys(vec![k("F9")]));
            s.hypershift.insert(k("2"), Action::Keys(vec![k("F10")]));
        }
        // Same key code, different device, different binding.
        e.handle(O, k("1"), KeyState::Down);
        e.handle(S, k("1"), KeyState::Down);
        e.handle(S, k("1"), KeyState::Up);
        e.handle(O, k("1"), KeyState::Up);
        assert_eq!(
            drain(&rx),
            vec![(k("F1"), KeyState::Down), (k("F9"), KeyState::Down), (k("F9"), KeyState::Up), (k("F1"), KeyState::Up)]
        );
        // Orbweaver Hypershift doesn't shift the Scimitar.
        e.handle(O, k("CapsLock"), KeyState::Down);
        assert!(e.shared.hypershift_active[O.index()].load(Ordering::Relaxed));
        assert!(!e.shared.hypershift_active[S.index()].load(Ordering::Relaxed));
        e.handle(S, k("2"), KeyState::Down);
        e.handle(S, k("2"), KeyState::Up);
        assert_eq!(drain(&rx), vec![(k("2"), KeyState::Down), (k("2"), KeyState::Up)]);
        assert_eq!(e.shared.last_pressed.lock().unwrap().map(|(d, _, _)| d), Some(S));
    }
}