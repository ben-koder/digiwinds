//! What DigiWinds does, independent of devices and user interfaces: the sound library and its
//! documents, takes, offline rendering, settings and the session that clients command.

pub mod compare;
pub mod demo;
pub mod devices;
pub mod document;
pub mod library;
pub mod measure;
pub mod monitor;
pub mod offline;
pub mod params;
pub mod player;
#[cfg(not(target_arch = "wasm32"))]
pub mod playing;
pub mod presets;
pub mod protocol;
pub mod routing;
pub mod session;
pub mod settings;
pub mod stage;
pub mod take;
pub mod takes;
