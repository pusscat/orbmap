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
orbmap — keybind remapper for the Razer Orbweaver Chroma and Corsair Scimitar

USAGE:
    orbmap [--config PATH]            open the keybind editor (remaps while open)
    orbmap run [--config PATH]        remap without a window (for autostart);
                                      reloads the config file when it changes
    orbmap devices                    list input devices (for troubleshooting)
    orbmap config-path                print the default config file location
";

/// Print a diagnostic line. Never panics, even when stderr is gone (window mode).
pub fn log(msg: impl std::fmt::Display) {
    use std::io::Write;
    let _ = writeln!(std::io::stderr().lock(), "orbmap: {msg}");
}

/// Record panics in orbmap.log next to the config, since the window has no console.
fn install_panic_log() {
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        use std::io::Write;
        let path = Config::default_path().with_file_name("orbmap.log");
        let _ = std::fs::create_dir_all(path.parent().unwrap_or(&path));
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
            let secs = SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .map_or(0, |d| d.as_secs());
            let _ = writeln!(
                f,
                "[unix time {secs}] orbmap {} panicked: {info}",
                env!("CARGO_PKG_VERSION")
            );
        }
        default(info);
    }));
}

fn main() {
    install_panic_log();
    if let Err(e) = real_main() {
        log(format!("{e:#}"));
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
    log(format!("using {}", path.display()));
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
                    log("config reloaded");
                }
                Err(e) => log(format!("config not reloaded: {e:#}")),
            }
        }
    }
}

/// When double-clicked from Explorer, Windows gives us a console window; drop it.
/// (Kept as a console app so `orbmap run`/`devices` still print to a terminal.)
#[cfg(windows)]
fn hide_own_console() {
    use windows_sys::Win32::System::Console::{
        FreeConsole, GetConsoleProcessList, SetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE,
        STD_OUTPUT_HANDLE,
    };
    unsafe {
        let mut pids = [0u32; 2];
        if GetConsoleProcessList(pids.as_mut_ptr(), 2) == 1 {
            FreeConsole();
            // The old console handle numbers are now free, and Windows hands them
            // out again (e.g. to Interception's device handles). Clear the std
            // handles so later prints are dropped instead of written to whatever
            // reuses those numbers.
            for h in [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
                SetStdHandle(h, std::ptr::null_mut());
            }
        }
    }
}
