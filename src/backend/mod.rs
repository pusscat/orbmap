//! OS-specific input capture and output injection.

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub use linux::{list_devices, start};

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use self::windows::{list_devices, start};

#[cfg(not(any(target_os = "linux", windows)))]
pub fn start(_: std::sync::Arc<crate::engine::Shared>) -> anyhow::Result<()> {
    anyhow::bail!("this platform is not supported")
}
#[cfg(not(any(target_os = "linux", windows)))]
pub fn list_devices() -> anyhow::Result<()> {
    anyhow::bail!("this platform is not supported")
}
