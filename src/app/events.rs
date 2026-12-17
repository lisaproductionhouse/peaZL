//! Bơm sự kiện realtime (Tokio -> GPUI `Entity<AppStore>`), khôi phục phiên đăng nhập,
//! điều phối sự kiện QR, tin nhắn, đồng bộ, và sự kiện desktop shell.

use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use gpui::{App, AsyncApp, Entity};
use serde_json::Value;

use crate::api;
use crate::app::chat_actions::{
    self, dedupe_messages, load_chat_async, load_me, load_threads_async,
    merge_duplicate_message, now_ms, reload_chat_async, select_thread,
    sync_thread_preview_in_store, trim_messages_vec_to_window,
};
use crate::app::media_actions::load_emoji;
use crate::app::store::AppStore;
use crate::app::types::{AppEvent, SyncProgress};
use crate::app::{clear_all_app_caches, spawn_bg};
use crate::{i18n, reaction, system};

fn json_id(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::Bool(b)) => b.to_string(),
        _ => String::new(),
    }
}

fn last_sync_reload_slot() -> &'static Mutex<(Option<u64>, Instant)> {
    static LAST_SYNC_RELOAD: OnceLock<Mutex<(Option<u64>, Instant)>> = OnceLock::new();
    LAST_SYNC_RELOAD
        .get_or_init(|| Mutex::new((None, Instant::now() - Duration::from_secs(20))))
}

fn reset_last_sync_reload() {
    if let Ok(mut g) = last_sync_reload_slot().lock() {
        *g = (None, Instant::now());
    }
}

/// Debounce 3 giây theo `group_id` cho việc gọi `api::group_info` khi có tin nhắn hệ thống
/// trong nhóm đang mở, tránh gửi nhiều request liên tiếp ở nhóm đông người.
fn should_refresh_group_info_on_sys_msg(gid: &str) -> bool {
    static LAST_GROUP_INFO_SYS_REFRESH: OnceLock<Mutex<HashMap<String, Instant>>> = OnceLock::new();
    let map = LAST_GROUP_INFO_SYS_REFRESH.get_or_init(|| Mutex::new(HashMap::new()));
    let Ok(mut g) = map.lock() else {
        return true;
    };
    let now = Instant::now();
    if g.get(gid)
        .is_some_and(|prev| now.saturating_duration_since(*prev) < Duration::from_secs(3))
    {
        return false;
    }
    if g.len() > 256 {
        g.retain(|_, ts| now.saturating_duration_since(*ts) < Duration::from_secs(10));
    }
    g.insert(gid.to_string(), now);
    true
}

fn clear_all_static_ui_caches() {
    crate::ui::link_preview::clear_link_cache();
    crate::ui::rich::clear_rich_caches();
    crate::ui::info::clear_person_cache();
    crate::ui::bubbles::clear_bubble_static_caches();
    reset_last_sync_reload();
    clear_all_app_caches();
}

pub fn sync_summary(v: &Value) -> String {
    let status = v.get("status").and_then(|x| x.as_str()).unwrap_or("");
    let running = v.get("running").and_then(|x| x.as_bool()).unwrap_or(false);
    let msgs = v.get("messages").and_then(|x| x.as_u64()).unwrap_or(0);
    if status.is_empty() {
        return if running {
            i18n::tr("Đang đồng bộ…", "Syncing…").into()
        } else {
            i18n::tr("Chưa đồng bộ", "Not synced").into()
        };
    }
    let mut out = status.to_string();
    if msgs > 0 && !out.contains(&msgs.to_string()) {
        out.push_str(&format!(" · {msgs} {}", i18n::tr("tin", "messages")));
    }
    out
}

// ---------------------------------------------------------------------------
// Khởi động phiên & Event Pump
// ---------------------------------------------------------------------------

/// Khởi động bơm sự kiện realtime từ `api::take_events()` vào GPUI UI loop.
pub fn start_event_pump(store: Entity<AppStore>, cx: &mut App) {
    let Some(mut rx) = api::take_events() else {
        return;
    };
    // Cầu nối qua tokio::sync::mpsc::unbounded_channel (executor-agnostic) để
    // nhận sự kiện từ backend Tokio và xử lý trên luồng UI GPUI.
    let (bridge_tx, mut bridge_rx) = tokio::sync::mpsc::unbounded_channel::<(String, Value)>();
    spawn_bg(async move {
        while let Some(item) = rx.recv().await {
            if bridge_tx.send(item).is_err() {
                break;
            }
        }
    });

    cx.spawn(async move |cx: &mut AsyncApp| {
        while let Some((ev, payload)) = bridge_rx.recv().await {
            if ev == "system-event"
                && payload.get("action").and_then(|x| x.as_str()) == Some("quit")
            {
                system::mark_quitting();
                cx.update(|cx| {
                    store.update(cx, |_, cx| {
                        cx.emit(AppEvent::QuitApp);
                    });
                });
                break;
            }
            cx.update(|cx| {
                handle_event(&store, &ev, payload, cx);
            });
        }
    })
    .detach();
}

/// Khởi động vòng làm mới hội thoại định kỳ 45s khi đã đăng nhập.
pub fn start_periodic_refresh(store: Entity<AppStore>, cx: &mut App) {
    cx.spawn(async move |cx: &mut AsyncApp| loop {
        cx.background_executor()
            .timer(Duration::from_secs(45))
            .await;
        let logged_in = cx.update(|cx| store.read(cx).logged_in);
        if logged_in {
            load_threads_async(store.clone(), cx).await;
        }
    })
    .detach();
}

/// Khôi phục phiên lúc mở app:
/// - Đọc góc xoay media đã lưu
/// - Gọi `api::restore()`
/// - Nếu đã đăng nhập: hydrate tức thì từ SQLite -> nạp emoji + me + load_threads nền
/// - Nếu chưa đăng nhập: tự tạo mã QR đăng nhập.
pub fn boot_session(store: Entity<AppStore>, cx: &mut App) {
    system::note_boot();
    let saved_rot = chat_actions::load_media_rot_from_disk();
    if !saved_rot.is_empty() {
        store.update(cx, |s, cx| {
            s.media_rot = saved_rot;
            cx.notify();
        });
    }

    let boot_gen = store.read(cx).session_gen;
    cx.spawn(async move |cx: &mut AsyncApp| {
        let st = spawn_bg(api::restore())
            .await
            .unwrap_or_else(|_| serde_json::json!({ "logged_in": false }));
        let logged_in = st
            .get("logged_in")
            .and_then(|x| x.as_bool())
            .unwrap_or(false);
        if logged_in {
            let uid = st
                .get("uid")
                .and_then(|x| x.as_str())
                .unwrap_or("?")
                .to_string();
            let accepted = store.update(cx, |s, cx| {
                if s.session_gen != boot_gen && s.logged_in {
                    return false;
                }
                s.session_gen = s.session_gen.max(api::current_session_gen());
                s.account = format!("uid {uid}");
                s.my_uid = uid;
                s.logged_in = true;
                cx.emit(AppEvent::LoggedInChanged(true));
                cx.notify();
                true
            });
            if !accepted {
                return;
            }
            let maint_gen = api::current_session_gen();
            // Tầng 1 tức thì (< 10ms) từ SQLite cục bộ.
            chat_actions::hydrate_threads_local_instant_async(store.clone(), cx).await;
            cx.update(|cx| {
                if store.read(cx).logged_in {
                    load_emoji(store.clone(), cx);
                    load_me(store.clone(), cx);
                    chat_actions::load_threads(store.clone(), cx);
                }
            });
            // Bảo trì lưu trữ & tối ưu DB âm thầm 1 lần sau khi UI đã khởi động xong (3s).
            spawn_bg(async move {
                tokio::time::sleep(Duration::from_secs(3)).await;
                if api::current_session_gen() == maint_gen {
                    let _ = tokio::task::spawn_blocking(api::run_background_storage_maintenance)
                        .await;
                }
            });
        } else {
            let should_qr = store.update(cx, |s, cx| {
                if s.session_gen != boot_gen && s.logged_in {
                    return false;
                }
                s.logged_in = false;
                cx.emit(AppEvent::LoggedInChanged(false));
                cx.notify();
                true
            });
            if should_qr {
                cx.update(|cx| start_qr(store.clone(), cx));
            }
        }
    })
    .detach();
}

// ---------------------------------------------------------------------------
// Đăng nhập QR / Đăng xuất / Reset phiên
// ---------------------------------------------------------------------------

