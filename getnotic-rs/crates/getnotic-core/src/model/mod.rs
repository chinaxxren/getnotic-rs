//! Serializable records of the library. Field names follow the macOS JSON so
//! files round-trip between both apps.

pub mod activity;
pub mod chat;
pub mod digest;
pub mod meeting;
pub mod outcomes;
pub mod transcript;

pub use activity::*;
pub use chat::*;
pub use digest::*;
pub use meeting::*;
pub use outcomes::*;
pub use transcript::*;
