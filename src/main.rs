mod backend;
mod config;
mod engine;
mod gui;
mod keys;

use anyhow::Result;
use config::Config;
use engine::Shared;
use std::path::PathBuf;
use std::time::{Duration, SystemTime};

const USAGE: &str = "\
orbmap — keybind remapper for the Razer Orbweaver Chroma

USAGE:
    orbmap [--config PATH]            open the keybind editor (remaps while open)
    orbmap run [--config PATH]        remap without a window (for autostart);
                                      reloads the config file when it changes
    orbmap devices                    list input devices (for troubleshooting)
    orbmap config-path                print the default config file location
";

fn main() {
    if let Err(e) = real_main() {
        eprintln!("orbmap: {e:#}");
        std::process::exit(1);
    }
}

fn real_main() -> Result<()> {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let mut config_path = Config::default_path();
    if let Some(i) = args.iter().position(|a| a == "--config" || a == "-c") {
        args.remove(i);
        if i < args.len() {
            config_path = PathBuf::from(args.remove(i));
        } else {
            anyhow::bail!("--config needs a path");
        }
    }

    match args.first().map(String::as_str) {
        None | Some("gui") => run_gui(config_path),
        Some("run") => run_headless(config_path),
        Some("devices") => backend::list_devices(),
        Some("config-path") => {
            println!("{}", config_path.display());
            Ok(())
        }
        Some("-h" | "--help" | "help") => {
            print!("{USAGE}");
            Ok(())
        }
        Some(other) => anyhow::bail!("unknown command {other:?}\n\n{USAGE}"),
    }
}

fn run_gui(path: PathBuf) -> Result<()> {
    #[cfg(windows)]
    hide_own_console();

    let cfg = Config::load_or_create(&path)?;
    let shared = Shared::new(cfg);
    if let Err(e) = backend::start(shared.clone()) {
        // Keep the editor usable; show why remapping isn't running.
        shared.set_status(format!("Remapping not running: {e:#}"));
    }
    gui::run(shared, path)
}

fn run_headless(path: PathBuf) -> Result<()> {
    // Started from a shortcut / at login: don't leave a console window open.
    #[cfg(windows)]
    hide_own_console();

    let cfg = Config::load_or_create(&path)?;
    eprintln!("orbmap: using {}", path.display());
    let shared = Shared::new(cfg);
    backend::start(shared.clone())?;

    let mtime = |p: &PathBuf| std::fs::metadata(p).and_then(|m| m.modified()).ok();
    let mut last: Option<SystemTime> = mtime(&path);
    loop {
        std::thread::sleep(Duration::from_secs(1));
        let now = mtime(&path);
        if now != last {
            last = now;
            match Config::load_or_create(&path) {
                Ok(c) => {
                    *shared.config.write().unwrap() = c;
                    eprintln!("orbmap: config reloaded");
                }
                Err(e) => eprintln!("orbmap: config not reloaded: {e:#}"),
            }
        }
    }
}

/// When double-clicked from Explorer, Windows gives us a console window; drop it.
/// (Kept as a console app so `orbmap run`/`devices` still print to a terminal.)
#[cfg(windows)]
fn hide_own_console() {
    use windows_sys::Win32::System::Console::{FreeConsole, GetConsoleProcessList};
    unsafe {
        let mut pids = [0u32; 2];
        if GetConsoleProcessList(pids.as_mut_ptr(), 2) == 1 {
            FreeConsole();
        }
    }
}