pub fn start_qr(store: Entity<AppStore>, cx: &mut App) {
    let busy = store.update(cx, |s, cx| {
        if s.qr_busy {
            return true;
        }
        s.qr_busy = true;
        s.qr_err = false;
        s.qr_image = None;
        s.qr_name.clear();
        s.qr_avatar.clear();
        s.qr_msg = i18n::t(s.lang(), "Đang tạo mã QR…", "Generating QR code…").into();
        cx.notify();
        false
    });
    if busy {
        return;
    }
    cx.spawn(async move |cx: &mut AsyncApp| {
        let res = spawn_bg(api::qr_start())
            .await
            .unwrap_or_else(|e| Err(e.to_string()));
        store.update(cx, |s, cx| {
            match res {
                Ok(img) => {
                    s.qr_image = Some(img);
                    s.qr_msg = i18n::t(
                        s.lang(),
                        "Quét mã bằng Zalo trên điện thoại",
                        "Scan the QR code with Zalo on your phone",
                    )
                    .into();
                }
                Err(e) => {
                    s.qr_err = true;
                    s.qr_msg = e;
                }
            }
            s.qr_busy = false;
            cx.notify();
        });
    })
    .detach();
}

pub fn cancel_qr(store: Entity<AppStore>, cx: &mut App) {
    cx.spawn(async move |cx: &mut AsyncApp| {
        let _ = spawn_bg(api::qr_cancel()).await;
        store.update(cx, |s, cx| {
            s.qr_image = None;
            s.qr_msg = i18n::t(s.lang(), "Đã huỷ đăng nhập", "Login cancelled").into();
            cx.notify();
        });
    })
    .detach();
}

pub fn logout_now(store: Entity<AppStore>, cx: &mut App) {
    let wipe = store.update(cx, |s, cx| {
        s.logout_confirm = false;
        cx.notify();
        s.logout_wipe
    });
    cx.spawn(async move |cx: &mut AsyncApp| {
        let res = spawn_bg(async move { api::logout(wipe).await })
            .await
            .unwrap_or_else(|e| Err(e.to_string()));
        match res {
            Ok(()) => {
                cx.update(|cx| {
                    reset_session(store.clone(), cx);
                    store.update(cx, |s, cx| {
                        let msg = i18n::t(s.lang(), "Đã đăng xuất", "Logged out");
                        s.show_toast(msg, false, cx);
                    });
                    start_qr(store, cx);
                });
            }
            Err(e) => store.update(cx, |s, cx| s.show_toast(e, true, cx)),
        }
    })
    .detach();
}

pub fn reset_session(store: Entity<AppStore>, cx: &mut App) {
    clear_all_static_ui_caches();
    store.update(cx, |s, cx| {
        s.logged_in = false;
        s.account.clear();
        s.my_uid.clear();
        s.me = api::MeProfile::default();
        s.qr_image = None;
        s.qr_msg.clear();
        s.qr_err = false;
        s.qr_busy = false;
        s.qr_name.clear();
        s.qr_avatar.clear();
        s.settings_open = false;
        s.sync_open = false;
        s.sync_msg.clear();
        s.sync_progress = SyncProgress::default();
        s.logout_confirm = false;
        s.reset_account_session_state();
        s.rail_tab = 0;
        s.side_tab = 0;
        s.contacts_tab = 0;
        s.sync_unread_badge();
        cx.emit(AppEvent::ComposerSetDraft(String::new()));
        cx.emit(AppEvent::LoggedInChanged(false));
        cx.notify();
    });
}

// ---------------------------------------------------------------------------
// Điều phối sự kiện chính (`handle_event`)
// ---------------------------------------------------------------------------

