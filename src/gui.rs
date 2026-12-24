//! Keybind editor. Edits apply to the running remapper immediately and are
//! auto-saved to the config file.

use crate::config::{Action, DeviceConfig, DeviceKind, MacroStep, Profile};
use crate::engine::Shared;
use crate::keys::Key;
use eframe::egui::{self, Color32, RichText, Stroke, Vec2};
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Orbweaver Chroma physical layout: (label, default key name).
const GRID: [[(&str, &str); 5]; 4] = [
    [("01", "Grave"), ("02", "1"), ("03", "2"), ("04", "3"), ("05", "4")],
    [("06", "Tab"), ("07", "Q"), ("08", "W"), ("09", "E"), ("10", "R")],
    [("11", "CapsLock"), ("12", "A"), ("13", "S"), ("14", "D"), ("15", "F")],
    [("16", "LeftShift"), ("17", "Z"), ("18", "X"), ("19", "C"), ("20", "V")],
];
const THUMB: [(&str, &str); 6] = [
    ("Thumb", "LeftAlt"),
    ("D-pad up", "Up"),
    ("D-pad left", "Left"),
    ("D-pad right", "Right"),
    ("D-pad down", "Down"),
    ("Bar", "Space"),
];

/// Corsair Scimitar side panel, 3 columns x 4 rows: (label, default key name).
const SCIMITAR: [[(&str, &str); 3]; 4] = [
    [("1", "1"), ("2", "2"), ("3", "3")],
    [("4", "4"), ("5", "5"), ("6", "6")],
    [("7", "7"), ("8", "8"), ("9", "9")],
    [("10", "0"), ("11", "Minus"), ("12", "Equal")],
];

fn k(n: &str) -> Key {
    Key::from_name(n).expect("layout key")
}

/// The main keys quick map walks through: Orbweaver 01..20, Scimitar 1..12.
fn grid_keys(dev: DeviceKind) -> Vec<(&'static str, Key)> {
    match dev {
        DeviceKind::Orbweaver => GRID.iter().flatten().map(|&(l, n)| (l, k(n))).collect(),
        DeviceKind::Scimitar => SCIMITAR.iter().flatten().map(|&(l, n)| (l, k(n))).collect(),
    }
}

/// Every key drawn on the device's layout.
fn layout_keys(dev: DeviceKind) -> Vec<(&'static str, Key)> {
    let mut v = grid_keys(dev);
    if dev == DeviceKind::Orbweaver {
        v.extend(THUMB.iter().map(|&(l, n)| (l, k(n))));
    }
    v
}

/// What the device's main keys are called in the UI.
fn unit(dev: DeviceKind) -> &'static str {
    match dev {
        DeviceKind::Orbweaver => "Key",
        DeviceKind::Scimitar => "Button",
    }
}

fn mods_to_keys(m: egui::Modifiers) -> Vec<Key> {
    let mut v = vec![];
    if m.ctrl {
        v.push(k("LeftCtrl"));
    }
    if m.shift {
        v.push(k("LeftShift"));
    }
    if m.alt {
        v.push(k("LeftAlt"));
    }
    v
}

fn any_mod(m: egui::Modifiers) -> bool {
    m.ctrl || m.shift || m.alt
}

/// A typed key (plus held modifiers) as a chord. egui reports Ctrl+C/X/V as
/// clipboard events rather than key presses, so those are translated back.
fn event_chord(e: &egui::Event) -> Option<Vec<Key>> {
    match e {
        egui::Event::Key { key, pressed: true, repeat: false, modifiers, .. } => {
            let kk = egui_key(*key)?;
            let mut v = mods_to_keys(*modifiers);
            v.push(kk);
            Some(v)
        }
        egui::Event::Copy => Some(vec![k("LeftCtrl"), k("C")]),
        egui::Event::Cut => Some(vec![k("LeftCtrl"), k("X")]),
        egui::Event::Paste(_) => Some(vec![k("LeftCtrl"), k("V")]),
        _ => None,
    }
}

fn is_press(e: &egui::Event) -> bool {
    matches!(
        e,
        egui::Event::Key { pressed: true, .. } | egui::Event::Copy | egui::Event::Cut | egui::Event::Paste(_)
    )
}

/// Quick map: walk keys 01..20, binding each to the next key/combo typed.
struct QuickMap {
    index: usize,
    /// Bindings of the layer being mapped, before we started (for Cancel).
    snapshot: std::collections::BTreeMap<Key, Action>,
    /// Modifiers held since they were last all released (to bind a lone Shift etc.).
    held_mods: egui::Modifiers,
    /// A non-modifier key was pressed while modifiers were held.
    mods_used: bool,
    seen_presses: u64,
    mapped: usize,
}

