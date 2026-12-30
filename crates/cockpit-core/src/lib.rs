pub mod core_hooks;
pub mod error;
pub mod host_runtime;
pub mod ipc;
pub mod runtime;
pub mod store_lock;

#[cfg(feature = "legacy-fork")]
pub mod models;
#[cfg(feature = "legacy-fork")]
pub mod modules;
#[cfg(feature = "legacy-fork")]
pub mod utils;

pub fn hello() {
    println!("Hello from cockpit-core!");
}

// Transitional stub kept solely for the legacy-fork feature.
#[cfg(feature = "legacy-fork")]
pub fn get_app_handle() -> Option<&'static tauri::AppHandle> {
    None
}