pub fn handle_event(store: &Entity<AppStore>, ev: &str, payload: Value, cx: &mut App) {
    match ev {
        "qr-status" => handle_qr_status(store, payload, cx),
        "qr-image" => {
            if let Some(img) = payload
                .get("qr_image")
                .or_else(|| payload.get("image"))
                .and_then(|x| x.as_str())
                .filter(|s| !s.is_empty())
            {
                store.update(cx, |s, cx| {
                    s.qr_image = Some(img.to_string());
                    s.qr_err = false;
                    if s.qr_msg.is_empty() {
                        s.qr_msg = i18n::t(
                            s.lang(),
                            "Quét mã bằng Zalo trên điện thoại",
                            "Scan the QR code with Zalo on your phone",
                        )
                        .into();
                    }
                    cx.notify();
                });
            }
        }
        "qr-scanned" => {
            let mut p = payload;
            if let Some(obj) = p.as_object_mut() {
                obj.insert("state".into(), Value::String("scanned".into()));
            }
            handle_qr_status(store, p, cx);
        }
        "qr-expired" => {
            let mut p = payload;
            if let Some(obj) = p.as_object_mut() {
                obj.insert("state".into(), Value::String("expired".into()));
            }
            handle_qr_status(store, p, cx);
        }
        "qr-error" => {
            let mut p = payload;
            if let Some(obj) = p.as_object_mut() {
                obj.insert("state".into(), Value::String("error".into()));
            }
            handle_qr_status(store, p, cx);
        }
        "qr-done" | "logged-in" => handle_qr_done(store, payload, cx),
        "chat-event" => handle_chat_event(store, payload, cx),
        "upload-progress" => {
            let id = payload
                .get("id")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .to_string();
            let done = payload.get("done").and_then(|x| x.as_i64()).unwrap_or(0);
            let total = payload.get("total").and_then(|x| x.as_i64()).unwrap_or(0);
            if id.is_empty() {
                return;
            }
            store.update(cx, |s, cx| {
                s.uploads.insert(id.clone(), (done, total));
                cx.notify();
            });
            if total > 0 && done >= total {
                let store_u = store.clone();
                cx.spawn(async move |cx: &mut AsyncApp| {
                    cx.background_executor()
                        .timer(Duration::from_millis(1200))
                        .await;
                    store_u.update(cx, |s, cx| {
                        if s.uploads.remove(&id).is_some() {
                            cx.notify();
                        }
                    });
                })
                .detach();
            }
        }
        "data-wiped" => reset_session(store.clone(), cx),
        "logged-out" => {
            reset_session(store.clone(), cx);
            crate::app::social_actions::start_qr(store.clone(), cx);
        }
        "sync-progress" => handle_sync_progress(store, payload, cx),
        "sync-postprocess-done" => handle_post_sync_or_reconnect(store, false, cx),
        "ws-reconnected" | "ws_reconnected" => handle_post_sync_or_reconnect(store, true, cx),
        "session-expired" => {
            reset_session(store.clone(), cx);
            store.update(cx, |s, cx| {
                let msg = i18n::t(
                    s.lang(),
                    "Phiên đã hết hạn, quét QR lại",
                    "Session expired, please scan QR again",
                );
                s.show_toast(msg, true, cx);
            });
            let store_qr = store.clone();
            cx.spawn(async move |cx: &mut AsyncApp| {
                cx.background_executor()
                    .timer(Duration::from_millis(600))
                    .await;
                cx.update(|cx| start_qr(store_qr, cx));
            })
            .detach();
        }
        "friends-changed" => {
            if !store.read(cx).logged_in {
                return;
            }
            api::clear_user_mini_cache();
            crate::ui::info::clear_person_cache();
            refresh_friends_silent(store.clone(), cx);
            chat_actions::load_threads(store.clone(), cx);
        }
        "alias-changed" => {
            if !store.read(cx).logged_in {
                return;
            }
            let uid = payload
                .get("uid")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            let alias = payload
                .get("alias")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            let needs_refresh = payload
                .get("refresh")
                .and_then(|x| x.as_bool())
                .unwrap_or(false);
            if !uid.is_empty() {
                api::invalidate_user_mini(&uid);
            } else {
                api::clear_user_mini_cache();
            }
            crate::ui::info::clear_person_cache();
            if !uid.is_empty() {
                store.update(cx, |s, cx| {
                    let mut changed = false;
                    let target_name = if !alias.is_empty() {
                        Some(alias.clone())
                    } else {
                        s.friends
                            .iter()
                            .find(|f| f.uid == uid)
                            .map(|f| f.zalo_name.trim().to_string())
                            .filter(|z| !z.is_empty())
                    };
                    if let Some(ref nm) = target_name {
                        for th in s.threads.iter_mut() {
                            if th.id == uid && !th.group {
                                if th.name != *nm {
                                    th.name = nm.clone();
                                    changed = true;
                                }
                                if th.alias != alias {
                                    th.alias = alias.clone();
                                    changed = true;
                                }
                            }
                        }
                        for fr in s.friends.iter_mut() {
                            if fr.uid == uid && fr.name != *nm {
                                fr.name = nm.clone();
                                changed = true;
                            }
                        }
                        if let Some(pc) = s.person_card.as_mut() {
                            if pc.uid == uid && pc.name != *nm {
                                pc.name = nm.clone();
                                changed = true;
                            }
                        }
                    } else {
                        for th in s.threads.iter_mut() {
                            if th.id == uid && !th.group && th.alias != alias {
                                th.alias = alias.clone();
                                changed = true;
                            }
                        }
                    }
                    if s.active.as_deref() == Some(uid.as_str()) && s.alias != alias {
                        s.alias = alias.clone();
                        changed = true;
                    }
                    if changed {
                        cx.notify();
                    }
                });
            }
            if needs_refresh || alias.is_empty() || uid.is_empty() {
                refresh_friends_silent(store.clone(), cx);
                chat_actions::load_threads(store.clone(), cx);
            }
        }
        "group-changed" => {
            if !store.read(cx).logged_in {
                return;
            }
            let gid = payload
                .get("group_id")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            if gid.is_empty() {
                return;
            }
            let gname = payload
                .get("name")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            let gdesc = payload
                .get("desc")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            let gavt = payload
                .get("avatar")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            let gtotal = payload.get("total").and_then(|x| x.as_i64()).unwrap_or(0);
            let (sess_gen, chat_seq_snap, is_active_now) = store.update(cx, |s, cx| {
                let mut changed = false;
                if let Some(th) = s.threads.iter_mut().find(|t| t.id == gid) {
                    if !gname.is_empty() && th.name != gname {
                        th.name = gname.clone();
                        changed = true;
                    }
                    if !gavt.is_empty() && th.avatar != gavt {
                        th.avatar = gavt.clone();
                        changed = true;
                    }
                    if gtotal > 0 && th.member != gtotal {
                        th.member = gtotal;
                        changed = true;
                    }
                }
                if let Some(cached) = s.group_info_cache.get_mut(&gid) {
                    if !gname.is_empty() && cached.name != gname {
                        cached.name = gname.clone();
                        changed = true;
                    }
                    if !gdesc.is_empty() && cached.desc != gdesc {
                        cached.desc = gdesc.clone();
                        changed = true;
                    }
                    if !gavt.is_empty() && cached.avatar != gavt {
                        cached.avatar = gavt.clone();
                        changed = true;
                    }
                    if gtotal > 0 && cached.total != gtotal {
                        cached.total = gtotal;
                        changed = true;
                    }
                }
                let active_now = s.active.as_deref() == Some(gid.as_str());
                if active_now {
                    if !gname.is_empty() && s.group_info.name != gname {
                        s.group_info.name = gname.clone();
                        changed = true;
                    }
                    if !gdesc.is_empty() && s.group_info.desc != gdesc {
                        s.group_info.desc = gdesc.clone();
                        changed = true;
                    }
                    if !gavt.is_empty() && s.group_info.avatar != gavt {
                        s.group_info.avatar = gavt.clone();
                        changed = true;
                    }
                    if gtotal > 0 && s.group_info.total != gtotal {
                        s.group_info.total = gtotal;
                        changed = true;
                    }
                }
                if changed {
                    cx.notify();
                }
                (s.session_gen, s.chat_seq, active_now)
            });
            // Đồng bộ nền `api::group_info` ngay (không bị chặn bởi debounce 3s của tin hệ thống)
            // để lấy trọn vẹn tên, mô tả (`desc`), ảnh đại diện, sĩ số & danh sách thành viên mới nhất,
            // đồng thời kéo lại `/api/group/history` nếu nhóm đang mở để đồng bộ đủ thông báo hệ thống.
            let store_g = store.clone();
            let gtid = gid.clone();
            cx.spawn(async move |cx: &mut AsyncApp| {
                let gtid_bg = gtid.clone();
                let (info_res, hist_res) = spawn_bg(async move {
                    let g = api::group_info(&gtid_bg).await;
                    let hist = if is_active_now {
                        api::sync_history_remote(&gtid_bg).await.ok().flatten()
                    } else {
                        None
                    };
                    (g, hist)
                })
                .await
                .unwrap_or_else(|_| (api::GroupInfo::default(), None));
                let mut g = info_res;
                let has_info = !(g.id.is_empty() && g.members.is_empty() && g.total == 0 && g.name.is_empty());
                store_g.update(cx, |s, cx| {
                    if !s.logged_in || s.session_gen != sess_gen {
                        return;
                    }
                    if has_info {
                        if let Some(th) = s.threads.iter_mut().find(|t| t.id == gtid) {
                            if !g.name.trim().is_empty() {
                                th.name = g.name.clone();
                            }
                            if !g.avatar.trim().is_empty() {
                                th.avatar = g.avatar.clone();
                            }
                            if g.total > 0 {
                                th.member = g.total;
                            }
                        }
                        if let Some(prev) = s.group_info_cache.get(&gtid) {
                            if g.members.is_empty() && !prev.members.is_empty() {
                                g.members = prev.members.clone();
                            }
                            if g.member_avatars.is_empty() && !prev.member_avatars.is_empty() {
                                g.member_avatars = prev.member_avatars.clone();
                            }
                        }
                        s.cache_group_info(gtid.clone(), g.clone());
                        if s.active.as_deref() == Some(gtid.as_str()) {
                            s.set_group_info(g);
                        }
                    }
                    if s.active.as_deref() == Some(gtid.as_str())
                        && s.chat_seq == chat_seq_snap
                        && !s.has_newer
                    {
                        if let Some(fresh) = hist_res {
                            if !fresh.is_empty() {
                                crate::app::chat_actions::apply_loaded_messages(
                                    s, &gtid, fresh, false, cx,
                                );
                            }
                        }
                    }
                    cx.notify();
                });
            })
            .detach();
        }
        "system-event" => handle_system_event(store, payload, cx),
        "legacy-session-incomplete" => store.update(cx, |s, cx| {
            let msg = i18n::t(
                s.lang(),
                "Phiên cũ thiếu thông tin đăng nhập. Hãy quét mã QR để đăng nhập lại.",
                "The saved session is incomplete. Scan the QR code to sign in again.",
            );
            s.show_toast(msg, true, cx);
        }),
        "legacy-session-unencrypted" => store.update(cx, |s, cx| {
            let msg = i18n::t(
                s.lang(),
                "Thông tin đăng nhập trong session.json cũ vẫn chưa được mã hoá. Hãy kiểm tra OS Keyring và quyền ghi tệp rồi mở lại ứng dụng.",
                "Sign-in data in the old session.json is still unencrypted. Check the OS keyring and file permissions, then restart the app.",
            );
            s.keyring_warning = Some(msg.into());
            s.show_toast(msg, true, cx);
        }),
        "keyring-warning" => {
            let reason = payload
                .get("reason")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .to_string();
            store.update(cx, |s, cx| {
                let msg = if s.lang().is_en() {
                    "OS Keyring unavailable — running in RAM-only mode (session & DB are not written unencrypted to disk). Enable OS Keyring to persist securely.".to_string()
                } else {
                    "OS Keyring chưa sẵn sàng — phiên đang chạy an toàn ở chế độ chỉ lưu RAM (không ghi secret/CSDL dạng rõ xuống đĩa). Hãy bật OS Keyring để lưu đăng nhập an toàn.".to_string()
                };
                s.keyring_warning = Some(if reason.is_empty() {
                    msg.clone()
                } else {
                    format!("{msg} ({reason})")
                });
                s.show_toast(msg, true, cx);
            });
        }
        _ => {}
    }
}

fn handle_qr_status(store: &Entity<AppStore>, payload: Value, cx: &mut App) {
    let state = payload.get("state").and_then(|x| x.as_str()).unwrap_or("");
    let should_retry_qr = store.update(cx, |s, cx| {
        if let Some(img) = payload.get("qr_image").and_then(|x| x.as_str()) {
            if !img.is_empty() {
                s.qr_image = Some(img.to_string());
            }
        }
        if let Some(name) = payload.get("name").and_then(|x| x.as_str()) {
            if !name.is_empty() {
                s.qr_name = name.to_string();
            }
        }
        if let Some(av) = payload.get("avatar").and_then(|x| x.as_str()) {
            if !av.is_empty() {
                s.qr_avatar = av.to_string();
            }
        }
        let refreshed = payload
            .get("refreshed")
            .and_then(|x| x.as_bool())
            .unwrap_or(false);
        if refreshed {
            s.qr_name.clear();
            s.qr_avatar.clear();
            s.qr_err = false;
            s.qr_busy = false;
        }
        let mut retry = false;
        let lang = s.lang();
        match state {
            "waiting" => {
                if s.qr_msg.is_empty() || refreshed {
                    s.qr_msg = i18n::t(
                        lang,
                        "Quét mã bằng Zalo trên điện thoại",
                        "Scan the QR code with Zalo on your phone",
                    )
                    .into();
                }
            }
            "scanned" => {
                s.qr_msg = i18n::t(
                    lang,
                    "Đã quét, xác nhận trên điện thoại",
                    "Scanned — confirm on your phone",
                )
                .into();
            }
            "confirmed" => {
                s.qr_msg = i18n::t(
                    lang,
                    "Đã xác nhận, đang đăng nhập…",
                    "Confirmed, logging in…",
                )
                .into();
            }
            "expired" => {
                s.qr_image = None;
                s.qr_name.clear();
                s.qr_avatar.clear();
                s.qr_busy = false;
                s.qr_msg = i18n::t(
                    lang,
                    "Mã QR đã hết hạn, đang lấy mã mới…",
                    "QR code expired, fetching a new one…",
                )
                .into();
                retry = true;
            }
            "cancelled" => {
                s.qr_image = None;
                s.qr_name.clear();
                s.qr_avatar.clear();
                s.qr_busy = false;
                s.qr_msg = i18n::t(lang, "Đã huỷ đăng nhập", "Login cancelled").into();
            }
            "error" => {
                s.qr_image = None;
                s.qr_name.clear();
                s.qr_avatar.clear();
                s.qr_busy = false;
                s.qr_err = true;
                let fallback = i18n::t(
                    lang,
                    "Đăng nhập lỗi, thử lại",
                    "Login failed, please try again",
                );
                let msg = payload
                    .get("message")
                    .and_then(|x| x.as_str())
                    .unwrap_or(fallback);
                s.qr_msg = msg.to_string();
            }
            _ => {}
        }
        cx.notify();
        retry
    });

    if should_retry_qr {
        let store_qr = store.clone();
        cx.spawn(async move |cx: &mut AsyncApp| {
            cx.background_executor()
                .timer(Duration::from_millis(800))
                .await;
            let logged_in = cx.update(|cx| store_qr.read(cx).logged_in);
            if !logged_in {
                cx.update(|cx| start_qr(store_qr, cx));
            }
        })
        .detach();
    }
}