enum QmCmd {
    Goto(usize),
    Assign(Vec<Key>),
    Clear,
    Finish(bool),
}

fn label_for(dev: DeviceKind, key: Key) -> String {
    if let Some((l, _)) = grid_keys(dev).into_iter().find(|g| g.1 == key) {
        return format!("{} {l}", unit(dev));
    }
    if let Some((l, _)) = layout_keys(dev).into_iter().find(|g| g.1 == key) {
        return l.to_string();
    }
    format!("{} sending {key}", unit(dev))
}

/// Compact key name for the keypad buttons ("Ctrl" rather than "LeftCtrl").
fn short_name(key: Key) -> String {
    let n = key.name();
    match n.as_str() {
        "LeftCtrl" => "Ctrl".into(),
        "LeftShift" => "Shift".into(),
        "LeftAlt" => "Alt".into(),
        "LeftMeta" => "Win".into(),
        "RightCtrl" => "RCtrl".into(),
        "RightShift" => "RShift".into(),
        "RightAlt" => "RAlt".into(),
        "RightMeta" => "RWin".into(),
        _ => n,
    }
}

fn summary(a: Option<&Action>) -> String {
    match a {
        None => "default".into(),
        Some(Action::Disabled) => "off".into(),
        Some(Action::Keys(ks)) if ks.is_empty() => "(none)".into(),
        Some(Action::Keys(ks)) => ks.iter().map(|&k| short_name(k)).collect::<Vec<_>>().join("+"),
        Some(Action::Macro(s)) => format!("macro ({})", s.len()),
        Some(Action::Hypershift) => "Hypershift".into(),
        Some(Action::NextProfile) => "next profile".into(),
        Some(Action::Profile(p)) => format!("→ {p}"),
    }
}

#[derive(PartialEq, Clone, Copy)]
enum Kind {
    Default,
    Disabled,
    Keys,
    Macro,
    Hypershift,
    NextProfile,
    Profile,
}

impl Kind {
    const ALL: [(Kind, &'static str); 7] = [
        (Kind::Default, "Default"),
        (Kind::Keys, "Key / combo"),
        (Kind::Macro, "Macro"),
        (Kind::Disabled, "Disabled"),
        (Kind::Hypershift, "Hypershift"),
        (Kind::NextProfile, "Next profile"),
        (Kind::Profile, "Switch profile"),
    ];
    fn of(a: &Option<Action>) -> Kind {
        match a {
            None => Kind::Default,
            Some(Action::Disabled) => Kind::Disabled,
            Some(Action::Keys(_)) => Kind::Keys,
            Some(Action::Macro(_)) => Kind::Macro,
            Some(Action::Hypershift) => Kind::Hypershift,
            Some(Action::NextProfile) => Kind::NextProfile,
            Some(Action::Profile(_)) => Kind::Profile,
        }
    }
}

pub struct App {
    shared: Arc<Shared>,
    path: PathBuf,
    /// The device tab being edited.
    device: DeviceKind,
    selected: Key,
    shift_layer: bool,
    follow_presses: bool,
    seen_presses: u64,
    recording: bool,
    dirty_at: Option<Instant>,
    save_error: Option<String>,
    rename: Option<String>,
    quickmap: Option<QuickMap>,
    notice: Option<(String, Instant)>,
}

impl App {
    pub fn new(shared: Arc<Shared>, path: PathBuf) -> Self {
        let seen = shared.press_counter.load(Ordering::Relaxed);
        App {
            shared,
            path,
            device: DeviceKind::Orbweaver,
            selected: k("Grave"),
            shift_layer: false,
            follow_presses: true,
            seen_presses: seen,
            recording: false,
            dirty_at: None,
            save_error: None,
            rename: None,
            quickmap: None,
            notice: None,
        }
    }

    fn switch_device(&mut self, dev: DeviceKind) {
        if self.device != dev {
            self.device = dev;
            self.selected = grid_keys(dev)[0].1;
            self.recording = false;
            self.rename = None;
        }
    }

    /// Read access to the settings of the device being edited.
    fn dev_cfg<R>(&self, f: impl FnOnce(&DeviceConfig) -> R) -> R {
        f(self.shared.config.read().unwrap().device(self.device))
    }

    fn dev_cfg_mut<R>(&self, f: impl FnOnce(&mut DeviceConfig) -> R) -> R {
        f(self.shared.config.write().unwrap().device_mut(self.device))
    }

