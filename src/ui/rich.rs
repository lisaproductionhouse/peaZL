//! Tin OA / ZNS / ZInstant: bộ nhớ đệm tải ZInstant (`hydrate`) và chữ thuần của tin.
//!
//! peaZL KHÔNG vẽ thẻ OA. Phần phân tích + tải ZInstant được giữ vì thông báo nhóm (thêm/xóa
//! thành viên, đổi tên…) cũng đi qua `chat.webcontent`; tin OA hiện dạng chữ thuần (`rich_plain_text`).
//! Xem trước liên kết (`parselink`) nằm ở `link_preview.rs`.

use std::collections::{HashMap, HashSet, VecDeque};
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::sync::{OnceLock, RwLock};

use gpui::{App, AsyncApp, Entity};
use zalo_app::rich::{RichBlock, RichMessage, RichSource};

use crate::api;
use crate::app::{AppStore, spawn_bg};

// ---------------------------------------------------------------------------
// Bộ nhớ đệm bất đồng bộ cho ZInstant hydrate & Greeting stickers
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
enum RichLoad {
    Pending,
    Done,
    Failed,
}

const HYDRATE_CACHE_MAX: usize = 160;

struct HydrateCache {
    map: HashMap<String, Result<RichMessage, ()>>,
    order: VecDeque<String>,
    inflight: HashSet<String>,
}

impl HydrateCache {
    fn new() -> Self {
        Self {
            map: HashMap::new(),
            order: VecDeque::new(),
            inflight: HashSet::new(),
        }
    }

    fn insert(&mut self, key: String, val: Result<RichMessage, ()>) {
        if !self.map.contains_key(&key) {
            while self.map.len() >= HYDRATE_CACHE_MAX {
                if let Some(old) = self.order.pop_front() {
                    self.map.remove(&old);
                } else {
                    self.map.clear();
                    break;
                }
            }
            self.order.push_back(key.clone());
        }
        self.map.insert(key, val);
    }

    fn clear(&mut self) {
        self.map.clear();
        self.order.clear();
        self.inflight.clear();
    }
}

fn hydrate_cache() -> &'static RwLock<HydrateCache> {
    static CACHE: OnceLock<RwLock<HydrateCache>> = OnceLock::new();
    CACHE.get_or_init(|| RwLock::new(HydrateCache::new()))
}

struct GreetingStickerCache {
    hello: Option<Vec<api::StickerHit>>,
    hello_inflight: bool,
    packs: HashMap<i64, Vec<api::StickerHit>>,
    packs_inflight: HashSet<i64>,
}

impl GreetingStickerCache {
    fn new() -> Self {
        Self {
            hello: None,
            hello_inflight: false,
            packs: HashMap::new(),
            packs_inflight: HashSet::new(),
        }
    }

    fn clear(&mut self) {
        self.hello = None;
        self.hello_inflight = false;
        self.packs.clear();
        self.packs_inflight.clear();
    }
}

fn greeting_cache() -> &'static RwLock<GreetingStickerCache> {
    static CACHE: OnceLock<RwLock<GreetingStickerCache>> = OnceLock::new();
    CACHE.get_or_init(|| RwLock::new(GreetingStickerCache::new()))
}

/// Xoá cache ZInstant hydrate + greeting stickers (gọi khi đăng xuất, cùng với
/// `link_preview::clear_link_cache()`).
pub fn clear_rich_caches() {
    if let Ok(mut h) = hydrate_cache().write() {
        h.clear();
    }
    if let Ok(mut g) = greeting_cache().write() {
        g.clear();
    }
}

fn resolve_hydrated_rich(
    store: &Entity<AppStore>,
    rich: &RichMessage,
    cache_salt: u64,
    cx: &mut App,
) -> (RichMessage, RichLoad) {
    let url = rich.data_url.trim();
    if url.is_empty() || rich.source == RichSource::ZinstantHtml {
        return (rich.clone(), RichLoad::Done);
    }
    let cache_key = format!("{url}#{cache_salt:x}");

    if let Ok(g) = hydrate_cache().read() {
        if let Some(res) = g.map.get(&cache_key) {
            return match res {
                Ok(hydrated) => (hydrated.clone(), RichLoad::Done),
                Err(()) => (rich.clone(), RichLoad::Failed),
            };
        }
    }

    let should_spawn = hydrate_cache()
        .write()
        .map(|mut g| !g.map.contains_key(&cache_key) && g.inflight.insert(cache_key.clone()))
        .unwrap_or(false);

    if should_spawn {
        let key = cache_key;
        let input = rich.clone();
        let weak = store.downgrade();
        cx.spawn(async move |cx: &mut AsyncApp| {
            let fetched = spawn_bg(async move { api::hydrate_rich(&input).await }).await;
            let entry = match fetched {
                Ok(Ok(v)) => Ok(v),
                _ => Err(()),
            };
            if let Ok(mut g) = hydrate_cache().write() {
                g.inflight.remove(&key);
                g.insert(key, entry);
            }
            let _ = weak.update(cx, |s, cx| {
                s.media_cache_rev = s.media_cache_rev.wrapping_add(1);
                cx.notify();
            });
        })
        .detach();
    }

    (rich.clone(), RichLoad::Pending)
}