fn handle_qr_done(store: &Entity<AppStore>, payload: Value, cx: &mut App) {
    let uid = payload
        .get("uid")
        .and_then(|x| x.as_str())
        .unwrap_or("?")
        .to_string();
    let auto_sync = payload
        .get("auto_sync")
        .and_then(|x| x.as_bool())
        .unwrap_or(false);
    clear_all_static_ui_caches();
    let saved_packs = api::saved_packs();
    let sticker_recent = api::recent_stickers();

    store.update(cx, |s, cx| {
        let qr_name = std::mem::take(&mut s.qr_name);
        let qr_avatar = std::mem::take(&mut s.qr_avatar);
        s.reset_account_session_state();
        s.saved_packs = saved_packs;
        s.sticker_recent = sticker_recent;
        s.account = format!("uid {uid}");
        s.my_uid = uid;
        s.logged_in = true;
        s.qr_image = None;
        s.qr_msg.clear();
        s.qr_err = false;
        s.qr_busy = false;
        s.me = api::MeProfile {
            name: qr_name,
            avatar: qr_avatar,
            ..Default::default()
        };
        s.rail_tab = 0;
        s.side_tab = 0;
        s.contacts_tab = 0;
        let lang = s.lang();
        if auto_sync {
            s.sync_open = true;
            s.sync_msg = i18n::t(
                lang,
                "Đang kết nối để đồng bộ tin nhắn từ điện thoại…",
                "Connecting to sync messages from your phone…",
            )
            .into();
            s.sync_progress = SyncProgress {
                running: true,
                phase: "conversation".into(),
                status: i18n::t(
                    lang,
                    "Đang chuẩn bị đồng bộ từ điện thoại…",
                    "Preparing to sync from your phone…",
                )
                .into(),
                percent: 5,
                ..Default::default()
            };
        } else {
            s.sync_open = false;
            s.sync_msg.clear();
            s.sync_progress = SyncProgress::default();
        }
        s.sync_unread_badge();
        let logged_msg = i18n::t(lang, "Đã đăng nhập", "Logged in");
        s.show_toast(logged_msg, false, cx);
        cx.emit(AppEvent::ComposerSetDraft(String::new()));
        cx.emit(AppEvent::LoggedInChanged(true));
        cx.notify();
    });

    load_emoji(store.clone(), cx);
    load_me(store.clone(), cx);
    chat_actions::load_threads(store.clone(), cx);
}

// ---------------------------------------------------------------------------
// Đồng bộ lịch sử (sync-progress) & Bạn bè
// ---------------------------------------------------------------------------

fn handle_sync_progress(store: &Entity<AppStore>, payload: Value, cx: &mut App) {
    if !store.read(cx).logged_in {
        return;
    }
    let prog = SyncProgress::from_value(&payload);
    let chunk_done = payload.get("chunk_done").and_then(|x| x.as_u64());
    let summary = sync_summary(&payload);
    store.update(cx, |s, cx| {
        s.sync_msg = summary;
        s.sync_progress = prog.clone();
        cx.notify();
    });

    if prog.done {
        reset_last_sync_reload();
    }
    let is_final = prog.done && !prog.running;
    let should_refresh = if is_final {
        true
    } else if prog.running {
        last_sync_reload_slot()
            .lock()
            .map(|mut state| {
                let first_chunk_ready = chunk_done == Some(0) && state.0 != Some(0);
                // Giãn nhịp làm mới sidebar lên 20s khi đang sync nền để tránh làm lag thao tác đọc/gõ.
                let periodic = state.1.elapsed() >= Duration::from_secs(20) && prog.messages > 0;
                if first_chunk_ready || periodic {
                    state.0 = chunk_done;
                    state.1 = Instant::now();
                    true
                } else {
                    false
                }
            })
            .unwrap_or(false)
    } else {
        false
    };

    if should_refresh {
        let (sess_gen, active, active_empty) = {
            let s = store.read(cx);
            (s.session_gen, s.active.clone(), s.messages.is_empty())
        };
        let should_reload_active = is_final || active_empty;
        // Chỉ xoá toàn bộ cache tin nhắn khi đồng bộ hoàn tất hoặc hội thoại đang mở đang trống —
        // tránh xoá cache mỗi 20s làm giật khung chat đang đọc khi sync chạy nền.
        if should_reload_active {
            api::invalidate_all_msg_caches();
        }
        let store_s = store.clone();
        cx.spawn(async move |cx: &mut AsyncApp| {
            let still_valid =
                store_s.read_with(cx, |s, _| s.logged_in && s.session_gen == sess_gen);
            if !still_valid {
                return;
            }
            load_threads_async(store_s.clone(), cx).await;
            if should_reload_active {
                let still_valid =
                    store_s.read_with(cx, |s, _| s.logged_in && s.session_gen == sess_gen);
                if still_valid {
                    if let Some(tid) = active {
                        reload_chat_async(store_s, tid, cx).await;
                    }
                }
            }
        })
        .detach();
    }
}

/// Xử lý `"sync-postprocess-done"` (sau khi `repair_synced_message_labels` & `resolve_unknown_senders`
/// hoàn tất trên SQLite) hoặc `"ws_reconnected"` (sau khi WebSocket kết nối lại):
/// xoá `thread_msg_cache`, nạp lại danh sách hội thoại, và làm mới hội thoại đang mở từ SQLite
/// để tên người gửi & nhãn vừa sửa hiển thị tức thì.
fn handle_post_sync_or_reconnect(
    store: &Entity<AppStore>,
    is_ws_reconnect: bool,
    cx: &mut App,
) {
    let (logged_in, sess_gen) = {
        let s = store.read(cx);
        (s.logged_in, s.session_gen)
    };
    if !logged_in {
        return;
    }
    api::invalidate_all_msg_caches();
    let store_s = store.clone();
    cx.spawn(async move |cx: &mut AsyncApp| {
        let still_valid = store_s.read_with(cx, |s, _| s.logged_in && s.session_gen == sess_gen);
        if !still_valid {
            return;
        }
        load_threads_async(store_s.clone(), cx).await;
        let active_tid = store_s.read_with(cx, |s, _| {
            (s.logged_in && s.session_gen == sess_gen)
                .then(|| s.active.clone())
                .flatten()
        });
        let Some(tid) = active_tid else {
            return;
        };
        api::invalidate_thread_msg_cache(&tid);
        if is_ws_reconnect {
            load_chat_async(store_s, tid, cx).await;
        } else {
            let tid_bg = tid.clone();
            if let Ok(Ok(fresh)) =
                spawn_bg(async move { api::history_local_fresh_async(&tid_bg).await }).await
            {
                store_s.update(cx, |s, cx| {
                    if s.logged_in
                        && s.session_gen == sess_gen
                        && s.active.as_deref() == Some(tid.as_str())
                    {
                        chat_actions::apply_loaded_messages(s, &tid, fresh, false, cx);
                    }
                });
            }
        }
    })
    .detach();
}

fn sync_check_now(store: Entity<AppStore>, cx: &mut App) {
    let sess_gen = store.update(cx, |s, cx| {
        s.sync_msg = i18n::t(s.lang(), "Đang kiểm tra…", "Checking…").into();
        cx.notify();
        s.session_gen
    });
    cx.spawn(async move |cx: &mut AsyncApp| {
        let res = spawn_bg(api::sync_status())
            .await
            .unwrap_or_else(|e| Err(e.to_string()));
        store.update(cx, |s, cx| {
            if !s.logged_in || s.session_gen != sess_gen {
                return;
            }
            match res {
                Ok(v) => {
                    s.sync_progress = SyncProgress::from_value(&v);
                    s.sync_msg = sync_summary(&v);
                }
                Err(e) => s.sync_msg = e,
            }
            cx.notify();
        });
    })
    .detach();
}