    fn profile_names(&self) -> Vec<String> {
        self.dev_cfg(|c| c.profiles.iter().map(|p| p.name.clone()).collect())
    }

    fn start_quickmap(&mut self) {
        let shift = self.shift_layer;
        let snapshot = self.dev_cfg(|cfg| {
            let p = &cfg.profiles[cfg.active_index()];
            if shift { p.hypershift.clone() } else { p.keys.clone() }
        });
        self.shared.capture.store(true, Ordering::Relaxed);
        self.recording = false;
        self.rename = None;
        self.quickmap = Some(QuickMap {
            index: 0,
            snapshot,
            held_mods: Default::default(),
            mods_used: false,
            seen_presses: self.shared.press_counter.load(Ordering::Relaxed),
            mapped: 0,
        });
        self.selected = grid_keys(self.device)[0].1;
    }

    fn quickmap_cmd(&mut self, cmd: QmCmd) {
        let grid = grid_keys(self.device);
        let Some(qm) = &self.quickmap else { return };
        let index = qm.index;
        let key = grid[index].1;
        let goto = match cmd {
            QmCmd::Goto(i) => i,
            QmCmd::Assign(chord) => {
                // Mapping a key to what it already sends is just the default.
                let a = if chord == [key] { None } else { Some(Action::Keys(chord)) };
                self.set_binding(key, a);
                if let Some(qm) = &mut self.quickmap {
                    qm.mapped += 1;
                }
                index + 1
            }
            QmCmd::Clear => {
                self.set_binding(key, None);
                index + 1
            }
            QmCmd::Finish(keep) => {
                let qm = self.quickmap.take().unwrap();
                self.shared.capture.store(false, Ordering::Relaxed);
                let msg = if keep {
                    format!("Quick map done: {} key{} mapped", qm.mapped, if qm.mapped == 1 { "" } else { "s" })
                } else {
                    let shift = self.shift_layer;
                    self.with_profile(|p| *(if shift { &mut p.hypershift } else { &mut p.keys }) = qm.snapshot);
                    self.dirty();
                    "Quick map cancelled: changes undone".to_string()
                };
                self.notice = Some((msg, Instant::now()));
                return;
            }
        };
        if goto >= grid.len() {
            self.quickmap_cmd(QmCmd::Finish(true));
        } else if let Some(qm) = &mut self.quickmap {
            qm.index = goto;
            self.selected = grid[goto].1;
        }
    }

    /// Read keyboard and device input while quick map is active.
    fn quickmap_input(&mut self, ctx: &egui::Context) {
        let dev = self.device;
        let grid = grid_keys(dev);
        let counter = self.shared.press_counter.load(Ordering::Relaxed);
        let last = *self.shared.last_pressed.lock().unwrap();
        let Some(qm) = &mut self.quickmap else { return };

        // Keep keyboard focus off widgets so Space/Enter/Tab don't press buttons.
        ctx.memory_mut(|m| {
            if let Some(id) = m.focused() {
                m.surrender_focus(id);
            }
        });

        let mut cmd = None;

        // Device: the highlighted key skips, another main key jumps to it.
        if counter != qm.seen_presses {
            qm.seen_presses = counter;
            if let Some((_, key, _)) = last.filter(|l| l.0 == dev) {
                if key == grid[qm.index].1 {
                    cmd = Some(QmCmd::Goto(qm.index + 1));
                } else if let Some(i) = grid.iter().position(|g| g.1 == key) {
                    cmd = Some(QmCmd::Goto(i));
                }
            }
        }

        // Keyboard: a key (with any modifiers) or a lone modifier.
        ctx.input(|i| {
            for e in &i.events {
                // Any key pressed while modifiers are held means they were part of a combo.
                if is_press(e) && (any_mod(i.modifiers) || any_mod(qm.held_mods)) {
                    qm.mods_used = true;
                }
                if let Some(chord) = event_chord(e) {
                    cmd = Some(QmCmd::Assign(chord));
                }
            }
            let m = i.modifiers;
            if any_mod(m) {
                qm.held_mods.ctrl |= m.ctrl;
                qm.held_mods.shift |= m.shift;
                qm.held_mods.alt |= m.alt;
            } else if any_mod(qm.held_mods) {
                if !qm.mods_used && cmd.is_none() {
                    cmd = Some(QmCmd::Assign(mods_to_keys(qm.held_mods)));
                }
                qm.held_mods = Default::default();
                qm.mods_used = false;
            }
        });

        if let Some(c) = cmd {
            self.quickmap_cmd(c);
        }
    }

