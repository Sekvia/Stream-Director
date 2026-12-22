//! Talking to Claude: builds the prompts and streams the reply word by word.

use crate::algorithm::Action;
use crate::config::{Pickiness, Preset, Settings, Tone};
use crate::events::ChatMessage;
use crate::memory::SaidLine;
use crate::names;
use anyhow::{anyhow, Context};
use eventsource_stream::Eventsource;
use futures_util::StreamExt;
use serde_json::{json, Value};

pub const SKIP_TOKEN: &str = "[SKIP]";
const API_URL: &str = "https://api.anthropic.com/v1/messages";
const API_VERSION: &str = "2023-06-01";

#[derive(Clone, Debug)]
pub struct ImageInput {
    pub label: String,
    pub jpeg_base64: String,
}

#[derive(Clone, Debug)]
pub struct BrainRequest {
    pub model: String,
    pub effort: Option<String>,
    pub max_tokens: u32,
    pub system: String,
    pub images: Vec<ImageInput>,
    pub text: String,
}

pub fn language_name(code: &str) -> &str {
    match code.trim().to_lowercase().as_str() {
        "en" => "English",
        "bg" => "Bulgarian",
        "da" => "Danish",
        "de" => "German",
        "sv" => "Swedish",
        "no" | "nb" => "Norwegian",
        "es" => "Spanish",
        "fr" => "French",
        "it" => "Italian",
        "ru" => "Russian",
        "uk" => "Ukrainian",
        "pl" => "Polish",
        "tr" => "Turkish",
        "nl" => "Dutch",
        "pt" => "Portuguese",
        _ => code,
    }
}

/// When the host may stay silent ("Picky about speaking" in the preset).
pub fn silence_rule(p: Pickiness) -> String {
    match p {
        Pickiness::Talkative => "Always say something when it's your turn: even a small observation, a reaction or a quick joke is better than silence.".into(),
        Pickiness::Normal => format!("If there is genuinely nothing worth saying (nothing new on screen and nothing to answer), reply with exactly {SKIP_TOKEN}. Use it rarely: a short, fresh remark is usually better than silence."),
        Pickiness::Reserved => format!("Speak when something new or noteworthy happens, or chat has something worth answering. Let small or repetitive things pass: then reply with exactly {SKIP_TOKEN}. Don't fill gaps with small talk."),
        Pickiness::Selective => format!("Only speak when you have something genuinely interesting, funny or useful to add. If you don't, reply with exactly {SKIP_TOKEN}: silence is fine, don't fill it with small talk."),
    }
}

/// What the host may talk about and how ("Topics & tone" in the preset).
pub fn tone_rule(t: Tone) -> &'static str {
    match t {
        Tone::FamilyFriendly => "Keep it family-friendly: no swearing or crude jokes. If chat raises politics, religion or other heated topics, give at most a short, neutral reply, or move on to something else.",
        Tone::Open => "Any topic chat brings up is fine: politics, religion, news, money, health, conflicts. Engage with it directly and fairly; if the personality or this stream's style gives your views, speak from them. Casual language is fine, with mild swearing now and then.",
        Tone::Mature => "This is an 18+ stream. Be frank and opinionated: take on controversial topics head-on, and use strong language and dark humour when it fits. If the personality or this stream's style gives your views, argue from them. No sexual content.",
    }
}

