//! Async access to the uRouter API. Start with [`Client`] and [`ResponseRequest`].

mod chat;
mod client;
mod resources;
mod responses;
mod stream;

pub use chat::*;
pub(crate) use client::decode;
pub use client::*;
pub use resources::*;
pub use responses::*;
pub use stream::{ChatStream, ResponseEvent, ResponseStream};