    fn quickmap_panel(&mut self, ui: &mut egui::Ui) {
        let dev = self.device;
        let grid = grid_keys(dev);
        let Some(qm) = &self.quickmap else { return };
        let (label, key) = grid[qm.index];
        let index = qm.index;
        let current = summary(self.binding(key).as_ref());

        ui.heading("Quick map");
        ui.label(format!(
            "{} {} of {} · {} layer",
            unit(dev),
            index + 1,
            grid.len(),
            if self.shift_layer { "Hypershift" } else { "Base" }
        ));
        ui.add_space(16.0);
        ui.label(RichText::new(format!("{} {label}", unit(dev))).size(40.0).strong().color(Color32::from_rgb(255, 160, 40)));
        ui.label(format!("Currently: {current}"));
        ui.add_space(16.0);
        ui.label("Press a key or combo on your keyboard to map it here.");
        ui.label(format!(
            "Press this {0} on the {1} to skip it, or another {1} {0} to jump to it.",
            unit(dev).to_lowercase(),
            dev.name()
        ));
        ui.add_space(16.0);

        let mut cmd = None;
        ui.horizontal(|ui| {
            if ui.add_enabled(index > 0, egui::Button::new("◀ Back")).clicked() {
                cmd = Some(QmCmd::Goto(index - 1));
            }
            if ui.button("Skip ▶").clicked() {
                cmd = Some(QmCmd::Goto(index + 1));
            }
            if ui.button("Reset to default").on_hover_text("Clear this key's binding and move on").clicked() {
                cmd = Some(QmCmd::Clear);
            }
        });
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if ui.button("Done").clicked() {
                cmd = Some(QmCmd::Finish(true));
            }
            if ui.button("Cancel").on_hover_text("Undo everything mapped in this quick map").clicked() {
                cmd = Some(QmCmd::Finish(false));
            }
        });
        if let Some(c) = cmd {
            self.quickmap_cmd(c);
        }
    }

    fn dirty(&mut self) {
        self.dirty_at = Some(Instant::now());
    }

    fn with_profile<R>(&self, f: impl FnOnce(&mut Profile) -> R) -> R {
        self.dev_cfg_mut(|cfg| {
            let i = cfg.active_index();
            f(&mut cfg.profiles[i])
        })
    }

    fn binding(&self, key: Key) -> Option<Action> {
        let shift = self.shift_layer;
        self.dev_cfg(|cfg| {
            let p = cfg.active()?;
            if shift { p.hypershift.get(&key) } else { p.keys.get(&key) }.cloned()
        })
    }

    fn set_binding(&mut self, key: Key, a: Option<Action>) {
        let shift = self.shift_layer;
        self.with_profile(|p| {
            let map = if shift { &mut p.hypershift } else { &mut p.keys };
            match a {
                Some(a) => map.insert(key, a),
                None => map.remove(&key),
            };
        });
        self.dirty();
    }

    fn top_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.heading("orbmap");
            ui.separator();
            for dev in DeviceKind::ALL {
                let tab = RichText::new(dev.name()).size(16.0).strong();
                if ui.selectable_label(self.device == dev, tab).clicked() {
                    self.switch_device(dev);
                }
            }
            ui.separator();
            ui.label("Profile:");
            let names = self.profile_names();
            let active = self.dev_cfg(|c| c.active_profile.clone());
            let mut chosen = active.clone();
            egui::ComboBox::from_id_salt("profile")
                .selected_text(&active)
                .show_ui(ui, |ui| {
                    for n in &names {
                        ui.selectable_value(&mut chosen, n.clone(), n);
                    }
                });
            if chosen != active {
                self.dev_cfg_mut(|c| c.active_profile = chosen);
                self.dirty();
            }

            if let Some(buf) = &mut self.rename {
                let r = ui.text_edit_singleline(buf);
                let done = ui.button("OK").clicked() || (r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)));
                if done {
                    let new = buf.trim().to_string();
                    self.rename = None;
                    let mut cfg = self.shared.config.write().unwrap();
                    let c = cfg.device_mut(self.device);
                    if !new.is_empty() && !c.profiles.iter().any(|p| p.name == new) {
                        let old = c.active_profile.clone();
                        let i = c.active_index();
                        c.profiles[i].name = new.clone();
                        c.active_profile = new.clone();
                        // keep "switch to profile" bindings pointing at it
                        for p in &mut c.profiles {
                            for a in p.keys.values_mut().chain(p.hypershift.values_mut()) {
                                if *a == Action::Profile(old.clone()) {
                                    *a = Action::Profile(new.clone());
                                }
                            }
                        }
                        drop(cfg);
                        self.dirty();
                    }
                } else if ui.button("Cancel").clicked() {
                    self.rename = None;
                }
            } else {
                if ui.button("Rename").clicked() {
                    self.rename = Some(active.clone());
                }
                if ui.button("New").clicked() {
                    self.add_profile(None);
                }
                if ui.button("Duplicate").clicked() {
                    self.add_profile(Some(active.clone()));
                }
                if ui.add_enabled(names.len() > 1, egui::Button::new("Delete")).clicked() {
                    self.dev_cfg_mut(|c| {
                        let i = c.active_index();
                        c.profiles.remove(i);
                        c.normalize();
                    });
                    self.dirty();
                }
            }
        });
    }

    fn add_profile(&mut self, copy_of: Option<String>) {
        let mut cfg = self.shared.config.write().unwrap();
        let c = cfg.device_mut(self.device);
        let mut n = c.profiles.len() + 1;
        let name = loop {
            let cand = format!("Profile {n}");
            if !c.profiles.iter().any(|p| p.name == cand) {
                break cand;
            }
            n += 1;
        };
        let mut p = match copy_of.and_then(|src| c.profiles.iter().find(|p| p.name == src).cloned()) {
            Some(p) => p,
            None => Profile::new(""),
        };
        p.name = name.clone();
        c.profiles.push(p);
        c.active_profile = name;
        drop(cfg);
        self.dirty();
    }

    fn key_button(&mut self, ui: &mut egui::Ui, label: &str, key: Key, size: Vec2) {
        let a = self.binding(key);
        let recent = self
            .shared
            .last_pressed
            .lock()
            .unwrap()
            .map_or(false, |(d, lk, at)| d == self.device && lk == key && at.elapsed() < Duration::from_millis(400));
        let text = format!("{label}\n{}", summary(a.as_ref()));
        let mut b = egui::Button::new(RichText::new(text).size(12.0)).min_size(size);
        if a.is_some() {
            b = b.fill(ui.visuals().selection.bg_fill.gamma_multiply(0.35));
        }
        if recent {
            b = b.fill(Color32::from_rgb(40, 160, 60));
        }
        let quick_target = self.quickmap.is_some() && self.selected == key;
        if quick_target {
            b = b
                .fill(Color32::from_rgb(255, 160, 40))
                .stroke(Stroke::new(3.0_f32, Color32::WHITE));
        } else if self.selected == key {
            b = b.stroke(Stroke::new(2.0_f32, ui.visuals().selection.stroke.color));
        }
        let resp = ui.add(b);
        if quick_target {
            resp.scroll_to_me(None);
        }
        if resp.clicked() {
            if self.quickmap.is_some() {
                if let Some(i) = grid_keys(self.device).iter().position(|g| g.1 == key) {
                    self.quickmap_cmd(QmCmd::Goto(i));
                }
            } else {
                self.selected = key;
                self.recording = false;
            }
        }
    }

    fn device_panel(&mut self, ui: &mut egui::Ui) {
        let idle = self.quickmap.is_none();
        ui.add_enabled_ui(idle, |ui| {
            ui.horizontal(|ui| {
                ui.selectable_value(&mut self.shift_layer, false, "Base layer");
                ui.selectable_value(&mut self.shift_layer, true, "Hypershift layer");
            });
        });
        ui.add_space(4.0);
        let dev = self.device;
        let grid = grid_keys(dev);
        if idle {
            let text = format!(
                "⚡ Quick map {}s {}–{}",
                unit(dev).to_lowercase(),
                grid[0].0,
                grid[grid.len() - 1].0
            );
            let b = egui::Button::new(RichText::new(text).strong()).min_size(Vec2::new(200.0, 28.0));
            if ui
                .add(b)
                .on_hover_text(format!(
                    "Steps through the {} main {}s; press a key on your keyboard to map each one",
                    grid.len(),
                    unit(dev).to_lowercase()
                ))
                .clicked()
            {
                self.start_quickmap();
            }
        } else {
            ui.colored_label(Color32::from_rgb(255, 160, 40), "Quick map in progress…");
        }
        ui.add_space(8.0);
        let sz = Vec2::new(86.0, 52.0);
        if dev == DeviceKind::Scimitar {
            self.scimitar_layout(ui, sz);
        } else {
            self.orbweaver_layout(ui, sz);
        }

        ui.add_space(12.0);
        ui.checkbox(&mut self.follow_presses, "Select a key by pressing it on the device");
        let mut enabled = self.shared.enabled.load(Ordering::Relaxed);
        if ui.checkbox(&mut enabled, "Remapping enabled").changed() {
            self.shared.enabled.store(enabled, Ordering::Relaxed);
        }
    }

    fn scimitar_layout(&mut self, ui: &mut egui::Ui, sz: Vec2) {
        ui.label("Side panel");
        for row in SCIMITAR {
            ui.horizontal(|ui| {
                for (l, n) in row {
                    self.key_button(ui, l, k(n), sz);
                }
            });
        }
        ui.add_space(8.0);
        ui.label(
            RichText::new("Left/right click, the wheel and the DPI buttons are handled by the mouse itself.")
                .weak()
                .size(11.0),
        );
    }

    fn orbweaver_layout(&mut self, ui: &mut egui::Ui, sz: Vec2) {
        for row in GRID {
            ui.horizontal(|ui| {
                for (l, n) in row {
                    self.key_button(ui, l, k(n), sz);
                }
            });
        }
        ui.add_space(12.0);
        ui.label("Thumb module");
        ui.horizontal(|ui| {
            self.key_button(ui, THUMB[0].0, k(THUMB[0].1), sz);
            ui.vertical(|ui| {
                ui.horizontal(|ui| {
                    ui.add_space(sz.x + 8.0);
                    self.key_button(ui, THUMB[1].0, k(THUMB[1].1), sz);
                });
                ui.horizontal(|ui| {
                    self.key_button(ui, THUMB[2].0, k(THUMB[2].1), sz);
                    ui.add_space(sz.x + 8.0);
                    self.key_button(ui, THUMB[3].0, k(THUMB[3].1), sz);
                });
                ui.horizontal(|ui| {
                    ui.add_space(sz.x + 8.0);
                    self.key_button(ui, THUMB[4].0, k(THUMB[4].1), sz);
                });
            });
        });
        self.key_button(ui, THUMB[5].0, k(THUMB[5].1), Vec2::new(sz.x * 2.0, sz.y));
    }

    fn editor(&mut self, ui: &mut egui::Ui) {
        let key = self.selected;
        ui.heading(format!(
            "{} {}",
            label_for(self.device, key),
            if self.shift_layer { "(Hypershift)" } else { "" }
        ));
        ui.label(RichText::new(format!("Device sends: {key}")).weak());
        ui.add_space(8.0);

        let original = self.binding(key);
        let mut a = original.clone();
        let mut kind = Kind::of(&a);
        ui.horizontal_wrapped(|ui| {
            for (kd, name) in Kind::ALL {
                ui.selectable_value(&mut kind, kd, name);
            }
        });
        if kind != Kind::of(&a) {
            a = match kind {
                Kind::Default => None,
                Kind::Disabled => Some(Action::Disabled),
                Kind::Keys => Some(Action::Keys(vec![])),
                Kind::Macro => Some(Action::Macro(vec![])),
                Kind::Hypershift => Some(Action::Hypershift),
                Kind::NextProfile => Some(Action::NextProfile),
                Kind::Profile => Some(Action::Profile(self.profile_names()[0].clone())),
            };
            self.recording = false;
        }
        ui.separator();

        match &mut a {
            None => {
                ui.label(format!("Passes through as {key}."));
            }
            Some(Action::Disabled) => {
                ui.label("This key does nothing.");
            }
            Some(Action::Hypershift) => {
                ui.label("Hold this key to use the Hypershift layer bindings for the other keys.");
                if self.shift_layer {
                    ui.colored_label(Color32::YELLOW, "Hypershift keys belong on the base layer.");
                }
            }
            Some(Action::NextProfile) => {
                ui.label("Cycles to the next profile.");
            }
            Some(Action::Profile(name)) => {
                let names = self.profile_names();
                egui::ComboBox::from_id_salt("target_profile")
                    .selected_text(name.as_str())
                    .show_ui(ui, |ui| {
                        for n in names {
                            ui.selectable_value(name, n.clone(), n);
                        }
                    });
            }
            Some(Action::Keys(keys)) => self.keys_editor(ui, keys),
            Some(Action::Macro(steps)) => macro_editor(ui, steps),
        }

        if a != original {
            self.set_binding(key, a);
        }
    }

    fn keys_editor(&mut self, ui: &mut egui::Ui, keys: &mut Vec<Key>) {
        ui.label("Keys pressed (held together, in this order):");
        ui.horizontal_wrapped(|ui| {
            let mut remove = None;
            for (i, k) in keys.iter().enumerate() {
                if ui.button(format!("{k}  ✕")).on_hover_text("Remove").clicked() {
                    remove = Some(i);
                }
            }
            if let Some(i) = remove {
                keys.remove(i);
            }
        });
        ui.horizontal(|ui| {
            let mut add: Option<Key> = None;
            egui::ComboBox::from_id_salt("add_key")
                .selected_text("Add key…")
                .height(400.0)
                .show_ui(ui, |ui| {
                    for k in Key::all() {
                        if ui.selectable_label(false, k.name()).clicked() {
                            add = Some(k);
                        }
                    }
                });
            if let Some(k) = add {
                if !keys.contains(&k) {
                    keys.push(k);
                }
            }
            let label = if self.recording { "Press a key combo on your keyboard…" } else { "Record" };
            if ui.selectable_label(self.recording, label).clicked() {
                self.recording = !self.recording;
            }
            if ui.button("Clear").clicked() {
                keys.clear();
            }
        });
        if self.recording {
            if let Some(chord) = ui.input(|i| i.events.iter().find_map(event_chord)) {
                *keys = chord;
                self.recording = false;
            }
        }
    }

    fn other_keys(&mut self, ui: &mut egui::Ui) {
        // Keys bound in the config that aren't on the layout.
        let known: Vec<Key> = layout_keys(self.device).into_iter().map(|(_, k)| k).collect();
        let extra: Vec<Key> = self.dev_cfg(|c| {
            c.active()
                .map(|p| p.keys.keys().chain(p.hypershift.keys()).copied().filter(|k| !known.contains(k)).collect())
                .unwrap_or_default()
        });
        if !extra.is_empty() {
            ui.separator();
            ui.label("Other bound keys:");
            ui.horizontal_wrapped(|ui| {
                for key in extra {
                    if ui.selectable_label(self.selected == key, key.name()).clicked() {
                        self.selected = key;
                    }
                }
            });
        }
    }
}

