#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use comprism_core::config::{DEFAULT_API_BIND_HOST, DEFAULT_API_BIND_PORT, SCHEMA_VERSION};

fn main() {
    let _config_schema_version = SCHEMA_VERSION;
    let _default_api_endpoint = (DEFAULT_API_BIND_HOST, DEFAULT_API_BIND_PORT);

    if let Err(err) = tauri::Builder::default().run(tauri::generate_context!()) {
        eprintln!("failed to run ComPrism desktop shell: {err}");
        std::process::exit(1);
    }
}
