//! API keys, stored in the operating system's credential store
//! (Windows Credential Manager on Windows), never in the settings file.

use serde::{Deserialize, Serialize};

const SERVICE: &str = "stream-director";

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SecretKey {
    Anthropic,
    Anam,
    ObsPassword,
    YoutubeApiKey,
}

impl SecretKey {
    pub const ALL: [SecretKey; 4] = [
        SecretKey::Anthropic,
        SecretKey::Anam,
        SecretKey::ObsPassword,
        SecretKey::YoutubeApiKey,
    ];

    fn account(self) -> &'static str {
        match self {
            SecretKey::Anthropic => "anthropic_api_key",
            SecretKey::Anam => "anam_api_key",
            SecretKey::ObsPassword => "obs_websocket_password",
            SecretKey::YoutubeApiKey => "youtube_api_key",
        }
    }
}

pub fn get(key: SecretKey) -> Option<String> {
    // Development builds only: allow keys from the environment for automated tests.
    #[cfg(debug_assertions)]
    if let Ok(v) = std::env::var(format!("SD_SECRET_{}", key.account().to_uppercase())) {
        return Some(v).filter(|s| !s.trim().is_empty());
    }
    let entry = keyring::Entry::new(SERVICE, key.account()).ok()?;
    entry.get_password().ok().filter(|s| !s.trim().is_empty())
}

/// Saves the value; an empty value deletes it.
pub fn set(key: SecretKey, value: &str) -> anyhow::Result<()> {
    let entry = keyring::Entry::new(SERVICE, key.account())?;
    let value = value.trim();
    if value.is_empty() {
        match entry.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(e.into()),
        }
    } else {
        entry.set_password(value)?;
        Ok(())
    }
}

/// Which keys are saved (never the values themselves).
pub fn status() -> Vec<(SecretKey, bool)> {
    SecretKey::ALL
        .iter()
        .map(|k| (*k, get(*k).is_some()))
        .collect()
}