fn refresh_friends_silent(store: Entity<AppStore>, cx: &mut App) {
    let (logged_in, sess_gen) = {
        let s = store.read(cx);
        (s.logged_in, s.session_gen)
    };
    if !logged_in {
        return;
    }
    cx.spawn(async move |cx: &mut AsyncApp| {
        let Ok((friends_res, inc_res, sent_res)) = spawn_bg(async move {
            tokio::join!(
                api::friends_list(),
                api::friend_requests_incoming(),
                api::friend_requests_sent()
            )
        })
        .await
        else {
            return;
        };
        store.update(cx, |s, cx| {
            if !s.logged_in || s.session_gen != sess_gen {
                return;
            }
            if let Ok(list) = friends_res {
                s.friends = list;
            }
            if let Ok(list) = inc_res {
                s.incoming_reqs = list;
            }
            if let Ok(list) = sent_res {
                s.sent_reqs = list;
            }
            cx.notify();
        });
    })
    .detach();
}

// ---------------------------------------------------------------------------
// Sự kiện hội thoại realtime (`chat-event`)
// ---------------------------------------------------------------------------

pub fn handle_chat_event(store: &Entity<AppStore>, payload: Value, cx: &mut App) {
    if !store.read(cx).logged_in {
        return;
    }
    let kind = payload.get("type").and_then(|x| x.as_str()).unwrap_or("");
    if matches!(kind, "ws_reconnected" | "ws-reconnected") {
        handle_post_sync_or_reconnect(store, true, cx);
        return;
    }
    if matches!(kind, "sync-postprocess-done" | "sync_postprocess_done") {
        handle_post_sync_or_reconnect(store, false, cx);
        return;
    }
    let tid = payload
        .get("thread_id")
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .to_string();
    if tid.is_empty() {
        return;
    }
    if !matches!(kind, "typing" | "typing_stop" | "presence") {
        api::invalidate_thread_msg_cache(&tid);
    }
    let active = store.read(cx).active.as_deref() == Some(tid.as_str());

    match kind {
        "message" => {
            let mut m = api::message_from_event(&payload);
            let my_uid = store.read(cx).my_uid.clone();
            let from_me = payload.get("from").and_then(|v| v.as_str()) == Some("me")
                || (!my_uid.is_empty() && !m.sender_uid.is_empty() && m.sender_uid == my_uid);
            if from_me {
                m.mine = true;
            }
            if active && !m.mine && store.read(cx).typing_until > 0 {
                store.update(cx, |s, cx| {
                    s.typing_until = 0;
                    cx.notify();
                });
            }

            let is_latest_in_thread = update_thread_from_message(store, &tid, &m, active, cx);

            // Desktop notification + âm báo: bỏ qua tin của chính mình và hội thoại tắt thông báo.
            if !m.mine {
                let payload_is_group = payload
                    .get("is_group")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                let (found_thread, sender) = {
                    let s = store.read(cx);
                    let ft = s.threads.iter().find(|t| t.id == tid).map(|t| {
                        let display_tname = if !t.group && !t.alias.trim().is_empty() {
                            t.alias.trim().to_string()
                        } else {
                            t.name.clone()
                        };
                        (display_tname, t.muted, t.group)
                    });
                    let is_group = ft.as_ref().map(|(_, _, g)| *g).unwrap_or(false)
                        || payload_is_group;
                    let resolved_sender = resolve_notification_sender_name(
                        &s.threads,
                        &s.friends,
                        &tid,
                        &m.sender_uid,
                        &m.sender,
                        is_group,
                    );
                    (ft, resolved_sender)
                };
                let preview = api::preview_text(&m);
                let tid_noti = tid.clone();
                match found_thread {
                    Some((tname, muted, t_group)) if !tname.trim().is_empty() => {
                        if !muted {
                            system::notify_incoming(system::IncomingMessage {
                                thread_id: tid_noti,
                                thread_name: tname,
                                sender,
                                text: preview,
                                is_group: t_group || payload_is_group,
                                mine: false,
                                muted: false,
                            });
                        }
                    }
                    other => {
                        // Tra DB tên/mute trên worker pool để không bao giờ chặn UI thread.
                        spawn_bg(async move {
                            let (mut tname, muted, t_group) = match other {
                                Some(v) => v,
                                None => {
                                    (String::new(), api::is_thread_muted_in_db(&tid_noti), false)
                                }
                            };
                            if tname.trim().is_empty() {
                                tname = api::thread_name_from_db(&tid_noti).unwrap_or_default();
                            }
                            if !muted {
                                system::notify_incoming(system::IncomingMessage {
                                    thread_id: tid_noti,
                                    thread_name: tname,
                                    sender,
                                    text: preview,
                                    is_group: t_group || payload_is_group,
                                    mine: false,
                                    muted: false,
                                });
                            }
                        });
                    }
                }
            }

            let is_sys_msg = crate::ui::rows::is_system(&m);
            let is_local_group_event_msg = m.kind == "group.event";
            if active {
                store.update(cx, |s, cx| {
                    let is_call_msg = m.kind == "chat.recommended"
                        || m.attachment.as_ref().is_some_and(|a| a.kind == "call");
                    let dup_idx = s.messages.iter().position(|x| {
                        (!m.id.is_empty() && !x.id.is_empty() && x.id == m.id)
                            || (!m.cli_id.is_empty()
                                && !x.cli_id.is_empty()
                                && x.cli_id == m.cli_id)
                            || (x.ts == m.ts
                                && x.kind == m.kind
                                && x.text == m.text
                                && (x.sender == m.sender || x.mine == m.mine)
                                && !(m.text.is_empty()
                                    && !m.id.is_empty()
                                    && !x.id.is_empty()
                                    && m.id != x.id
                                    && (m.raw != x.raw
                                        || m.attachment != x.attachment
                                        || m.sticker != x.sticker)))
                            || (!is_call_msg
                                && (m.id.is_empty()
                                    || m.pending
                                    || m.id.starts_with("pending-")
                                    || x.id.is_empty()
                                    || x.pending
                                    || x.id.starts_with("pending-"))
                                && x.mine
                                && m.mine
                                && x.kind == m.kind
                                && x.text == m.text
                                && (x.ts - m.ts).abs() < 120_000)
                    });

                    if let Some(idx) = dup_idx {
                        merge_duplicate_message(&mut s.messages[idx], m);
                        dedupe_messages(&mut s.messages);
                        s.messages.sort_by_key(|x| x.ts);
                        s.bump_messages_rev();
                    } else if s.has_newer {
                        // Đang xem cửa sổ lịch sử cũ (sau khi nhảy tìm kiếm):
                        // không trộn tin live mới vào cửa sổ cũ; nếu là tin của mình thì kéo về mới nhất,
                        // còn tin đối phương chỉ tăng badge `unread_below`.
                        if m.mine {
                            s.has_newer = false;
                            if let Some(mut local) = api::history_cached_only(&tid) {
                                dedupe_messages(&mut local);
                                s.has_older = local.len() >= crate::app::chat_actions::INITIAL_CHAT_LIMIT;
                                s.messages = local;
                            }
                            s.messages.push(m);
                            dedupe_messages(&mut s.messages);
                            s.messages.sort_by_key(|x| x.ts);
                            s.bump_messages_rev();
                            s.at_bottom = true;
                            s.unread_below = 0;
                            s.scroll_seq = s.scroll_seq.saturating_add(1);
                            cx.emit(AppEvent::ScrollChatBottom);
                        } else {
                            s.unread_below = s.unread_below.saturating_add(1);
                        }
                    } else {
                        let stick = s.at_bottom || m.mine;
                        let is_mine = m.mine;
                        s.messages.push(m);
                        dedupe_messages(&mut s.messages);
                        s.messages.sort_by_key(|x| x.ts);
                        s.bump_messages_rev();
                        let trimmed = if stick {
                            trim_messages_vec_to_window(&mut s.messages)
                        } else {
                            false
                        };
                        if trimmed {
                            s.has_older = true;
                        }
                        if stick {
                            s.scroll_seq = s.scroll_seq.saturating_add(1);
                            s.unread_below = 0;
                            cx.emit(AppEvent::ScrollChatBottom);
                        } else if !is_mine {
                            s.unread_below = s.unread_below.saturating_add(1);
                        }
                    }
                    cx.notify();
                });

                let tid2 = tid.clone();
                spawn_bg(async move {
                    let _ = api::mark_seen(&tid2).await;
                    api::clear_unread_local(&tid2).await;
                });
            } else if m.mine && is_latest_in_thread {
                let tid2 = tid.clone();
                let msg_ts = m.ts;
                spawn_bg(async move {
                    api::clear_unread_local_if_latest(&tid2, msg_ts).await;
                });
            } else if !m.mine {
                let tid2 = tid.clone();
                spawn_bg(async move {
                    api::mark_delivered_bg(&tid2).await;
                });
                // Khi Sidebar đang thu gọn (cả desktop thu gọn lẫn màn hẹp): búng bubble tin mới cạnh giọt nước.
                let start_timer = store.update(cx, |s, cx| {
                    let effective_collapsed = s.compact_layout || s.desktop_sidebar_collapsed;
                    if !effective_collapsed || s.collapsed_drawer_open {
                        return None;
                    }
                    let th = s.threads.iter().find(|t| t.id == tid);
                    if th.is_some_and(|t| t.hidden || t.muted) {
                        return None;
                    }
                    let name = th
                        .map(|t| t.name.clone())
                        .filter(|n| !n.trim().is_empty())
                        .unwrap_or_else(|| m.sender.clone());
                    let avatar = th.map(|t| t.avatar.clone()).unwrap_or_default();
                    let prev = api::preview_text(&m);
                    let ttl = s.shell_settings.sidebar_bubble_ttl_ms;
                    s.push_or_promote_peek_bubble(tid.clone(), name, avatar, prev, ttl);
                    cx.notify();
                    if s.peek_timer_running {
                        None
                    } else {
                        s.peek_timer_running = true;
                        Some((s.session_gen, ttl))
                    }
                });
                if let Some((sess_gen, ttl_ms)) = start_timer {
                    let store_exp = store.clone();
                    cx.spawn(async move |cx: &mut AsyncApp| {
                        let wait = Duration::from_millis(ttl_ms.clamp(1500, 15000) as u64 + 60);
                        cx.background_executor().timer(wait).await;
                        loop {
                            let next_wait = cx.update(|cx| {
                                store_exp.update(cx, |s, cx| {
                                    if !s.logged_in
                                        || s.session_gen != sess_gen
                                        || s.collapsed_peek_bubbles.is_empty()
                                    {
                                        s.peek_timer_running = false;
                                        return None;
                                    }
                                    if s.peek_hover_paused {
                                        return Some(Duration::from_millis(500));
                                    }
                                    let now = Instant::now();
                                    let exiting_items = s.mark_due_peek_bubbles_exiting(now);
                                    if !exiting_items.is_empty() {
                                        cx.notify();
                                        cx.spawn(async move |weak, cx| {
                                            cx.background_executor()
                                                .timer(Duration::from_millis(305))
                                                .await;
                                            let _ = weak.update(cx, |s, cx| {
                                                let mut removed = false;
                                                for (tid, exp_gen) in &exiting_items {
                                                    if s.dismiss_exiting_peek_bubble(
                                                        tid, *exp_gen, true,
                                                    ) {
                                                        removed = true;
                                                    }
                                                }
                                                if removed {
                                                    cx.notify();
                                                }
                                            });
                                        })
                                        .detach();
                                    }
                                    let next = s
                                        .collapsed_peek_bubbles
                                        .iter()
                                        .filter(|b| !b.exiting)
                                        .map(|b| b.expires_at.saturating_duration_since(now))
                                        .min()
                                        .map(|d| d.max(Duration::from_millis(120)));
                                    if next.is_none() {
                                        if s.collapsed_peek_bubbles.is_empty() {
                                            s.peek_timer_running = false;
                                            None
                                        } else {
                                            // Còn bubble đang chạy 305ms Join -> chờ ngắn rồi kết thúc gọn
                                            Some(Duration::from_millis(340))
                                        }
                                    } else {
                                        next
                                    }
                                })
                            });
                            match next_wait {
                                Some(d) => cx.background_executor().timer(d).await,
                                None => break,
                            }
                        }
                    })
                    .detach();
                }
            }

            // Khi có tin nhắn hệ thống/sự kiện nhóm (vd đổi tên nhóm, đổi ảnh nhóm, bật/tắt khoá gửi tin nhắn),
            // tự động đồng bộ lại `group_info` ở nền cho cả nhóm đang mở lẫn nhóm ở sidebar để cập nhật tức thì.
            // Bỏ qua `m.kind == "group.event"` vì `dispatch_group_event` đã phát `"group-changed"` kèm ngay sau.
            if is_sys_msg && !is_local_group_event_msg {
                let (sess_gen, is_group) = {
                    let s = store.read(cx);
                    let th_group = s
                        .threads
                        .iter()
                        .find(|t| t.id == tid)
                        .map(|t| t.group)
                        .unwrap_or(false);
                    let msg_is_group = payload
                        .get("is_group")
                        .or_else(|| payload.get("group"))
                        .and_then(|x| x.as_bool())
                        .unwrap_or(false);
                    (s.session_gen, th_group || msg_is_group)
                };
                if is_group && should_refresh_group_info_on_sys_msg(&tid) {
                    let store_g = store.clone();
                    let gtid = tid.clone();
                    cx.spawn(async move |cx: &mut AsyncApp| {
                        let gtid_bg = gtid.clone();
                        let Ok(mut g) =
                            spawn_bg(async move { api::group_info(&gtid_bg).await }).await
                        else {
                            return;
                        };
                        let has_data =
                            !g.id.is_empty() || !g.members.is_empty() || g.total > 0 || !g.name.is_empty();
                        if !has_data {
                            return;
                        }
                        store_g.update(cx, |s, cx| {
                            if !s.logged_in || s.session_gen != sess_gen {
                                return;
                            }
                            let mut changed = false;
                            if let Some(th) = s.threads.iter_mut().find(|t| t.id == gtid) {
                                if !g.name.trim().is_empty() && th.name != g.name {
                                    th.name = g.name.clone();
                                    changed = true;
                                }
                                if !g.avatar.trim().is_empty() && th.avatar != g.avatar {
                                    th.avatar = g.avatar.clone();
                                    changed = true;
                                }
                                if g.total > 0 && th.member != g.total {
                                    th.member = g.total;
                                    changed = true;
                                }
                            }
                            if g.members.is_empty() {
                                if let Some(prev) = s.group_info_cache.get(&gtid) {
                                    if !prev.members.is_empty() {
                                        g.members = prev.members.clone();
                                    }
                                }
                            }
                            s.cache_group_info(gtid.clone(), g.clone());
                            if s.active.as_deref() == Some(gtid.as_str()) {
                                s.set_group_info(g);
                                changed = true;
                            }
                            if changed {
                                cx.notify();
                            }
                        });
                    })
                    .detach();
                }
            }
        }
        "clear_unread" => {
            store.update(cx, |s, cx| {
                let mut changed = false;
                for th in s.threads.iter_mut() {
                    if th.id == tid && th.unread > 0 {
                        th.unread = 0;
                        changed = true;
                    }
                }
                if changed {
                    let total = s.unread_total();
                    crate::system::tray::set_unread(total);
                    cx.notify();
                }
            });
        }
        "delivered" | "seen" => {
            // Luôn xoá RAM cache tin nhắn của thread để khi người dùng mở lại hội thoại đó
            // trạng thái 1 tick / 2 tick Đã xem đọc từ SQLite không bị lệch do cache cũ.
            api::invalidate_thread_msg_cache(&tid);
            if !active {
                return;
            }
            let ts = payload.get("ts").and_then(|x| x.as_i64()).unwrap_or(0);
            let msg_id_wm = payload.get("msg_id").and_then(|x| x.as_i64()).unwrap_or(0);
            let cli_id_wm = payload
                .get("cli_id")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            if ts <= 0 && msg_id_wm <= 0 && cli_id_wm.is_empty() {
                return;
            }
            let is_seen = kind == "seen";
            store.update(cx, |s, cx| {
                let mut changed = false;
                for m in s.messages.iter_mut() {
                    if !m.mine {
                        continue;
                    }
                    let by_id = msg_id_wm > 0
                        && m.id
                            .trim()
                            .parse::<i64>()
                            .is_ok_and(|id| id > 0 && id <= msg_id_wm);
                    let by_cli = !cli_id_wm.is_empty() && m.cli_id == cli_id_wm;
                    let by_ts = ts > 0 && m.ts <= ts;
                    if (by_id || by_cli || by_ts) && (!m.delivered || (is_seen && !m.seen)) {
                        m.delivered = true;
                        if is_seen {
                            m.seen = true;
                        }
                        changed = true;
                    }
                }
                if let Some(det) = s.msg_detail.as_mut() {
                    det.entries = api::get_msg_status_cached(&tid);
                    changed = true;
                }
                if changed {
                    s.bump_messages_rev();
                    cx.notify();
                }
            });
        }
        "reaction" => {
            let Some(ev) = reaction::ReactionEvent::from_value(&payload) else {
                return;
            };
            // Luôn làm mới cache RAM của thread để khi chuyển qua lại hội thoại luôn đọc số reaction mới nhất từ SQLite.
            api::invalidate_thread_msg_cache(&tid);

            let me_uid = {
                let s = store.read(cx);
                if !s.my_uid.trim().is_empty() {
                    s.my_uid.clone()
                } else {
                    s.me.uid.clone()
                }
            };
            if !active {
                // Chỉ hiển thị cảm xúc ở danh sách hội thoại khi NGƯỜI KHÁC thả cảm xúc vào TIN NHẮN CỦA MÌNH
                // (không hiện khi chính mình thả hoặc người khác thả cho tin của người thứ ba).
                let target_mine = payload
                    .get("target_mine")
                    .and_then(|x| x.as_bool())
                    .unwrap_or(false);
                let is_historical = payload
                    .get("historical")
                    .and_then(|x| x.as_bool())
                    .unwrap_or(false);
                // Chỉ hiện dòng thả cảm xúc mới trên thẻ hội thoại với push realtime (cmd=612),
                // tuyệt đối KHÔNG hồi sinh thả tim lịch sử từ queue 610/611 và KHÔNG giả mạo `last_ts = now_ms()`.
                if !is_historical
                    && !ev.removed
                    && !ev.icon.is_empty()
                    && target_mine
                    && !me_uid.is_empty()
                    && ev.uid != me_uid
                {
                    let who_raw = payload
                        .get("sender_name")
                        .and_then(|x| x.as_str())
                        .unwrap_or("")
                        .trim()
                        .to_string();
                    store.update(cx, |s, cx| {
                        let lang = s.lang();
                        if let Some(t) = s.threads.iter_mut().find(|x| x.id == tid) {
                            let who = if !who_raw.is_empty() {
                                who_raw
                            } else if !t.name.is_empty() {
                                t.name.clone()
                            } else {
                                i18n::t(lang, "Ai đó", "Someone").to_string()
                            };
                            t.last_reaction = Some((ev.icon.to_string(), who));
                            cx.notify();
                        }
                    });
                }
                return;
            }
            let cli = payload
                .get("cli_msg_id")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .to_string();

            let (is_own_echo, hit) = store.update(cx, |s, cx| {
                let is_own_echo = if !me_uid.is_empty() && ev.uid == me_uid {
                    let now = now_ms();
                    let norm_ev = reaction::norm_icon(ev.icon);
                    s.pending_own_reacts.retain(|(_, _, ts)| now - *ts < 10_000);
                    let found = s.pending_own_reacts.iter().position(|(id, ic, _)| {
                        (id == ev.msg_id || (!cli.is_empty() && id == &cli))
                            && (if ev.removed {
                                ic.is_empty()
                            } else {
                                ic == norm_ev
                            })
                    });
                    if let Some(pos) = found {
                        s.pending_own_reacts.remove(pos);
                        true
                    } else {
                        false
                    }
                } else {
                    false
                };
                if is_own_echo {
                    s.bump_messages_rev();
                    api::update_thread_msg_cache(&tid, &s.messages);
                    cx.notify();
                    return (true, true);
                }
                let active_id = s.active.clone();
                let mut hit =
                    reaction::apply_reaction_active(active_id.as_deref(), &mut s.messages, &ev);
                if !hit && !cli.is_empty() && cli != ev.msg_id {
                    let ev_cli = reaction::ReactionEvent {
                        msg_id: cli.as_str(),
                        ..ev
                    };
                    hit = reaction::apply_reaction_active(
                        active_id.as_deref(),
                        &mut s.messages,
                        &ev_cli,
                    );
                }
                if hit {
                    s.bump_messages_rev();
                    api::update_thread_msg_cache(&tid, &s.messages);
                    cx.notify();
                }
                (false, hit)
            });

            if is_own_echo {
                return;
            }
            if !ev.removed && !ev.icon.is_empty() {
                chat_actions::trigger_reaction_burst(
                    store.clone(),
                    ev.msg_id.to_string(),
                    cli,
                    ev.icon.to_string(),
                    cx,
                );
            }
            if !hit {
                chat_actions::reload_chat(store.clone(), tid, cx);
            }
        }
        "delete" => {
            api::invalidate_thread_msg_cache(&tid);
            let ids: Vec<String> = payload
                .get("ids")
                .and_then(|x| x.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|x| match x {
                            Value::String(s) if !s.trim().is_empty() => Some(s.trim().to_string()),
                            Value::Number(n) => Some(n.to_string()),
                            _ => None,
                        })
                        .collect()
                })
                .unwrap_or_default();
            if ids.is_empty() {
                return;
            }
            if active {
                let gone: HashSet<String> = ids.into_iter().collect();
                let tid_sync = tid.clone();
                store.update(cx, |s, cx| {
                    let before = s.messages.len();
                    s.messages
                        .retain(|m| !(gone.contains(&m.id) || gone.contains(&m.cli_id)));
                    if s.messages.len() != before {
                        // Vô hiệu các chỉ số `usize` phụ thuộc vị trí trong `s.messages` để tránh thao tác nhầm tin liền kề.
                        s.selected_msgs.clear();
                        s.forward_for = None;
                        s.hovered_msg_idx = None;
                        s.msg_menu = None;
                        s.react_for = None;
                        s.bump_messages_rev();
                        if !s.has_newer {
                            let tail_start = s
                                .messages
                                .len()
                                .saturating_sub(api::THREAD_MSG_CACHE_MAX_LEN);
                            api::update_thread_msg_cache(&tid_sync, &s.messages[tail_start..]);
                            if let Some(prev) = s
                                .messages
                                .iter()
                                .rev()
                                .find(|m| !m.hidden && m.kind != "chat.delete")
                                .cloned()
                            {
                                let preview = api::preview_text(&prev);
                                sync_thread_preview_in_store(s, &tid_sync, &preview, prev.ts);
                            }
                        }
                        cx.notify();
                    }
                });
            }
            chat_actions::load_threads(store.clone(), cx);
        }
        "cloud_sync" => {
            let sess_gen = store.read(cx).session_gen;
            let store_c = store.clone();
            let tid2 = tid.clone();
            cx.spawn(async move |cx: &mut AsyncApp| {
                api::invalidate_thread_msg_cache(&tid2);
                let is_active = cx.update(|cx| {
                    let s = store_c.read(cx);
                    s.logged_in && s.session_gen == sess_gen && s.active.as_deref() == Some(tid2.as_str())
                });
                if is_active {
                    load_chat_async(store_c.clone(), tid2, cx).await;
                }
                let still_valid =
                    store_c.read_with(cx, |s, _| s.logged_in && s.session_gen == sess_gen);
                if still_valid {
                    load_threads_async(store_c, cx).await;
                }
            })
            .detach();
        }
        "recall" => {
            let ids: Vec<String> = payload
                .get("ids")
                .and_then(|x| x.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|x| x.as_str().map(ToString::to_string))
                        .collect()
                })
                .unwrap_or_default();
            if ids.is_empty() {
                return;
            }
            let gone: HashSet<String> = ids.into_iter().collect();
            if active {
                let changed = store.update(cx, |s, cx| {
                    let lang = s.lang();
                    let recalled_label =
                        i18n::t(lang, "Tin nhắn đã được thu hồi", "Message recalled").to_string();
                    let mut changed = false;
                    for m in s.messages.iter_mut() {
                        if gone.contains(&m.id) || gone.contains(&m.cli_id) {
                            if m.kind != "chat.undo" {
                                let orig_text = if !m.text.trim().is_empty() {
                                    m.text.clone()
                                } else if let Some(att) = &m.attachment {
                                    format!("[{}] {}", att.kind, att.title)
                                } else if m.sticker.is_some() {
                                    "[Sticker]".to_string()
                                } else {
                                    String::new()
                                };
                                m.raw = serde_json::json!({
                                    "recalled": true,
                                    "orig_type": m.kind,
                                    "orig_text": orig_text,
                                    "orig_content": m.raw,
                                })
                                .to_string();
                            }
                            m.kind = "chat.undo".to_string();
                            m.text = recalled_label.clone();
                            m.attachment = None;
                            m.quote = None;
                            m.sticker = None;
                            m.rich = None;
                            m.rtf = None;
                            m.reactions.clear();
                            changed = true;
                        }
                    }
                    if changed {
                        if let Some((preview, ts)) =
                            s.messages.last().map(|l| (api::preview_text(l), l.ts))
                        {
                            sync_thread_preview_in_store(s, &tid, &preview, ts);
                        }
                        cx.notify();
                    }
                    changed
                });
                if !changed {
                    chat_actions::reload_chat(store.clone(), tid, cx);
                }
            } else if payload
                .get("is_latest")
                .and_then(|x| x.as_bool())
                .unwrap_or(false)
            {
                store.update(cx, |s, cx| {
                    let lang = s.lang();
                    if let Some(t) = s.threads.iter_mut().find(|x| x.id == tid) {
                        if t.last == "[Tin nhắn]" || !t.last.is_empty() {
                            t.last = i18n::t(lang, "Tin nhắn đã được thu hồi", "Message recalled")
                                .to_string();
                            cx.notify();
                        }
                    }
                });
            }
        }
        "pin" => {
            let sess_gen = store.read(cx).session_gen;
            let store_p = store.clone();
            let tid2 = tid.clone();
            cx.spawn(async move |cx: &mut AsyncApp| {
                let tid_bg = tid2.clone();
                let pins = spawn_bg(async move { api::pinned(&tid_bg).await })
                    .await
                    .unwrap_or_default();
                store_p.update(cx, |s, cx| {
                    if s.logged_in
                        && s.session_gen == sess_gen
                        && s.active.as_deref() == Some(tid2.as_str())
                    {
                        s.pinned = pins;
                        s.pinned_hidden = false;
                        cx.notify();
                    }
                });
            })
            .detach();
        }
        "typing" => {
            if active {
                let until = now_ms() as u64 + 9000;
                store.update(cx, |s, cx| {
                    s.typing_until = until;
                    cx.notify();
                });
                let store_t = store.clone();
                cx.spawn(async move |cx: &mut AsyncApp| {
                    cx.background_executor()
                        .timer(Duration::from_millis(9200))
                        .await;
                    store_t.update(cx, |s, cx| {
                        if s.typing_until > 0 && s.typing_until <= now_ms() as u64 {
                            s.typing_until = 0;
                            cx.notify();
                        }
                    });
                })
                .detach();
            }
        }
        "typing_stop" => {
            if active && store.read(cx).typing_until > 0 {
                store.update(cx, |s, cx| {
                    s.typing_until = 0;
                    cx.notify();
                });
            }
        }
        "presence" => {
            let last_online = payload
                .get("last_online")
                .and_then(|x| x.as_i64())
                .unwrap_or(0);
            let p_opt = if last_online > 0 {
                api::format_last_online(last_online)
            } else {
                None
            };
            api::note_friend_presence(&tid, p_opt.clone());
            let p = p_opt.unwrap_or_default();
            store.update(cx, |s, cx| {
                if let Some(t) = s
                    .threads
                    .iter_mut()
                    .find(|t| t.id == tid && !t.group && !t.oa)
                {
                    if t.presence != p {
                        t.presence = p;
                        cx.notify();
                    }
                }
            });
        }
        "poll" | "poll_update" => {
            store.update(cx, |s, cx| {
                if let Some(info) = api::parse_poll_value(&payload) {
                    if info.poll_id > 0 {
                        s.cache_poll_info(info.poll_id, info);
                    }
                }
                s.poll_rev = s.poll_rev.wrapping_add(1);
                cx.notify();
            });
        }
        _ => {}
    }
}

