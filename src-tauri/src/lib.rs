pub mod agent;
pub mod input;
pub mod provider;
pub mod safety;
pub mod storage;
pub mod vision;
pub mod voice;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .run(tauri::generate_context!())
        .expect("error al iniciar la aplicación AI Companion");
}