pub fn ensure_greeting_stickers(store: &Entity<AppStore>, cat_id: i64, cx: &mut App) -> Vec<api::StickerHit> {
    let mut out = Vec::new();
    let (need_hello, need_pack) = {
        if let Ok(g) = greeting_cache().read() {
            if let Some(h) = &g.hello {
                out.extend(h.iter().cloned());
            }
            if cat_id > 0 {
                if let Some(p) = g.packs.get(&cat_id) {
                    out.extend(p.iter().cloned());
                }
            }
            (
                g.hello.is_none() && !g.hello_inflight,
                cat_id > 0 && !g.packs.contains_key(&cat_id) && !g.packs_inflight.contains(&cat_id),
            )
        } else {
            (false, false)
        }
    };

    if need_hello || need_pack {
        let mut spawn_hello = false;
        let mut spawn_pack = false;
        if let Ok(mut g) = greeting_cache().write() {
            if need_hello && g.hello.is_none() && !g.hello_inflight {
                g.hello_inflight = true;
                spawn_hello = true;
            }
            if need_pack && !g.packs.contains_key(&cat_id) && g.packs_inflight.insert(cat_id) {
                spawn_pack = true;
            }
        }
        if spawn_hello || spawn_pack {
            let weak = store.downgrade();
            cx.spawn(async move |cx: &mut AsyncApp| {
                let res = spawn_bg(async move {
                    let h = if spawn_hello {
                        Some(api::greeting_stickers().await)
                    } else {
                        None
                    };
                    let p = if spawn_pack {
                        Some(api::pack_stickers(cat_id).await.unwrap_or_default())
                    } else {
                        None
                    };
                    (h, p)
                })
                .await;
                if let Ok((h_opt, p_opt)) = res {
                    if let Ok(mut g) = greeting_cache().write() {
                        if spawn_hello {
                            g.hello_inflight = false;
                            if let Some(h) = h_opt {
                                g.hello = Some(h);
                            }
                        }
                        if spawn_pack {
                            g.packs_inflight.remove(&cat_id);
                            if let Some(p) = p_opt {
                                g.packs.insert(cat_id, p);
                            }
                        }
                    }
                    let _ = weak.update(cx, |s, cx| {
                        s.media_cache_rev = s.media_cache_rev.wrapping_add(1);
                        cx.notify();
                    });
                }
            })
            .detach();
        }
    }

    out
}

fn seed_hash(s: &str) -> u64 {
    let mut h = DefaultHasher::new();
    s.hash(&mut h);
    h.finish()
}

fn is_nav_url(u: &str) -> bool {
    let t = u.trim();
    if t.is_empty() {
        return false;
    }
    if t.to_ascii_lowercase().starts_with("tel:") {
        return true;
    }
    !zalo_app::rich::is_static_asset_url(t)
}

// ---------------------------------------------------------------------------
// Tra cứu bản hydrate & chữ thuần
// ---------------------------------------------------------------------------

pub fn rich_msg_seed(msg: &api::Message, rich: &RichMessage) -> u64 {
    seed_hash(&format!("{}-{}-{}", msg.id, msg.ts, rich.title))
}

/// Đọc nhanh bản `RichMessage` đã hydrate từ cache (không kích mạng) để `chat.rs`/`rows.rs`
/// nhận diện thẻ tạo nhóm / thông báo nhóm ZInstant ngay sau khi hydrate xong.
pub fn peek_hydrated_rich_for_msg(msg: &api::Message, rich: &RichMessage) -> Option<RichMessage> {
    let url = rich.data_url.trim();
    if url.is_empty() || rich.source == RichSource::ZinstantHtml {
        return Some(rich.clone());
    }
    let cache_key = format!("{url}#{:x}", rich_msg_seed(msg, rich));
    hydrate_cache()
        .read()
        .ok()?
        .map
        .get(&cache_key)?
        .as_ref()
        .ok()
        .cloned()
}

/// Lấy bản `RichMessage` đã hydrate (và kích tải nền nếu chưa có trong cache) trước khi
/// quyết định bọc bubble chat hay render dạng thông báo/thẻ hệ thống căn giữa.
pub fn resolve_rich_for_msg(
    store: &Entity<AppStore>,
    msg: &api::Message,
    rich: &RichMessage,
    cx: &mut App,
) -> (RichMessage, bool) {
    let (view, load) = resolve_hydrated_rich(store, rich, rich_msg_seed(msg, rich), cx);
    (view, load == RichLoad::Pending)
}