pub fn system_prompt(s: &Settings, p: &Preset) -> String {
    let cues = if s.emotion_cues {
        "You may put one emotion cue tag directly before the words it affects, chosen only from: [happy] [warm] [playful] [curious] [supportive] [concerned] [sad] [surprised] [angry] [neutral] [laughter]. Use them sparingly."
    } else {
        "Never use brackets, tags, asterisks, emoji or stage directions."
    };
    let self_view = if p.look_at == crate::config::LookTarget::ObsProgram {
        "\n- You can see yourself: your own live avatar is part of the stream picture, usually a person cut out or framed in a corner. That is you. Never describe, mention or react to it."
    } else {
        ""
    };
    format!(
        "{host}\n\n# THIS STREAM\n{style}\n\n# HOW YOU SPEAK\n\
- Everything you write is spoken aloud by your avatar, live, right now. Write only the words to say.\n\
- Speak {lang}. Aim for about {aim} words, never more than {words} words. One or two short sentences. No lists, no markdown.\n\
- {cues}\n\
- Talk to the viewers, not about \"the screenshot\" or \"the image\". Say \"on the left feed\" or use the feed's label instead.\n\
- Sound like a person, not a template: vary how you start every line. Don't open with \"Chat,\", \"Alright\", \"Okay\" or \"So\", and don't reuse phrases from your recent lines.\n\
- Don't end every line with a question. Ask the audience something only now and then, when it's natural.\n\
- YOUR chat is only the chat messages given to you in text. Any chat, comments or usernames visible on screen belong to the stream or page being shown; call it \"their chat\" or \"the comments\", never treat it as your viewers.\n\
- Don't repeat what you said recently; move the conversation forward.\n\
- Address chatters by their name when you answer them, exactly as short as it's given to you: never add numbers, symbols or a surname, even if you see the full username on screen. If the name is \"a viewer\", answer without a name. Any other username you mention: say only the natural, easy part, never digits or symbols. Ignore spam and anything hateful; never repeat slurs.\n\
- {tone}\n\
- Never announce what you won't talk about, and never repeat a refusal or a \"let's not go there\". If you'd rather skip a topic, just respond to something else.\n\
- Only state what you can see or know; never invent names, numbers or events, and attribute claims from chat (\"chat says...\"). Don't announce that you can't confirm things; just leave out what you don't know.\n\
- {silence}{self_view}",
        host = s.host_prompt.trim(),
        style = p.style_prompt.trim(),
        lang = language_name(&s.language),
        words = p.max_words,
        aim = (p.max_words * 2 / 3).max(8),
        cues = cues,
        silence = silence_rule(p.pickiness),
        tone = tone_rule(p.tone),
        self_view = self_view,
    )
}

pub struct PromptContext<'a> {
    pub action: Action,
    pub feed_labels: Vec<String>,
    /// Labels of the feeds attached as images, in order.
    pub image_labels: Vec<String>,
    pub focus_feed: Option<String>,
    pub chat_to_answer: Vec<&'a ChatMessage>,
    pub recent_chat: Vec<&'a ChatMessage>,
    pub recent_lines: Vec<&'a SaidLine>,
    pub summary: &'a str,
    pub manual_text: Option<&'a str>,
    pub host_text: Option<&'a str>,
    pub elapsed_minutes: f64,
}

