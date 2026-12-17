//! `zalo-core` — giao thức mạng, mã hoá gói tin, đăng nhập QR, WebSocket và sync-v2 cho Zalux.

pub mod api;
pub mod context;
pub mod crypto;
pub mod error;
pub mod login;
pub mod qr;
pub mod sync;
pub mod utils;
pub mod webqr;
pub mod ws;

pub use context::{create_context, Context};
pub use error::{Result, ZaloApiError};
