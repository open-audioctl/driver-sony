//! OS-agnostic Sony MDR v2 wire protocol modules layered over [`open_audioctl_transport::ByteStream`].

pub mod audio;
pub mod controls;
pub mod eqebb;
pub mod firmware;
pub mod general;
pub mod ncasm;
pub mod playback;
pub mod power;
pub mod safelistening;
pub mod session;
pub mod system;
pub mod voiceguidance;