pub fn update_thread_from_message(
    store: &Entity<AppStore>,
    tid: &str,
    m: &api::Message,
    active: bool,
    cx: &mut App,
) -> bool {
    let (found, is_latest) = store.update(cx, |s, cx| {
        let mut found = false;
        let mut is_latest = false;
        for t in s.threads.iter_mut() {
            if t.id == tid {
                found = true;
                if m.mine {
                    t.has_my_msg = true;
                }
                is_latest = m.ts >= t.last_ts;
                if is_latest {
                    t.last_ts = m.ts;
                    t.last = api::preview_text(m);
                    t.last_mine = m.mine;
                    t.last_sender = if m.mine {
                        String::new()
                    } else {
                        m.sender.clone()
                    };
                    // Có tin nhắn mới hơn -> xoá dòng thả tim cũ để tim đã qua không bị hiện lại.
                    t.last_reaction = None;
                }
                if !m.mine && !t.group && !t.oa && !t.cloud && (now_ms() - m.ts).abs() < 120_000 {
                    t.presence = "online".to_string();
                    api::note_friend_presence(tid, Some("online".to_string()));
                }
                if active || (m.mine && is_latest) {
                    t.unread = 0;
                    t.last_reaction = None;
                } else if !m.mine {
                    t.unread += 1;
                }
            }
        }
        if found {
            api::sort_threads(&mut s.threads);
            s.sync_unread_badge();
            cx.notify();
        }
        (found, is_latest)
    });
    if !found {
        chat_actions::load_threads(store.clone(), cx);
    }
    found && is_latest
}

