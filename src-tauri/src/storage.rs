use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use thiserror::Error;

const KEYRING_SERVICE: &str = "ai-companion-win";
const KEYRING_USER: &str = "opencode_go_api_key";
const KEYRING_DEEPGRAM_USER: &str = "deepgram_api_key";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Language {
    Es,
    En,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CompanionMode {
    Guide,
    Auto,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MouseSpeed {
    Slow,
    Normal,
    Fast,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum ReasoningMode {
    #[default]
    Auto,
    None,
    Low,
    High,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum VoiceMode {
    #[default]
    PushToTalk,
    HandsFree,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum EchoGuardMode {
    #[default]
    Standard,
    SpeakerSafe,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum AvatarMode {
    #[default]
    Rig2d,
    Image,
    Vrm,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct AvatarImageSlots {
    pub idle: Option<String>,
    pub talking: Option<String>,
    pub blink: Option<String>,
    pub thinking: Option<String>,
}

fn default_avatar_enabled() -> bool {
    true
}

fn default_avatar_size_px() -> u32 {
    220
}

fn default_avatar_always_on_top() -> bool {
    true
}

fn default_avatar_bounce_enabled() -> bool {
    true
}

fn default_avatar_talk_threshold() -> f32 {
    0.08
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AvatarSettings {
    #[serde(default = "default_avatar_enabled")]
    pub enabled: bool,
    pub mode: AvatarMode,
    #[serde(default = "default_avatar_size_px")]
    pub size_px: u32,
    pub position_x: Option<i32>,
    pub position_y: Option<i32>,
    #[serde(default = "default_avatar_always_on_top")]
    pub always_on_top: bool,
    pub locked: bool,
    #[serde(default = "default_avatar_bounce_enabled")]
    pub bounce_enabled: bool,
    #[serde(default = "default_avatar_talk_threshold")]
    pub talk_threshold: f32,
    pub vrm_spring_bones: bool,
    pub vrm_sit_mode: bool,
    pub vrm_rotation_deg: f32,
    pub image_slots: AvatarImageSlots,
    pub vrm_file: Option<String>,
}

impl Default for AvatarSettings {
    fn default() -> Self {
        Self {
            enabled: default_avatar_enabled(),
            mode: AvatarMode::Rig2d,
            size_px: default_avatar_size_px(),
            position_x: None,
            position_y: None,
            always_on_top: default_avatar_always_on_top(),
            locked: false,
            bounce_enabled: default_avatar_bounce_enabled(),
            talk_threshold: default_avatar_talk_threshold(),
            vrm_spring_bones: false,
            vrm_sit_mode: false,
            vrm_rotation_deg: 0.0,
            image_slots: AvatarImageSlots::default(),
            vrm_file: None,
        }
    }
}

fn default_vad_silence_ms() -> u32 {
    900
}

fn default_barge_in_enabled() -> bool {
    true
}

fn default_wake_word_window_secs() -> u32 {
    12
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AppSettings {
    pub language: Language,
    pub mode: CompanionMode,
    pub model_id: Option<String>,
    pub mouse_speed: MouseSpeed,
    pub reasoning_mode: ReasoningMode,
    pub hotkey: String,
    pub voice_id: String,
    pub onboarding_complete: bool,
    pub voice_mode: VoiceMode,
    #[serde(default = "default_vad_silence_ms")]
    pub vad_silence_ms: u32,
    #[serde(default = "default_barge_in_enabled")]
    pub barge_in_enabled: bool,
    pub echo_guard_mode: EchoGuardMode,
    pub wake_word_enabled: bool,
    #[serde(default = "default_wake_word_window_secs")]
    pub wake_word_window_secs: u32,
    pub avatar: AvatarSettings,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            language: Language::Es,
            mode: CompanionMode::Guide,
            model_id: None,
            mouse_speed: MouseSpeed::Normal,
            reasoning_mode: ReasoningMode::Auto,
            hotkey: "Ctrl+Shift+Space".into(),
            voice_id: "es_ES-davefx-medium".into(),
            onboarding_complete: false,
            voice_mode: VoiceMode::PushToTalk,
            vad_silence_ms: default_vad_silence_ms(),
            barge_in_enabled: default_barge_in_enabled(),
            echo_guard_mode: EchoGuardMode::Standard,
            wake_word_enabled: false,
            wake_word_window_secs: default_wake_word_window_secs(),
            avatar: AvatarSettings::default(),
        }
    }
}

#[derive(Debug, Error)]
pub enum StorageError {
    #[error("No se pudo acceder al archivo de configuración: {0}")]
    Io(#[from] std::io::Error),
    #[error("No se pudo procesar el formato de configuración: {0}")]
    Json(#[from] serde_json::Error),
    #[error("No se pudo acceder al almacén seguro de Windows: {0}")]
    Keyring(String),
}

pub trait SecretStore: Send + Sync {
    fn get_api_key(&self) -> Result<Option<String>, StorageError>;
    fn set_api_key(&self, key: &str) -> Result<(), StorageError>;
    fn delete_api_key(&self) -> Result<(), StorageError>;

    fn get_deepgram_api_key(&self) -> Result<Option<String>, StorageError> {
        Ok(None)
    }
    fn set_deepgram_api_key(&self, _key: &str) -> Result<(), StorageError> {
        Ok(())
    }
    fn delete_deepgram_api_key(&self) -> Result<(), StorageError> {
        Ok(())
    }
}

#[derive(Debug, Default, Clone, Copy)]
pub struct KeyringSecretStore;

impl KeyringSecretStore {
    pub fn new() -> Self {
        Self
    }

    fn entry() -> Result<keyring::Entry, StorageError> {
        keyring::Entry::new(KEYRING_SERVICE, KEYRING_USER)
            .map_err(|err| StorageError::Keyring(err.to_string()))
    }

    fn deepgram_entry() -> Result<keyring::Entry, StorageError> {
        keyring::Entry::new(KEYRING_SERVICE, KEYRING_DEEPGRAM_USER)
            .map_err(|err| StorageError::Keyring(err.to_string()))
    }
}

impl SecretStore for KeyringSecretStore {
    fn get_api_key(&self) -> Result<Option<String>, StorageError> {
        match Self::entry()?.get_password() {
            Ok(secret) => Ok(Some(secret)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(err) => Err(StorageError::Keyring(err.to_string())),
        }
    }

    fn set_api_key(&self, key: &str) -> Result<(), StorageError> {
        Self::entry()?
            .set_password(key)
            .map_err(|err| StorageError::Keyring(err.to_string()))
    }

    fn delete_api_key(&self) -> Result<(), StorageError> {
        match Self::entry()?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(err) => Err(StorageError::Keyring(err.to_string())),
        }
    }

    fn get_deepgram_api_key(&self) -> Result<Option<String>, StorageError> {
        match Self::deepgram_entry()?.get_password() {
            Ok(secret) => Ok(Some(secret)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(err) => Err(StorageError::Keyring(err.to_string())),
        }
    }

    fn set_deepgram_api_key(&self, key: &str) -> Result<(), StorageError> {
        Self::deepgram_entry()?
            .set_password(key)
            .map_err(|err| StorageError::Keyring(err.to_string()))
    }

    fn delete_deepgram_api_key(&self) -> Result<(), StorageError> {
        match Self::deepgram_entry()?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(err) => Err(StorageError::Keyring(err.to_string())),
        }
    }
}

#[derive(Debug, Clone)]
pub struct SettingsStore {
    path: PathBuf,
}

impl SettingsStore {
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }

    pub fn default_path() -> PathBuf {
        let base = std::env::var_os("APPDATA")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."));
        base.join("ai-companion").join("settings.json")
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn load(&self) -> AppSettings {
        let Ok(contents) = fs::read_to_string(&self.path) else {
            return AppSettings::default();
        };
        let cleaned = contents.trim_start_matches('\u{feff}');
        serde_json::from_str(cleaned).unwrap_or_default()
    }

    pub fn save(&self, settings: &AppSettings) -> Result<(), StorageError> {
        if let Some(parent) = self.path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)?;
            }
        }

        let payload = serde_json::to_vec_pretty(settings)?;
        let mut tmp_os = self.path.as_os_str().to_os_string();
        tmp_os.push(".tmp");
        let tmp_path = PathBuf::from(tmp_os);

        let write_result = (|| -> Result<(), std::io::Error> {
            let mut file = File::create(&tmp_path)?;
            file.write_all(&payload)?;
            file.sync_all()?;
            Ok(())
        })();

        if let Err(err) = write_result {
            let _ = fs::remove_file(&tmp_path);
            return Err(StorageError::Io(err));
        }

        if let Err(err) = fs::rename(&tmp_path, &self.path) {
            let _ = fs::remove_file(&tmp_path);
            return Err(StorageError::Io(err));
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn settings_defaults_and_roundtrip() {
        let dir = tempdir().unwrap();
        let store = SettingsStore::new(dir.path().join("settings.json"));
        let defaults = store.load();
        assert_eq!(defaults.language, Language::Es);
        assert_eq!(defaults.mode, CompanionMode::Guide);
        assert_eq!(defaults.model_id, None);
        assert_eq!(defaults.mouse_speed, MouseSpeed::Normal);
        assert_eq!(defaults.reasoning_mode, ReasoningMode::Auto);
        assert_eq!(defaults.hotkey, "Ctrl+Shift+Space");
        assert_eq!(defaults.voice_id, "es_ES-davefx-medium");
        assert!(!defaults.onboarding_complete);
        assert_eq!(defaults.voice_mode, VoiceMode::PushToTalk);
        assert_eq!(defaults.vad_silence_ms, 900);
        assert!(defaults.barge_in_enabled);
        assert_eq!(defaults.echo_guard_mode, EchoGuardMode::Standard);

        let updated = AppSettings {
            language: Language::En,
            mode: CompanionMode::Auto,
            model_id: Some("kimi-k3.1-pro".into()),
            mouse_speed: MouseSpeed::Fast,
            reasoning_mode: ReasoningMode::None,
            hotkey: "Ctrl+Alt+Space".into(),
            voice_id: "en_US-lessac-medium".into(),
            onboarding_complete: true,
            voice_mode: VoiceMode::HandsFree,
            vad_silence_ms: 900,
            barge_in_enabled: false,
            echo_guard_mode: EchoGuardMode::SpeakerSafe,
            wake_word_enabled: true,
            wake_word_window_secs: 30,
            avatar: AvatarSettings {
                enabled: true,
                mode: AvatarMode::Image,
                size_px: 260,
                position_x: Some(1200),
                position_y: Some(680),
                always_on_top: false,
                locked: true,
                bounce_enabled: false,
                talk_threshold: 0.12,
                vrm_spring_bones: true,
                vrm_sit_mode: true,
                vrm_rotation_deg: 35.0,
                image_slots: AvatarImageSlots {
                    idle: Some("idle.png".into()),
                    talking: Some("talking.png".into()),
                    blink: None,
                    thinking: None,
                },
                vrm_file: Some("vrm.vrm".into()),
            },
        };
        store.save(&updated).unwrap();
        assert_eq!(store.load(), updated);
    }

    #[test]
    fn corrupted_settings_file_falls_back_to_defaults() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("settings.json");
        std::fs::write(&path, "{ invalid json").unwrap();
        let store = SettingsStore::new(path);
        assert_eq!(store.load(), AppSettings::default());
    }

    #[test]
    fn save_creates_parent_dirs_and_leaves_no_tmp_file() {
        let dir = tempdir().unwrap();
        let nested = dir.path().join("nested").join("dir").join("settings.json");
        let store = SettingsStore::new(nested.clone());
        let settings = AppSettings::default();
        store.save(&settings).unwrap();

        assert!(nested.exists());
        assert!(!nested.with_extension("json.tmp").exists());
        assert_eq!(store.load(), settings);
    }

    #[test]
    fn partial_settings_json_fills_missing_fields_with_defaults() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("settings.json");
        std::fs::write(&path, r#"{"language":"en","onboardingComplete":true}"#).unwrap();
        let store = SettingsStore::new(path);
        let loaded = store.load();
        assert_eq!(loaded.language, Language::En);
        assert!(loaded.onboarding_complete);
        assert_eq!(loaded.mode, CompanionMode::Guide);
        assert_eq!(loaded.hotkey, "Ctrl+Shift+Space");
        assert_eq!(loaded.voice_id, "es_ES-davefx-medium");
    }
}