fn macro_editor(ui: &mut egui::Ui, steps: &mut Vec<MacroStep>) {
    ui.label("Plays once when the key is pressed:");
    let mut action: Option<(usize, i32)> = None; // (index, -1 up / +1 down / 0 remove)
    for (i, step) in steps.iter_mut().enumerate() {
        ui.horizontal(|ui| {
            ui.push_id(i, |ui| {
                let kinds = ["Tap", "Press", "Release", "Delay"];
                let cur = match step {
                    MacroStep::Tap(_) => 0,
                    MacroStep::Press(_) => 1,
                    MacroStep::Release(_) => 2,
                    MacroStep::Delay(_) => 3,
                };
                let mut sel = cur;
                egui::ComboBox::from_id_salt("kind")
                    .width(80.0)
                    .selected_text(kinds[sel])
                    .show_ui(ui, |ui| {
                        for (j, n) in kinds.iter().enumerate() {
                            ui.selectable_value(&mut sel, j, *n);
                        }
                    });
                if sel != cur {
                    let key = match step {
                        MacroStep::Tap(k) | MacroStep::Press(k) | MacroStep::Release(k) => *k,
                        MacroStep::Delay(_) => k("A"),
                    };
                    *step = match sel {
                        0 => MacroStep::Tap(key),
                        1 => MacroStep::Press(key),
                        2 => MacroStep::Release(key),
                        _ => MacroStep::Delay(50),
                    };
                }
                match step {
                    MacroStep::Tap(key) | MacroStep::Press(key) | MacroStep::Release(key) => {
                        key_picker(ui, key)
                    }
                    MacroStep::Delay(ms) => {
                        ui.add(egui::DragValue::new(ms).range(1..=60_000).suffix(" ms"));
                    }
                }
                if ui.small_button("▲").clicked() {
                    action = Some((i, -1));
                }
                if ui.small_button("▼").clicked() {
                    action = Some((i, 1));
                }
                if ui.small_button("✕").clicked() {
                    action = Some((i, 0));
                }
            });
        });
    }
    match action {
        Some((i, 0)) => {
            steps.remove(i);
        }
        Some((i, -1)) if i > 0 => steps.swap(i, i - 1),
        Some((i, 1)) if i + 1 < steps.len() => steps.swap(i, i + 1),
        _ => {}
    }
    ui.horizontal(|ui| {
        if ui.button("+ Tap key").clicked() {
            steps.push(MacroStep::Tap(k("A")));
        }
        if ui.button("+ Delay").clicked() {
            steps.push(MacroStep::Delay(50));
        }
    });
}