// ---------------------------------------------------------------------------
// Sự kiện từ hệ điều hành / khay hệ thống / thông báo (`system-event`)
// ---------------------------------------------------------------------------

pub fn handle_system_event(store: &Entity<AppStore>, payload: Value, cx: &mut App) {
    let action = payload.get("action").and_then(|x| x.as_str()).unwrap_or("");
    if system::startup_grace_active() && matches!(action, "open-settings" | "open-sync") {
        return;
    }

    match action {
        "show-main" | "focus-main-window" => {
            store.update(cx, |_, cx| {
                cx.emit(AppEvent::FocusMainWindow);
            });
        }
        "quit" => {
            system::mark_quitting();
            store.update(cx, |_, cx| {
                cx.emit(AppEvent::QuitApp);
            });
        }
        "open-thread" => {
            let tid = payload
                .get("thread_id")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .to_string();
            if tid.is_empty() {
                return;
            }
            store.update(cx, |s, cx| {
                s.close_overlay_modals();
                s.rail_tab = 0;
                cx.emit(AppEvent::FocusMainWindow);
                cx.notify();
            });
            select_thread(store.clone(), tid, cx);
        }
        "open-messages" => {
            let pick = store.update(cx, |s, cx| {
                s.close_overlay_modals();
                s.rail_tab = 0;
                let pick = s
                    .threads
                    .iter()
                    .find(|t| !t.hidden && t.unread > 0)
                    .or_else(|| s.threads.iter().find(|t| !t.hidden))
                    .map(|t| t.id.clone());
                cx.emit(AppEvent::FocusMainWindow);
                cx.notify();
                pick
            });
            if let Some(tid) = pick {
                select_thread(store.clone(), tid, cx);
            }
        }
        "open-settings" => {
            store.update(cx, |s, cx| {
                s.settings_open = true;
                cx.emit(AppEvent::FocusMainWindow);
                cx.notify();
            });
        }
        "open-sync" => {
            store.update(cx, |s, cx| {
                s.sync_open = true;
                cx.emit(AppEvent::FocusMainWindow);
                cx.notify();
            });
            sync_check_now(store.clone(), cx);
        }
        _ => {}
    }
}

