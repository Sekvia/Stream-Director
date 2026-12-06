//! Anam session tokens. The API key stays in this app; the overlay page only gets a short-lived token.

use crate::config::Settings;
use anyhow::{anyhow, Context};
use serde_json::{json, Value};

const API: &str = "https://api.anam.ai/v1";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Look {
    Bubble,
    Cutout,
    Raw,
}

impl Look {
    pub fn parse(s: &str) -> Self {
        match s {
            "cutout" => Look::Cutout,
            "raw" => Look::Raw,
            _ => Look::Bubble,
        }
    }
}

/// Builds the session config: the saved persona's face and voice, but with Anam's own LLM switched off
/// (`CUSTOMER_CLIENT_V1`) so the host only says what Stream Director tells it to.
pub fn session_body(s: &Settings, persona: &Value, look: Look) -> anyhow::Result<Value> {
    let persona_avatar = persona["avatar"]["id"]
        .as_str()
        .or_else(|| persona["avatarId"].as_str());
    let avatar_id = match look {
        Look::Cutout if !s.cutout_avatar_id.trim().is_empty() => Some(s.cutout_avatar_id.trim()),
        _ => persona_avatar,
    }
    .ok_or_else(|| anyhow!("the persona has no avatar"))?;
    let voice_id = if s.anam_voice_id.trim().is_empty() {
        persona["voice"]["id"]
            .as_str()
            .or_else(|| persona["voiceId"].as_str())
    } else {
        Some(s.anam_voice_id.trim())
    }
    .ok_or_else(|| anyhow!("the persona has no voice"))?;

    let mut cfg = json!({
        "name": persona["name"].as_str().unwrap_or("Stream host"),
        "avatarId": avatar_id,
        "voiceId": voice_id,
        "llmId": "CUSTOMER_CLIENT_V1",
        "systemPrompt": "You are a live stream co-host. Your lines are provided by the client.",
        "skipGreeting": true,
        // Nobody talks to the host unless co-host mode is on, so never end the session for silence.
        "voiceDetectionOptions": { "silenceBeforeSessionEndSeconds": 0 },
    });
    if let Some(model) = persona["avatarModel"].as_str() {
        cfg["avatarModel"] = json!(model);
    }
    if s.max_session_seconds > 0 {
        cfg["maxSessionLengthSeconds"] = json!(s.max_session_seconds);
    }
    if s.mic_mode && !s.language.trim().is_empty() {
        cfg["languageCode"] = json!(s.language.trim());
    }
    if persona["dynamicDirectorNotes"].as_bool() == Some(true) && s.emotion_cues {
        cfg["dynamicDirectorNotes"] = json!(true);
    }
    Ok(json!({ "personaConfig": cfg, "clientLabel": "stream-director" }))
}

pub async fn fetch_persona(
    http: &reqwest::Client,
    api_key: &str,
    persona_id: &str,
) -> anyhow::Result<Value> {
    let resp = http
        .get(format!("{API}/personas/{}", persona_id.trim()))
        .bearer_auth(api_key)
        .send()
        .await
        .context("could not reach Anam")?;
    let status = resp.status();
    let v: Value = resp.json().await.unwrap_or(Value::Null);
    if !status.is_success() {
        return Err(anyhow!(
            "Anam persona lookup failed ({status}): {}",
            error_text(&v)
        ));
    }
    Ok(v)
}

pub async fn session_token(
    http: &reqwest::Client,
    api_key: &str,
    s: &Settings,
    look: Look,
) -> anyhow::Result<String> {
    if s.anam_persona_id.trim().is_empty() {
        return Err(anyhow!("set your Anam persona ID in Settings"));
    }
    let persona = fetch_persona(http, api_key, &s.anam_persona_id).await?;
    let body = session_body(s, &persona, look)?;
    let resp = http
        .post(format!("{API}/auth/session-token"))
        .bearer_auth(api_key)
        .json(&body)
        .send()
        .await
        .context("could not reach Anam")?;
    let status = resp.status();
    let v: Value = resp.json().await.unwrap_or(Value::Null);
    if !status.is_success() {
        return Err(anyhow!(
            "Anam session token failed ({status}): {}",
            error_text(&v)
        ));
    }
    v["sessionToken"]
        .as_str()
        .map(str::to_string)
        .ok_or_else(|| anyhow!("Anam returned no session token"))
}

/// How many avatar sessions the plan allows at the same time.
pub async fn concurrency_limit(http: &reqwest::Client, api_key: &str) -> anyhow::Result<u32> {
    let resp = http
        .get(format!("{API}/sessions/concurrency"))
        .bearer_auth(api_key)
        .timeout(std::time::Duration::from_secs(8))
        .send()
        .await
        .context("could not reach Anam")?;
    let status = resp.status();
    let v: Value = resp.json().await.unwrap_or(Value::Null);
    if !status.is_success() {
        return Err(anyhow!(
            "Anam concurrency check failed ({status}): {}",
            error_text(&v)
        ));
    }
    v["limit"]
        .as_u64()
        .map(|l| l as u32)
        .ok_or_else(|| anyhow!("Anam returned no concurrency limit"))
}

fn error_text(v: &Value) -> String {
    v["message"]
        .as_str()
        .or_else(|| v["error"].as_str())
        .or_else(|| v["error"]["message"].as_str())
        .map(str::to_string)
        .unwrap_or_else(|| v.to_string().chars().take(200).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn persona() -> Value {
        json!({"name": "My Host", "avatar": {"id": "face"}, "voice": {"id": "carl"}, "avatarModel": null})
    }

    #[test]
    fn body_turns_off_anam_brain_and_silence_timeout() {
        let s = Settings::default();
        let b = session_body(&s, &persona(), Look::Bubble).unwrap();
        let c = &b["personaConfig"];
        assert_eq!(c["llmId"], "CUSTOMER_CLIENT_V1");
        assert_eq!(c["avatarId"], "face");
        assert_eq!(c["voiceId"], "carl");
        assert_eq!(c["skipGreeting"], true);
        assert_eq!(
            c["voiceDetectionOptions"]["silenceBeforeSessionEndSeconds"],
            0
        );
        assert!(c.get("avatarModel").is_none());
        assert!(c.get("maxSessionLengthSeconds").is_none());
    }

    #[test]
    fn overrides_for_cutout_voice_and_limits() {
        let mut s = Settings::default();
        s.cutout_avatar_id = "green".into();
        s.anam_voice_id = "my-clone".into();
        s.max_session_seconds = 170;
        s.mic_mode = true;
        s.language = "bg".into();
        let b = session_body(&s, &persona(), Look::Cutout).unwrap();
        let c = &b["personaConfig"];
        assert_eq!(c["avatarId"], "green");
        assert_eq!(c["voiceId"], "my-clone");
        assert_eq!(c["maxSessionLengthSeconds"], 170);
        assert_eq!(c["languageCode"], "bg");
        // Bubble look keeps the normal face even when a cutout avatar is set
        let b = session_body(&s, &persona(), Look::Bubble).unwrap();
        assert_eq!(b["personaConfig"]["avatarId"], "face");
    }
}
