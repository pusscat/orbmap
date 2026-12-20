//! Keybind editor. Edits apply to the running remapper immediately and are
//! auto-saved to the config file.

use crate::config::{Action, MacroStep, Profile};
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
    ("D-pad ▲", "Up"),
    ("D-pad ◀", "Left"),
    ("D-pad ▶", "Right"),
    ("D-pad ▼", "Down"),
    ("Bar", "Space"),
];

fn k(n: &str) -> Key {
    Key::from_name(n).expect("layout key")
}

fn label_for(key: Key) -> String {
    for row in GRID {
        for (l, n) in row {
            if k(n) == key {
                return format!("Key {l}");
            }
        }
    }
    for (l, n) in THUMB {
        if k(n) == key {
            return l.to_string();
        }
    }
    format!("Key sending {key}")
}

fn summary(a: Option<&Action>) -> String {
    match a {
        None => "default".into(),
        Some(Action::Disabled) => "off".into(),
        Some(Action::Keys(ks)) if ks.is_empty() => "(none)".into(),
        Some(Action::Keys(ks)) => ks.iter().map(|k| k.name()).collect::<Vec<_>>().join("+"),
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
    selected: Key,
    shift_layer: bool,
    follow_presses: bool,
    seen_presses: u64,
    recording: bool,
    dirty_at: Option<Instant>,
    save_error: Option<String>,
    rename: Option<String>,
}

impl App {
    pub fn new(shared: Arc<Shared>, path: PathBuf) -> Self {
        let seen = shared.press_counter.load(Ordering::Relaxed);
        App {
            shared,
            path,
            selected: k("Grave"),
            shift_layer: false,
            follow_presses: true,
            seen_presses: seen,
            recording: false,
            dirty_at: None,
            save_error: None,
            rename: None,
        }
    }

    fn dirty(&mut self) {
        self.dirty_at = Some(Instant::now());
    }

    fn with_profile<R>(&self, f: impl FnOnce(&mut Profile) -> R) -> R {
        let mut cfg = self.shared.config.write().unwrap();
        let i = cfg.active_index();
        f(&mut cfg.profiles[i])
    }

    fn binding(&self, key: Key) -> Option<Action> {
        let cfg = self.shared.config.read().unwrap();
        let p = cfg.active()?;
        if self.shift_layer { p.hypershift.get(&key) } else { p.keys.get(&key) }.cloned()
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
            ui.label("Profile:");
            let (names, active) = {
                let c = self.shared.config.read().unwrap();
                (c.profiles.iter().map(|p| p.name.clone()).collect::<Vec<_>>(), c.active_profile.clone())
            };
            let mut chosen = active.clone();
            egui::ComboBox::from_id_salt("profile")
                .selected_text(&active)
                .show_ui(ui, |ui| {
                    for n in &names {
                        ui.selectable_value(&mut chosen, n.clone(), n);
                    }
                });
            if chosen != active {
                self.shared.config.write().unwrap().active_profile = chosen;
                self.dirty();
            }

            if let Some(buf) = &mut self.rename {
                let r = ui.text_edit_singleline(buf);
                let done = ui.button("OK").clicked() || (r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)));
                if done {
                    let new = buf.trim().to_string();
                    self.rename = None;
                    let mut c = self.shared.config.write().unwrap();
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
                        drop(c);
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
                    let mut c = self.shared.config.write().unwrap();
                    let i = c.active_index();
                    c.profiles.remove(i);
                    c.normalize();
                    drop(c);
                    self.dirty();
                }
            }
        });
    }

    fn add_profile(&mut self, copy_of: Option<String>) {
        let mut c = self.shared.config.write().unwrap();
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
        drop(c);
        self.dirty();
    }

    fn key_button(&mut self, ui: &mut egui::Ui, label: &str, key: Key, size: Vec2) {
        let a = self.binding(key);
        let recent = self
            .shared
            .last_pressed
            .lock()
            .unwrap()
            .map_or(false, |(lk, at)| lk == key && at.elapsed() < Duration::from_millis(400));
        let text = format!("{label}\n{}", summary(a.as_ref()));
        let mut b = egui::Button::new(RichText::new(text).size(12.0)).min_size(size);
        if a.is_some() {
            b = b.fill(ui.visuals().selection.bg_fill.gamma_multiply(0.35));
        }
        if recent {
            b = b.fill(Color32::from_rgb(40, 160, 60));
        }
        if self.selected == key {
            b = b.stroke(Stroke::new(2.0_f32,ui.visuals().selection.stroke.color));
        }
        if ui.add(b).clicked() {
            self.selected = key;
            self.recording = false;
        }
    }

    fn device_panel(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.selectable_value(&mut self.shift_layer, false, "Base layer");
            ui.selectable_value(&mut self.shift_layer, true, "Hypershift layer");
        });
        ui.add_space(8.0);
        let sz = Vec2::new(86.0, 52.0);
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

        ui.add_space(12.0);
        ui.checkbox(&mut self.follow_presses, "Select a key by pressing it on the device");
        let mut enabled = self.shared.enabled.load(Ordering::Relaxed);
        if ui.checkbox(&mut enabled, "Remapping enabled").changed() {
            self.shared.enabled.store(enabled, Ordering::Relaxed);
        }
    }

    fn editor(&mut self, ui: &mut egui::Ui) {
        let key = self.selected;
        ui.heading(format!(
            "{} {}",
            label_for(key),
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
                Kind::Profile => Some(Action::Profile(
                    self.shared.config.read().unwrap().profiles[0].name.clone(),
                )),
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
                let names: Vec<String> =
                    self.shared.config.read().unwrap().profiles.iter().map(|p| p.name.clone()).collect();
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
            if let Some(chord) = ui.input(|i| {
                i.events.iter().find_map(|e| match e {
                    egui::Event::Key { key, pressed: true, modifiers, .. } => {
                        let mut v = vec![];
                        if modifiers.ctrl {
                            v.push(k("LeftCtrl"));
                        }
                        if modifiers.shift {
                            v.push(k("LeftShift"));
                        }
                        if modifiers.alt {
                            v.push(k("LeftAlt"));
                        }
                        v.extend(egui_key(*key));
                        Some(v)
                    }
                    _ => None,
                })
            }) {
                *keys = chord;
                self.recording = false;
            }
        }
    }

    fn other_keys(&mut self, ui: &mut egui::Ui) {
        // Keys bound in the config that aren't on the layout (e.g. other devices).
        let known: Vec<Key> = GRID.iter().flatten().chain(THUMB.iter()).map(|(_, n)| k(n)).collect();
        let extra: Vec<Key> = {
            let c = self.shared.config.read().unwrap();
            c.active()
                .map(|p| p.keys.keys().chain(p.hypershift.keys()).copied().filter(|k| !known.contains(k)).collect())
                .unwrap_or_default()
        };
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
        if n != self.seen_presses {
            self.seen_presses = n;
            if self.follow_presses && !self.recording {
                if let Some((key, _)) = *self.shared.last_pressed.lock().unwrap() {
                    self.selected = key;
                }
            }
        }

        egui::TopBottomPanel::top("top").show(ctx, |ui| {
            ui.add_space(4.0);
            self.top_bar(ui);
            ui.add_space(4.0);
        });
        egui::TopBottomPanel::bottom("status").show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label(self.shared.status());
                if self.shared.hypershift_active.load(Ordering::Relaxed) {
                    ui.colored_label(Color32::YELLOW, "HYPERSHIFT");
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
                self.editor(ui);
                self.other_keys(ui);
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
            .with_title("orbmap — Orbweaver keybinds")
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
