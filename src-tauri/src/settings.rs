use std::fs;

use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::paths::{write_atomic, Paths};

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(default, rename_all = "camelCase")]
pub struct Settings {
    /// Engine build in use, e.g. "llama-vulkan".
    pub engine: Option<String>,
    /// Chat model: used for ordinary chats (catalog id).
    pub model: Option<String>,
    /// Model roles: the model for coding chats (None = the chat model).
    pub coding_model: Option<String>,
    /// Model roles: the model for chats with images (None = the chat model, if it can see images).
    pub vision_model: Option<String>,
    /// Image engine build in use (stable-diffusion.cpp), e.g. "sd-vulkan".
    pub image_engine: Option<String>,
    /// Model roles: the model for creating images (images.rs catalog id).
    pub image_model: Option<String>,
    /// Model roles: the model for editing images (None = the image model, if it can edit).
    pub edit_model: Option<String>,
    /// Context window in tokens (how much of the conversation the model can see). 0 = Auto:
    /// the largest size that fits this PC comfortably (see context.rs).
    pub ctx_size: u32,
    /// Start the engine automatically when the app opens (if everything is installed).
    pub auto_start: bool,
    /// Let the model search the web and read pages. Off by default for privacy.
    pub web_search: bool,
    /// This install was carried over from the app's earlier name (Lychnos): Settings then offers the way back.
    pub from_lychnos: bool,
    /// "duckduckgo" (no account), "brave" (API key) or "searxng" (own server).
    pub search_provider: String,
    pub brave_api_key: String,
    pub searxng_url: String,
    /// Check GitHub for a new version when the app starts. Off by default: the app only goes
    /// online when the user asks it to.
    pub check_updates: bool,
    /// "gray" (the default), "dark" or "light".
    pub theme: String,
    /// Dictation: the speech model in use, and the language spoken ("auto" or a code such as "pt").
    pub speech_model: Option<String>,
    pub speech_language: String,
    /// The user agreed that engines may run without the Windows sandbox on this PC, where they
    /// can't run inside it (asked once, with what it means; taken back in Setup).
    pub run_without_sandbox: bool,
    /// Coding chats: how long a command the user approved may run before it is ended, in minutes (1 to 60).
    pub command_minutes: u32,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            engine: None,
            model: None,
            coding_model: None,
            vision_model: None,
            image_engine: None,
            image_model: None,
            edit_model: None,
            ctx_size: 0,
            auto_start: true,
            web_search: false,
            from_lychnos: false,
            search_provider: "duckduckgo".into(),
            brave_api_key: String::new(),
            searxng_url: String::new(),
            check_updates: false,
            theme: "gray".into(),
            speech_model: None,
            speech_language: "auto".into(),
            run_without_sandbox: false,
            command_minutes: 5,
        }
    }
}

impl Settings {
    pub fn load(paths: &Paths) -> Settings {
        let Ok(text) = fs::read_to_string(paths.settings_file()) else { return Settings::default() };
        serde_json::from_str(&text).unwrap_or_else(|_| {
            // Not readable as settings (edited by hand, or damaged): a copy is kept before the
            // defaults are written over it.
            let _ = fs::write(paths.settings_file().with_extension("json.bad"), &text);
            Settings::default()
        })
    }

    pub fn save(&self, paths: &Paths) -> Result<()> {
        write_atomic(
            &paths.settings_file(),
            serde_json::to_string_pretty(self)?.as_bytes(),
        )
    }
}