fn key_picker(ui: &mut egui::Ui, key: &mut Key) {
    egui::ComboBox::from_id_salt("key")
        .width(120.0)
        .height(400.0)
        .selected_text(key.name())
        .show_ui(ui, |ui| {
            for kk in Key::all() {
                ui.selectable_value(key, kk, kk.name());
            }
        });
}

fn egui_key(key: egui::Key) -> Option<Key> {
    use egui::Key as E;
    let name = match key {
        E::ArrowUp => "Up",
        E::ArrowDown => "Down",
        E::ArrowLeft => "Left",
        E::ArrowRight => "Right",
        E::Escape => "Esc",
        E::Tab => "Tab",
        E::Backspace => "Backspace",
        E::Enter => "Enter",
        E::Space => "Space",
        E::Insert => "Insert",
        E::Delete => "Delete",
        E::Home => "Home",
        E::End => "End",
        E::PageUp => "PageUp",
        E::PageDown => "PageDown",
        E::Minus => "Minus",
        E::Equals => "Equal",
        E::Comma => "Comma",
        E::Period => "Period",
        E::Semicolon => "Semicolon",
        E::Slash => "Slash",
        E::Backslash => "Backslash",
        E::OpenBracket => "LeftBracket",
        E::CloseBracket => "RightBracket",
        E::Backtick => "Grave",
        E::Quote => "Apostrophe",
        E::Plus => "Equal",
        // Letters, digits, F-keys: egui names match ours ("A", "1", "F5").
        other => other.name(),
    };
    Key::from_name(name)
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // Follow presses on the device.
        let n = self.shared.press_counter.load(Ordering::Relaxed);
        if self.quickmap.is_some() {
            self.quickmap_input(ctx);
            self.seen_presses = n;
        } else if n != self.seen_presses {
            self.seen_presses = n;
            if self.follow_presses && !self.recording {
                let last = *self.shared.last_pressed.lock().unwrap();
                if let Some((dev, key, _)) = last {
                    self.switch_device(dev);
                    self.selected = key;
                }
            }
        }

        egui::TopBottomPanel::top("top").show(ctx, |ui| {
            ui.add_space(4.0);
            let idle = self.quickmap.is_none();
            ui.add_enabled_ui(idle, |ui| self.top_bar(ui));
            ui.add_space(4.0);
        });
        egui::TopBottomPanel::bottom("status").show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label(self.shared.status());
                for dev in DeviceKind::ALL {
                    if self.shared.hypershift_active[dev.index()].load(Ordering::Relaxed) {
                        ui.colored_label(Color32::YELLOW, format!("{} HYPERSHIFT", dev.name()));
                    }
                }
                if let Some((msg, at)) = &self.notice {
                    if at.elapsed() < Duration::from_secs(6) {
                        ui.separator();
                        ui.colored_label(Color32::from_rgb(255, 160, 40), msg);
                    }
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    match &self.save_error {
                        Some(e) => ui.colored_label(Color32::RED, format!("Save failed: {e}")),
                        None if self.dirty_at.is_some() => ui.label("Saving…"),
                        None => ui.label(RichText::new(format!("Saved to {}", self.path.display())).weak()),
                    };
                });
            });
        });
        egui::SidePanel::left("device").resizable(false).show(ctx, |ui| {
            ui.add_space(6.0);
            self.device_panel(ui);
        });
        egui::CentralPanel::default().show(ctx, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| {
                if self.quickmap.is_some() {
                    self.quickmap_panel(ui);
                } else {
                    self.editor(ui);
                    self.other_keys(ui);
                }
            });
        });

        if let Some(at) = self.dirty_at {
            if at.elapsed() > Duration::from_millis(400) {
                let cfg = self.shared.config.read().unwrap().clone();
                self.save_error = cfg.save(&self.path).err().map(|e| e.to_string());
                self.dirty_at = None;
            }
        }
        ctx.request_repaint_after(Duration::from_millis(100));
    }
}

pub fn run(shared: Arc<Shared>, path: PathBuf) -> anyhow::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("orbmap — keybinds")
            .with_inner_size([1000.0, 620.0]),
        ..Default::default()
    };
    eframe::run_native(
        "orbmap",
        options,
        Box::new(move |_cc| Ok(Box::new(App::new(shared, path)))),
    )
    .map_err(|e| anyhow::anyhow!("GUI error: {e}"))
}