/// Chữ thuần của tin OA / ZNS / ecard khi không vẽ thẻ: tiêu đề, phụ đề, đoạn văn, bảng `khóa: giá trị`,
/// thẻ con và nút điều hướng `http(s)` kèm liên kết (bấm được trong bong bóng chữ). Mỗi dòng chỉ xuất hiện một lần.
pub fn rich_plain_text(rich: &RichMessage) -> String {
    fn push_line(lines: &mut Vec<String>, raw: &str) {
        for part in raw.lines() {
            let t = part.trim();
            if t.is_empty() || t == "Thẻ Zalo" || t == "[Tin nhắn]" {
                continue;
            }
            if !lines.iter().any(|x| x == t) {
                lines.push(t.to_string());
            }
        }
    }
    fn is_web_url(u: &str) -> bool {
        let u = u.trim();
        (u.starts_with("https://") || u.starts_with("http://")) && is_nav_url(u)
    }

    let mut lines: Vec<String> = Vec::new();
    push_line(&mut lines, &rich.title);
    push_line(&mut lines, &rich.subtitle);
    for blk in &rich.blocks {
        match blk {
            RichBlock::Heading(i) | RichBlock::Paragraph(i) => push_line(&mut lines, &i.plain()),
            RichBlock::List(items) => {
                for it in items {
                    push_line(&mut lines, &it.plain());
                }
            }
            RichBlock::Table(rows) => {
                for (k, v) in rows {
                    let (k, v) = (k.trim(), v.trim());
                    match (k.is_empty(), v.is_empty()) {
                        (false, false) => push_line(&mut lines, &format!("{k}: {v}")),
                        (false, true) => push_line(&mut lines, k),
                        (true, false) => push_line(&mut lines, v),
                        (true, true) => {}
                    }
                }
            }
            RichBlock::Button { label, url, .. } if is_web_url(url) => {
                let (label, url) = (label.trim(), url.trim());
                if label.is_empty() {
                    push_line(&mut lines, url);
                } else {
                    push_line(&mut lines, &format!("{label}: {url}"));
                }
            }
            RichBlock::Button { .. } | RichBlock::Image { .. } => {}
        }
    }
    for card in &rich.cards {
        push_line(&mut lines, &card.title);
        push_line(&mut lines, &card.description);
        if is_web_url(&card.url) {
            push_line(&mut lines, &card.url);
        }
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use zalo_app::rich::{RichCard, RichInline};

    #[test]
    fn rich_plain_text_flattens_title_blocks_table_buttons_and_cards_without_duplicates() {
        let rich = RichMessage {
            title: "Thẻ Zalo".into(),
            subtitle: "Mã OTP của bạn là 123456".into(),
            blocks: vec![
                RichBlock::Paragraph(RichInline::from_text("Mã OTP của bạn là 123456")),
                RichBlock::Heading(RichInline::from_text("Đơn hàng #88")),
                RichBlock::Table(vec![
                    ("Tổng tiền".into(), "250.000đ".into()),
                    ("Ghi chú".into(), "".into()),
                ]),
                RichBlock::Image { url: "https://img.example/a.png".into(), alt: String::new() },
                RichBlock::Button {
                    label: "Xem chi tiết".into(),
                    url: "https://shop.example/o/88".into(),
                    action: String::new(),
                },
                RichBlock::Button {
                    label: "Gọi tổng đài".into(),
                    url: "tel:1900".into(),
                    action: String::new(),
                },
                RichBlock::Button {
                    label: "Thu hồi".into(),
                    url: String::new(),
                    action: "recall".into(),
                },
            ],
            cards: vec![RichCard {
                title: "Ưu đãi tháng 12".into(),
                description: String::new(),
                url: "https://shop.example/sale".into(),
                image: "https://img.example/b.png".into(),
            }],
            ..Default::default()
        };
        assert_eq!(
            rich_plain_text(&rich),
            "Mã OTP của bạn là 123456\nĐơn hàng #88\nTổng tiền: 250.000đ\nGhi chú\n\
             Xem chi tiết: https://shop.example/o/88\nƯu đãi tháng 12\nhttps://shop.example/sale"
        );
    }

    #[test]
    fn rich_plain_text_is_empty_when_only_metadata() {
        assert_eq!(rich_plain_text(&RichMessage::default()), "");
        let only_placeholder = RichMessage { title: "Thẻ Zalo".into(), ..Default::default() };
        assert_eq!(rich_plain_text(&only_placeholder), "");
    }
}
