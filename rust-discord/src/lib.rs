//! Optional Discord text gateway for a self-hosted application account.
#[cfg(feature = "gateway")]
pub mod gateway;

#[cfg(feature = "voice")]
pub mod voice;

#[cfg(feature = "voice")]
pub mod turn_bridge;

#[cfg(feature = "gateway")]
pub mod memory;

#[cfg(feature = "gateway")]
pub mod invite;

#[cfg(feature = "voice")]
mod social;

#[cfg(feature = "voice")]
mod voice_consent;

#[cfg(feature = "voice")]
pub(crate) mod voice_actions;
