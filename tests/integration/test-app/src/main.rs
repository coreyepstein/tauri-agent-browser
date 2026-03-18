// Prevent a console window on Windows in release mode.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    tauri::Builder::default()
        // Load the agent-test plugin on port 9876 (default).
        // Once the app is running, connect with:
        //   agent-browser connect tauri://localhost:9876
        .plugin(tauri_plugin_agent_test::init())
        .run(tauri::generate_context!())
        .expect("error while running test app");
}
