//! Đồng bộ lịch sử từ điện thoại (Sync v2): kiểm tra / bắt đầu / bắt đầu đầy đủ / huỷ.
//!
//! Trước đây các hàm này nằm chung với hành động cuộc gọi trong `call_actions.rs`; tách riêng
//! để việc gỡ tính năng gọi không làm mất luồng đồng bộ. Nội dung hàm giữ nguyên.

use gpui::{App, AsyncApp, Entity};

use crate::api;
use crate::app::events::sync_summary;
use crate::app::{spawn_bg, AppStore, SyncProgress};
use crate::i18n::t;

pub fn sync_check(store: Entity<AppStore>, cx: &mut App) {
    let sess_opt = store.update(cx, |s, cx| {
        if !s.logged_in {
            return None;
        }
        let lang = s.lang();
        s.sync_msg = t(lang, "Đang kiểm tra…", "Checking…").to_string();
        cx.notify();
        Some(s.session_gen)
    });
    let Some(sess_gen) = sess_opt else {
        return;
    };
    cx.spawn(async move |cx: &mut AsyncApp| {
        let res = spawn_bg(async move { api::sync_status().await }).await;
        store.update(cx, |s, cx| {
            if !s.logged_in || s.session_gen != sess_gen {
                return;
            }
            match res {
                Ok(Ok(v)) => {
                    s.sync_progress = SyncProgress::from_value(&v);
                    s.sync_msg = sync_summary(&v);
                }
                Ok(Err(e)) => s.sync_msg = e,
                Err(e) => s.sync_msg = e.to_string(),
            }
            cx.notify();
        });
    })
    .detach();
}

pub fn sync_start_now(store: Entity<AppStore>, cx: &mut App) {
    sync_start_mode(store, false, cx);
}

pub fn sync_start_full_now(store: Entity<AppStore>, cx: &mut App) {
    sync_start_mode(store, true, cx);
}

fn sync_start_mode(store: Entity<AppStore>, full: bool, cx: &mut App) {
    let sess_opt = store.update(cx, |s, cx| {
        if !s.logged_in {
            return None;
        }
        let lang = s.lang();
        s.sync_msg = t(
            lang,
            "Đang gửi yêu cầu đồng bộ tới điện thoại…",
            "Sending sync request to your phone…",
        )
        .to_string();
        s.sync_progress = SyncProgress {
            running: true,
            phase: "conversation".into(),
            status: t(
                lang,
                "Đang gửi yêu cầu tới điện thoại…",
                "Sending request to your phone…",
            )
            .to_string(),
            percent: 8,
            ..Default::default()
        };
        cx.notify();
        Some(s.session_gen)
    });
    let Some(sess_gen) = sess_opt else {
        return;
    };
    cx.spawn(async move |cx: &mut AsyncApp| {
        let res = spawn_bg(async move {
            if full {
                api::sync_start_full().await
            } else {
                api::sync_start().await
            }
        })
        .await;
        store.update(cx, |s, cx| {
            if !s.logged_in || s.session_gen != sess_gen {
                return;
            }
            match res {
                Ok(Ok(v)) => {
                    s.sync_progress = SyncProgress::from_value(&v);
                    s.sync_msg = sync_summary(&v);
                }
                Ok(Err(e)) => {
                    s.sync_msg = e.clone();
                    s.sync_progress = SyncProgress {
                        running: false,
                        done: true,
                        error: Some(e),
                        ..Default::default()
                    };
                }
                Err(e) => {
                    let msg = e.to_string();
                    s.sync_msg = msg.clone();
                    s.sync_progress = SyncProgress {
                        running: false,
                        done: true,
                        error: Some(msg),
                        ..Default::default()
                    };
                }
            }
            cx.notify();
        });
    })
    .detach();
}

pub fn sync_cancel_now(store: Entity<AppStore>, cx: &mut App) {
    let sess_opt = store.update(cx, |s, cx| {
        if !s.logged_in {
            return None;
        }
        let lang = s.lang();
        s.sync_msg = t(lang, "Đang huỷ…", "Cancelling…").to_string();
        cx.notify();
        Some(s.session_gen)
    });
    let Some(sess_gen) = sess_opt else {
        return;
    };
    cx.spawn(async move |cx: &mut AsyncApp| {
        let res = spawn_bg(async move { api::sync_cancel().await }).await;
        store.update(cx, |s, cx| {
            if !s.logged_in || s.session_gen != sess_gen {
                return;
            }
            match res {
                Ok(Ok(v)) => {
                    s.sync_msg = format!("{v}");
                    s.sync_progress.running = false;
                }
                Ok(Err(e)) => s.sync_msg = e,
                Err(e) => s.sync_msg = e.to_string(),
            }
            cx.notify();
        });
    })
    .detach();
}