/// Ưu tiên biệt danh (alias) do người dùng đặt riêng khi hiển thị tiêu đề/người gửi
/// trên thông báo đẩy desktop (cả chat 1-1 lẫn tên người gửi trong nhóm).
fn resolve_notification_sender_name(
    threads: &[api::Thread],
    friends: &[api::FriendItem],
    tid: &str,
    sender_uid: &str,
    raw_sender: &str,
    is_group: bool,
) -> String {
    let target_uid = if is_group {
        sender_uid.trim()
    } else if !tid.trim().is_empty() {
        tid.trim()
    } else {
        sender_uid.trim()
    };

    if !target_uid.is_empty() {
        if let Some(t) = threads.iter().find(|t| !t.group && t.id == target_uid) {
            if !t.alias.trim().is_empty() {
                return t.alias.trim().to_string();
            }
            if !is_group && !t.name.trim().is_empty() && t.name.trim() != target_uid {
                return t.name.trim().to_string();
            }
        }
        if let Some(f) = friends.iter().find(|f| f.uid == target_uid) {
            if !f.name.trim().is_empty() && f.name.trim() != target_uid {
                return f.name.trim().to_string();
            }
        }
    }

    raw_sender.to_string()
}

#[cfg(test)]
mod notification_sender_tests {
    use super::resolve_notification_sender_name;
    use crate::api::{FriendItem, Thread};

    #[test]
    fn notification_sender_prefers_custom_alias_for_dm_and_group() {
        let threads = vec![Thread {
            id: "1001".into(),
            name: "Quân".into(),
            alias: "Quân - Dev".into(),
            ..Default::default()
        }];
        let friends = vec![FriendItem {
            uid: "2002".into(),
            name: "Hùng Sếp".into(),
            zalo_name: "Nguyễn Hùng".into(),
            ..Default::default()
        }];

        // Chat 1-1: ưu tiên biệt danh thay vì tên Zalo gốc `m.sender` ("Quân").
        assert_eq!(
            resolve_notification_sender_name(&threads, &friends, "1001", "1001", "Quân", false),
            "Quân - Dev"
        );
        // Chat nhóm: tên người gửi trong nội dung thông báo cũng ưu tiên biệt danh theo `sender_uid`.
        assert_eq!(
            resolve_notification_sender_name(&threads, &friends, "grp_1", "1001", "Quân", true),
            "Quân - Dev"
        );
        // Nếu chưa có thread 1-1 nhưng có trong danh bạ với biệt danh `FriendItem.name` → dùng biệt danh.
        assert_eq!(
            resolve_notification_sender_name(&threads, &friends, "grp_1", "2002", "Nguyễn Hùng", true),
            "Hùng Sếp"
        );
        // Người lạ chưa có biệt danh → giữ nguyên tên gốc từ payload.
        assert_eq!(
            resolve_notification_sender_name(&threads, &friends, "9999", "9999", "Khách lạ", false),
            "Khách lạ"
        );
    }
}
