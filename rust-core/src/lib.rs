pub mod engines;
pub mod asr_context;
#[cfg(feature="native-http")]
pub mod ollama;
#[cfg(feature="catalogue")]
pub mod denoise;
#[cfg(all(feature="catalogue",feature="profiles"))]
pub mod cloud;
#[cfg(all(feature="catalogue",feature="profiles"))]
pub mod chatgpt_plan;
#[cfg(all(feature = "native-http", feature = "profiles"))]
pub mod qwen_provider;
#[cfg(all(feature = "catalogue", feature = "profiles"))]
pub mod qwen_install;
#[cfg(all(feature = "catalogue", feature = "profiles"))]
pub mod voice_clone;
pub mod routing;
mod conversation;
pub use conversation::ConversationCheckpoint;
mod talk;
mod wave;

pub use talk::{ChatMessage, SpeechLoopGuard, TalkCoordinator, TalkError, TalkReply, TalkRuntime, TalkStage};
pub use wave::{validate_wave, WaveFormat};

#[cfg(feature="profiles")]
pub mod profiles;
#[cfg(feature="catalogue")]
pub mod catalogue;

pub mod discord;

#[cfg(feature="archive")]
pub mod transcript_archive;

#[cfg(feature = "archive")]
pub mod character_memory;

#[cfg(feature = "archive")]
pub mod person_memory;

#[cfg(feature = "profiles")]
pub mod native_tts;

#[cfg(feature = "catalogue")]
pub mod pocket_tts;

pub mod voice_reply;

pub mod call_intent;

/// Lifetime management for application-owned local workers.
pub mod owned_worker;

mod call_continuity;
