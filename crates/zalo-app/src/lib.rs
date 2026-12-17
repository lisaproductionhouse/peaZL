//! `zalo-app` — tầng nghiệp vụ trung tâm tách biệt hoàn toàn khỏi giao diện đồ hoạ.
//!
//! Quản lý phiên đăng nhập, kho SQLCipher cục bộ, WebSocket realtime và đồng bộ lịch sử.

pub mod chat;
pub mod core;
pub mod db;
pub mod live;
pub mod media;
pub mod rich;
pub mod rtf;
pub mod session;
pub mod stickers;
pub mod sync;
pub mod vault;

pub use core::{default_data_dir, data_dir_from, AppCore, EventTx};

/// Thông báo chung cho các module chưa port ở G0.
pub const NOT_SUPPORTED_G0: &str = "chưa hỗ trợ G0";

#[allow(dead_code)]
pub(crate) fn not_supported() -> String {
    NOT_SUPPORTED_G0.to_string()
}