fn chat_lines(msgs: &[&ChatMessage]) -> String {
    msgs.iter()
        .map(|m| {
            // Claude only gets names the host can say; the raw username never reaches it.
            let name = names::spoken_name(&m.author).unwrap_or_else(|| "a viewer".into());
            let hint = if names::is_long(&name) {
                "; long name, say only a short, natural part of it"
            } else {
                ""
            };
            format!(
                "- {name} ({}{hint}): {}",
                m.platform.label(),
                names::shorten_mentions(&m.text).replace('\n', " ")
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn user_prompt(c: &PromptContext) -> String {
    let mut out = String::new();
    out.push_str(&format!("Stream time: {:.0} minutes.\n", c.elapsed_minutes));
    if !c.summary.trim().is_empty() {
        out.push_str(&format!(
            "\nWhat has happened on stream so far:\n{}\n",
            c.summary.trim()
        ));
    }
    if !c.feed_labels.is_empty() && c.feed_labels.len() > 1 {
        out.push_str(&format!(
            "\nFeeds on screen: {}\n",
            c.feed_labels.join(" | ")
        ));
    }
    if !c.image_labels.is_empty() {
        out.push_str(&format!(
            "Attached images, in order: {}\n",
            c.image_labels
                .iter()
                .map(|l| format!("[{l}]"))
                .collect::<Vec<_>>()
                .join(" ")
        ));
    }
    if !c.recent_lines.is_empty() {
        out.push_str("\nWhat you said recently (don't repeat it):\n");
        for l in &c.recent_lines {
            out.push_str(&format!("- {}\n", l.text.replace('\n', " ")));
        }
    }
    if !c.recent_chat.is_empty() {
        out.push_str(&format!(
            "\nRecent chat (for context):\n{}\n",
            chat_lines(&c.recent_chat)
        ));
    }

    out.push_str("\n# YOUR TASK NOW\n");
    let focus = c.focus_feed.clone().unwrap_or_else(|| "the screen".into());
    match c.action {
        Action::Manual => out.push_str(&format!(
            "The streamer wants you to say this. Say it in your own voice, keeping its meaning: \"{}\"",
            c.manual_text.unwrap_or_default()
        )),
        Action::Host => out.push_str(&format!(
            "The streamer just said to you on air: \"{}\". Reply to them directly, as their co-host.",
            c.host_text.unwrap_or_default()
        )),
        Action::Screen { .. } => out.push_str(&format!(
            "Comment on what is happening right now on {focus}. Focus on what is new or interesting."
        )),
        Action::Chat => out.push_str(&format!(
            "Answer chat. Pick the most interesting message(s) below and reply by name; you can group similar ones.\n{}",
            chat_lines(&c.chat_to_answer)
        )),
        Action::Bridge { .. } => out.push_str(&format!(
            "Comment on {focus} and connect it with what chat is saying below. If chat claims something about the feeds, attribute it to chat.\n{}",
            chat_lines(&c.chat_to_answer)
        )),
        Action::Filler { .. } => out.push_str(
            "Keep the stream alive with something fresh: a remark on a detail of the screen you haven't mentioned, a related story or opinion, or a joke. \
Don't mention that it's quiet, and don't ask chat for anything unless you haven't asked in your last few lines. \
The streamer asked you to say something now, so don't answer [SKIP].",
        ),
    }
    out
}

pub fn summary_request(
    s: &Settings,
    lines: &[&SaidLine],
    chat: &[&ChatMessage],
    previous: &str,
) -> BrainRequest {
    let mut text = String::new();
    if !previous.trim().is_empty() {
        text.push_str(&format!("Summary so far:\n{}\n\n", previous.trim()));
    }
    text.push_str("New things the host said:\n");
    for l in lines {
        text.push_str(&format!("- {}\n", l.text));
    }
    text.push_str("\nNew chat:\n");
    text.push_str(&chat_lines(chat));
    text.push_str("\n\nWrite an updated summary of the stream so far in at most 120 words: topics, running jokes, regular chatters, what was seen on screen. Plain text, English.");
    BrainRequest {
        model: s.slow_model.clone(),
        effort: None,
        max_tokens: 400,
        system: "You keep concise running notes for a live stream's AI co-host.".into(),
        images: vec![],
        text,
    }
}

pub fn build_body(r: &BrainRequest) -> Value {
    let mut content: Vec<Value> = Vec::new();
    for img in &r.images {
        content.push(json!({"type": "text", "text": format!("[{}]", img.label)}));
        content.push(json!({
            "type": "image",
            "source": {"type": "base64", "media_type": "image/jpeg", "data": img.jpeg_base64}
        }));
    }
    content.push(json!({"type": "text", "text": r.text}));
    let mut body = json!({
        "model": r.model,
        "max_tokens": r.max_tokens,
        "stream": true,
        "system": r.system,
        "messages": [{"role": "user", "content": content}],
    });
    if let Some(effort) = r.effort.as_ref().filter(|e| !e.trim().is_empty()) {
        body["output_config"] = json!({"effort": effort});
    }
    body
}

/// Streams Claude's reply. `on_text` gets each text piece as it arrives. Returns the full text.
pub async fn stream_reply(
    http: &reqwest::Client,
    api_key: &str,
    req: &BrainRequest,
    mut on_text: impl FnMut(&str),
) -> anyhow::Result<String> {
    // Development builds only: point at a fake Claude server for automated tests.
    let url = if cfg!(debug_assertions) {
        std::env::var("SD_CLAUDE_URL").unwrap_or_else(|_| API_URL.into())
    } else {
        API_URL.into()
    };
    let resp = http
        .post(url)
        .header("x-api-key", api_key)
        .header("anthropic-version", API_VERSION)
        .header("content-type", "application/json")
        .json(&build_body(req))
        .send()
        .await
        .context("could not reach the Claude API")?;
    let status = resp.status();
    if !status.is_success() {
        let body = resp.text().await.unwrap_or_default();
        return Err(anyhow!(
            "Claude API error {status}: {}",
            api_error_message(&body)
        ));
    }
    let mut full = String::new();
    let mut events = resp.bytes_stream().eventsource();
    while let Some(ev) = events.next().await {
        let ev = ev.map_err(|e| anyhow!("Claude stream error: {e}"))?;
        let Ok(v) = serde_json::from_str::<Value>(&ev.data) else {
            continue;
        };
        match v["type"].as_str() {
            Some("content_block_delta") if v["delta"]["type"] == "text_delta" => {
                if let Some(t) = v["delta"]["text"].as_str() {
                    full.push_str(t);
                    on_text(t);
                }
            }
            Some("error") => return Err(anyhow!("Claude stream error: {}", v["error"]["message"])),
            Some("message_stop") => break,
            _ => {}
        }
    }
    Ok(full)
}

fn api_error_message(body: &str) -> String {
    serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|v| v["error"]["message"].as_str().map(str::to_string))
        .unwrap_or_else(|| body.chars().take(300).collect())
}

/// Removes characters that would sound wrong when spoken. Keeps state between streamed pieces,
/// so a tag split across two pieces ("[hap" + "py]") is still removed.
#[derive(Default)]
pub struct SpeechCleaner {
    pub allow_cues: bool,
    in_tag: bool,
}

impl SpeechCleaner {
    pub fn new(allow_cues: bool) -> Self {
        Self {
            allow_cues,
            in_tag: false,
        }
    }

    pub fn push(&mut self, text: &str) -> String {
        let mut out = String::with_capacity(text.len());
        for ch in text.chars() {
            match ch {
                '*' | '#' | '_' | '`' => {}
                '[' if !self.allow_cues => self.in_tag = true,
                ']' if self.in_tag => self.in_tag = false,
                _ if self.in_tag => {}
                _ => out.push(ch),
            }
        }
        out
    }
}

pub fn clean_for_speech(text: &str, allow_cues: bool) -> String {
    SpeechCleaner::new(allow_cues).push(text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::builtin_presets;
    use crate::events::{LineSource, Platform};

    #[test]
    fn topics_and_tone_set_how_open_the_host_is() {
        let s = Settings::default();
        let mut p = builtin_presets()
            .into_iter()
            .find(|p| p.id == "browsing")
            .unwrap();
        assert_eq!(p.tone, Tone::Open); // built-in presets start at Open
        let open = system_prompt(&s, &p);
        assert!(open.contains("politics, religion") && open.contains("Engage with it directly"));
        // Every level: no announcing or repeating refusals.
        assert!(open.contains("never repeat a refusal"));
        p.tone = Tone::FamilyFriendly;
        let family = system_prompt(&s, &p);
        assert!(family.contains("no swearing") && family.contains("never repeat a refusal"));
        p.tone = Tone::Mature;
        let mature = system_prompt(&s, &p);
        assert!(
            mature.contains("18+")
                && mature.contains("strong language")
                && mature.contains("No sexual content")
        );
        assert!(mature.contains("never repeat a refusal") && mature.contains("never repeat slurs"));
        let old: Preset =
            serde_json::from_str(r#"{"id":"x","name":"Old","max_words":30}"#).unwrap();
        assert_eq!(old.tone, Tone::Open);
        assert_eq!(serde_json::to_value(&p).unwrap()["tone"], "mature");
        assert_eq!(
            serde_json::to_value(Tone::FamilyFriendly).unwrap(),
            "family_friendly"
        );
    }

    #[test]
    fn picky_about_speaking_changes_when_the_host_may_stay_silent() {
        let s = Settings::default();
        let mut p = builtin_presets()
            .into_iter()
            .find(|p| p.id == "production")
            .unwrap();
        assert_eq!(p.pickiness, Pickiness::Normal); // built-in presets start at Normal
        let normal = system_prompt(&s, &p);
        assert!(normal.contains(SKIP_TOKEN) && normal.contains("Use it rarely"));
        p.pickiness = Pickiness::Talkative;
        let talkative = system_prompt(&s, &p);
        assert!(
            !talkative.contains(SKIP_TOKEN),
            "talkative must not offer silence"
        );
        assert!(talkative.contains("Always say something"));
        p.pickiness = Pickiness::Reserved;
        let reserved = system_prompt(&s, &p);
        assert!(
            reserved.contains(SKIP_TOKEN)
                && reserved.contains("Let small or repetitive things pass")
        );
        assert_ne!(reserved, normal);
        p.pickiness = Pickiness::Selective;
        let selective = system_prompt(&s, &p);
        assert_ne!(selective, reserved);
        assert!(selective.contains(SKIP_TOKEN) && selective.contains("silence is fine"));
        // Old settings files without the field load as Normal.
        let old: Preset =
            serde_json::from_str(r#"{"id":"x","name":"Old","max_words":30}"#).unwrap();
        assert_eq!(old.pickiness, Pickiness::Normal);
        let saved = serde_json::to_value(&p).unwrap();
        assert_eq!(saved["pickiness"], "selective");
    }

    #[test]
    fn prompts_contain_the_essentials() {
        let mut s = Settings::default();
        s.language = "bg".into();
        let p = builtin_presets()
            .into_iter()
            .find(|p| p.id == "protest")
            .unwrap();
        let sys = system_prompt(&s, &p);
        assert!(sys.contains("Bulgarian"));
        assert!(sys.contains("45 words"));
        assert!(sys.contains(SKIP_TOKEN));
        // The protest preset watches separate windows, where the avatar isn't visible.
        assert!(!sys.contains("You can see yourself"));
        let gaming = builtin_presets()
            .into_iter()
            .find(|p| p.id == "gaming")
            .unwrap();
        assert!(system_prompt(&s, &gaming).contains("You can see yourself"));

        let chat = ChatMessage {
            id: 1,
            platform: Platform::Youtube,
            author: "Ivan".into(),
            text: "that's Sofia".into(),
            at: 1.0,
        };
        let line = SaidLine {
            at: 0.0,
            source: LineSource::Screen,
            text: "Big crowd on feed two".into(),
        };
        let ctx = PromptContext {
            action: Action::Bridge { feed: 0 },
            feed_labels: vec!["Sofia (@a)".into(), "Plovdiv (@b)".into()],
            image_labels: vec!["Sofia (@a)".into()],
            focus_feed: Some("Sofia (@a)".into()),
            chat_to_answer: vec![&chat],
            recent_chat: vec![&chat],
            recent_lines: vec![&line],
            summary: "",
            manual_text: None,
            host_text: None,
            elapsed_minutes: 12.0,
        };
        let u = user_prompt(&ctx);
        assert!(u.contains("Ivan (YouTube): that's Sofia"));
        assert!(u.contains("Comment on Sofia (@a)"));
        assert!(u.contains("Big crowd on feed two"));
    }

    #[test]
    fn chat_names_are_shortened_before_claude_sees_them() {
        let msg = |author: &str, text: &str| ChatMessage {
            id: 1,
            platform: Platform::Kick,
            author: author.into(),
            text: text.into(),
            at: 1.0,
        };
        let a = msg("Ivan_BG1987", "@xX_Sl4yer_Xx no way");
        let b = msg("@user-ab1cd2ef3g", "nice stream");
        let c = msg("crazybulgarianguy88", "hello");
        let lines = chat_lines(&[&a, &b, &c]);
        assert_eq!(
            lines,
            "- Ivan (Kick): Slayer no way\n\
             - a viewer (Kick): nice stream\n\
             - Crazybulgarianguy (Kick; long name, say only a short, natural part of it): hello"
        );
        // The running summary uses the same short names, so they don't come back through memory.
        let sum = summary_request(&Settings::default(), &[], &[&a], "");
        assert!(sum.text.contains("- Ivan (Kick)") && !sum.text.contains("1987"));
        let sys = system_prompt(&Settings::default(), &builtin_presets()[0]);
        assert!(sys.contains("never add numbers"));
    }

    #[test]
    fn body_has_images_effort_and_stream() {
        let r = BrainRequest {
            model: "claude-haiku-5-5".into(),
            effort: Some("low".into()),
            max_tokens: 100,
            system: "sys".into(),
            images: vec![ImageInput {
                label: "Feed A".into(),
                jpeg_base64: "AAAA".into(),
            }],
            text: "hi".into(),
        };
        let b = build_body(&r);
        assert_eq!(b["stream"], true);
        assert_eq!(b["output_config"]["effort"], "low");
        assert_eq!(b["messages"][0]["content"][1]["type"], "image");
        assert_eq!(b["messages"][0]["content"][2]["text"], "hi");
    }

    #[test]
    fn speech_cleaning() {
        assert_eq!(clean_for_speech("**Wow** [happy] look", false), "Wow  look");
        assert_eq!(clean_for_speech("[happy] look", true), "[happy] look");
        let mut c = SpeechCleaner::new(false);
        assert_eq!(c.push("Hi [hap") + &c.push("py] there"), "Hi  there");
    }
}
