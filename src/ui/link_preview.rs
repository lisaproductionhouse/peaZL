//! Xem trước liên kết (`parselink`) trong bong bóng chat: `extract_first_url`, `is_meet_url`,
//! `render_link_preview_card` và bộ nhớ đệm metadata.
//!
//! Tách khỏi `rich.rs` (thẻ OA / ZInstant / Greeting Ecard) để việc gỡ thẻ OA không ảnh hưởng
//! xem trước liên kết. Nội dung các hàm giữ nguyên.

use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, HashSet, VecDeque};
use std::hash::{Hash, Hasher};
use std::sync::{OnceLock, RwLock};

use gpui::prelude::*;
use gpui::{
    AnyElement, App, AsyncApp, ElementId, Entity, FontWeight, MouseButton, SharedString, div, px,
};

use crate::api;
use crate::app::{AppStore, spawn_bg};
use crate::i18n::t;
use crate::ui::common::render_async_img;
use crate::ui::icons::{IconKind, icon};
use crate::ui::theme::{Palette, hex, hexa};

fn seed_hash(s: &str) -> u64 {
    let mut h = DefaultHasher::new();
    s.hash(&mut h);
    h.finish()
}

// ---------------------------------------------------------------------------
// Link preview trong tin text thuần / bubble link (https, meet.google.com...)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
pub struct LinkMeta {
    pub title: String,
    pub desc: String,
    pub image: String,
    pub host: String,
}

const LINK_CACHE_MAX: usize = 256;

struct LinkCache {
    map: HashMap<String, Option<LinkMeta>>,
    order: VecDeque<String>,
    inflight: HashSet<String>,
}

impl LinkCache {
    fn new() -> Self {
        Self {
            map: HashMap::new(),
            order: VecDeque::new(),
            inflight: HashSet::new(),
        }
    }

    fn get(&self, url: &str) -> Option<Option<LinkMeta>> {
        self.map.get(url).cloned()
    }

    fn insert(&mut self, url: String, meta: Option<LinkMeta>) {
        if self.map.contains_key(&url) {
            self.map.insert(url, meta);
            return;
        }
        while self.map.len() >= LINK_CACHE_MAX {
            if let Some(old) = self.order.pop_front() {
                self.map.remove(&old);
            } else {
                self.map.clear();
                break;
            }
        }
        self.order.push_back(url.clone());
        self.map.insert(url, meta);
    }

    fn clear(&mut self) {
        self.map.clear();
        self.order.clear();
        self.inflight.clear();
    }
}

fn link_cache() -> &'static RwLock<LinkCache> {
    static CACHE: OnceLock<RwLock<LinkCache>> = OnceLock::new();
    CACHE.get_or_init(|| RwLock::new(LinkCache::new()))
}

/// Xoá cache xem trước liên kết (gọi khi đăng xuất). Cache ZInstant hydrate + greeting stickers
/// xoá riêng bằng `rich::clear_rich_caches()`.
pub fn clear_link_cache() {
    if let Ok(mut c) = link_cache().write() {
        c.clear();
    }
}

/// URL đầu tiên trong text thuần (`http://` / `https://`) — cắt dấu câu đuôi.
pub fn extract_first_url(text: &str) -> Option<String> {
    let hay = text.as_bytes();
    let mut i = 0usize;
    while i < hay.len() {
        let (scheme_len, matched) = if hay[i..].starts_with(b"https://") {
            (8usize, true)
        } else if hay[i..].starts_with(b"http://") {
            (7usize, true)
        } else {
            (0usize, false)
        };
        if !matched {
            i += 1;
            while i < hay.len() && (hay[i] & 0b1100_0000) == 0b1000_0000 {
                i += 1;
            }
            continue;
        }
        let start = i;
        i += scheme_len;
        while i < hay.len() {
            let ch = text[i..].chars().next().unwrap();
            if ch.is_whitespace() || matches!(ch, ')' | '>' | '"' | '<' | ']') {
                break;
            }
            i += ch.len_utf8();
        }
        let mut end = i;
        while end > start
            && matches!(
                text[..end].chars().next_back().unwrap_or(' '),
                '.' | ',' | ';' | ':'
            )
        {
            end -= 1;
        }
        let url = &text[start..end];
        if url.len() > scheme_len + 3 {
            return Some(url.to_string());
        }
        i = end.max(start + scheme_len);
    }
    None
}

/// Link họp trực tuyến (Google Meet / Zavi) → nhãn "Tham gia họp".
pub fn is_meet_url(url: &str) -> bool {
    let low = url.to_ascii_lowercase();
    low.contains("meet.google.com") || low.contains("zavi.") || low.contains("/zv/")
}

fn host_of(url: &str) -> String {
    url.trim_start_matches("https://")
        .trim_start_matches("http://")
        .split('/')
        .next()
        .unwrap_or("")
        .to_string()
}

fn meta_from_parse(v: &serde_json::Value) -> Option<LinkMeta> {
    let data = v.get("data").unwrap_or(v);
    if !data.is_object() {
        return None;
    }
    let pick_str = |keys: &[&str]| -> String {
        keys.iter()
            .find_map(|k| {
                data.get(k)
                    .and_then(|x| x.as_str())
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
            })
            .unwrap_or_default()
    };
    let title = pick_str(&["title", "name"]);
    let desc = pick_str(&["description", "desc", "subtitle"]);
    let image = pick_str(&["image", "thumb", "thumbnail", "logo", "icon"]);
    let host = {
        let h = pick_str(&["host", "domain"]);
        if h.is_empty() {
            host_of(&pick_str(&["url", "link"]))
        } else {
            h
        }
    };
    if title.is_empty() && desc.is_empty() && image.is_empty() {
        return None;
    }
    Some(LinkMeta {
        title,
        desc,
        image,
        host,
    })
}

fn lookup_or_fetch_link_meta(store: &Entity<AppStore>, url: &str, cx: &mut App) -> Option<LinkMeta> {
    if let Ok(g) = link_cache().read() {
        if let Some(cached) = g.get(url) {
            return cached;
        }
    }
    let should_fetch = link_cache()
        .write()
        .map(|mut g| !g.map.contains_key(url) && g.inflight.insert(url.to_string()))
        .unwrap_or(false);
    if should_fetch {
        let u_bg = url.to_string();
        let u_key = url.to_string();
        let weak = store.downgrade();
        cx.spawn(async move |cx: &mut AsyncApp| {
            let fetched = spawn_bg(async move {
                match api::parse_link_preview(&u_bg).await {
                    Ok(v) => meta_from_parse(&v),
                    Err(_) => None,
                }
            })
            .await
            .ok()
            .flatten();
            if let Ok(mut g) = link_cache().write() {
                g.inflight.remove(&u_key);
                g.insert(u_key, fetched);
            }
            let _ = weak.update(cx, |s, cx| {
                s.media_cache_rev = s.media_cache_rev.wrapping_add(1);
                cx.notify();
            });
        })
        .detach();
    }
    None
}

/// Dựng thẻ xem trước liên kết (`parselink` + Google Meet badge) bấm mở trình duyệt ngoài.
pub fn render_link_preview_card(
    store: &Entity<AppStore>,
    url: &str,
    fallback_title: Option<&str>,
    fallback_desc: Option<&str>,
    fallback_thumb: Option<&str>,
    pal: Palette,
    cx: &mut App,
) -> AnyElement {
    let lang = store.read(cx).lang();
    let is_meet = is_meet_url(url);
    let fb_title = fallback_title.map(str::trim).filter(|s| !s.is_empty());
    let fb_desc = fallback_desc.map(str::trim).filter(|s| !s.is_empty());
    let fb_thumb = fallback_thumb.map(str::trim).filter(|s| !s.is_empty());
    // Nếu Zalo `recommened.link` đã cấp sẵn tiêu đề kèm ảnh hoặc mô tả (vd. MoMo Quỹ, GitLab MR...)
    // thì hiển thị ngay (không bị parselink 403/trễ ghi đè hay trống mất nội dung).
    let meta = if fb_title.is_some() && (fb_thumb.is_some() || fb_desc.is_some()) {
        None
    } else {
        lookup_or_fetch_link_meta(store, url, cx)
    };

    let (title, desc, image, host) = match meta {
        Some(m) => (
            if m.title.is_empty() {
                fb_title.map(str::to_string).unwrap_or_else(|| host_of(url))
            } else {
                m.title
            },
            if m.desc.is_empty() {
                fb_desc.unwrap_or("").to_string()
            } else {
                m.desc
            },
            if m.image.is_empty() {
                fb_thumb.unwrap_or("").to_string()
            } else {
                m.image
            },
            if m.host.is_empty() {
                host_of(url)
            } else {
                m.host
            },
        ),
        None => (
            fb_title
                .map(str::to_string)
                .unwrap_or_else(|| {
                    if is_meet {
                        "Google Meet".to_string()
                    } else {
                        host_of(url)
                    }
                }),
            fb_desc
                .map(str::to_string)
                .unwrap_or_else(|| {
                    if is_meet {
                        t(
                            lang,
                            "Nhấn để mở liên kết họp ngoài trình duyệt",
                            "Click to open meeting link in browser",
                        )
                        .to_string()
                    } else {
                        String::new()
                    }
                }),
            fb_thumb.unwrap_or("").to_string(),
            host_of(url),
        ),
    };

    let open_label = if is_meet {
        t(lang, "Tham gia họp", "Join meeting")
    } else {
        t(lang, "Mở liên kết", "Open link")
    };
    let open_url = url.to_string();
    let seed = seed_hash(url);

    // UI chuẩn chat.zalo.me (khớp ảnh mẫu người dùng gửi):
    // banner bo góc 10px đầy chiều rộng bong bóng → tiêu đề đậm → mô tả gọn 2 dòng → domain xanh.
    let card_w = 340.0_f32;
    let mut card = div()
        .id(ElementId::Name(SharedString::from(format!(
            "link-prev-{seed:x}"
        ))))
        .w(px(card_w))
        .max_w_full()
        .min_w(px(0.0))
        .overflow_hidden()
        .mt(px(6.0))
        .cursor_pointer()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(move |_, _, cx| {
            cx.stop_propagation();
            crate::app::open_external(&open_url);
        })
        .flex()
        .flex_col()
        .gap(px(6.0));

    if !image.is_empty() {
        let banner_h = if let Some(hit) =
            crate::ui::common::request_image_for_store(store, &image, 640, 0, cx)
        {
            let sz = hit.size(0);
            let nw = (sz.width.0 as f32).max(1.0);
            let nh = (sz.height.0 as f32).max(1.0);
            ((card_w * nh) / nw).clamp(146.0, 200.0)
        } else {
            180.0
        };
        card = card.child(
            div()
                .w_full()
                .h(px(banner_h))
                .rounded(px(10.0))
                .overflow_hidden()
                .bg(pal.surface2)
                .border_1()
                .border_color(pal.line_soft)
                .child(render_async_img(
                    store, &image, 640, 0, card_w, banner_h, 10.0, pal, cx,
                )),
        );
    }

    let mut body = div().w_full().min_w(px(0.0)).flex().flex_col().gap(px(3.0));
    body = body.child(
        div()
            .w_full()
            .min_w(px(0.0))
            .text_size(px(14.0))
            .font_weight(FontWeight::BOLD)
            .line_height(px(19.0))
            .text_color(pal.text)
            .child(title),
    );
    if !desc.is_empty() {
        let short_desc = if desc.chars().count() > 118 {
            let cut: String = desc.chars().take(117).collect();
            format!("{}…", cut.trim_end())
        } else {
            desc
        };
        body = body.child(
            div()
                .w_full()
                .min_w(px(0.0))
                .text_size(px(12.5))
                .text_color(pal.muted)
                .line_height(px(17.5))
                .child(short_desc),
        );
    }
    if !host.is_empty() {
        body = body.child(
            div()
                .pt(px(1.0))
                .text_size(px(12.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(if is_meet { hex(0x22c55e) } else { pal.accent_fg })
                .truncate()
                .child(host),
        );
    }
    if is_meet {
        body = body.child(
            div()
                .mt(px(4.0))
                .px(px(10.0))
                .py(px(5.0))
                .rounded(px(8.0))
                .bg(hexa(0x22c55e, 0.14))
                .border_1()
                .border_color(hexa(0x22c55e, 0.34))
                .flex()
                .items_center()
                .justify_center()
                .gap(px(6.0))
                .text_size(px(12.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(hex(0x22c55e))
                .child(icon(IconKind::ExternalLink, 12.0, hex(0x22c55e)))
                .child(open_label),
        );
    }

    card.child(body).into_any_element()
}

#[cfg(test)]
mod link_preview_tests {
    use super::{extract_first_url, is_meet_url};

    #[test]
    fn tach_url_dau_tien_trong_text() {
        assert_eq!(
            extract_first_url("họp nhé https://meet.google.com/abc-defg-hij lúc 3h"),
            Some("https://meet.google.com/abc-defg-hij".into())
        );
        assert_eq!(
            extract_first_url("xem https://example.com/a."),
            Some("https://example.com/a".into())
        );
        assert_eq!(extract_first_url("không có link"), None);
        assert_eq!(extract_first_url("http://"), None);
    }

    #[test]
    fn meet_link_nhan_dien() {
        assert!(is_meet_url("https://meet.google.com/abc-defg-hij"));
        assert!(!is_meet_url("https://example.com/hop-ngay-mai"));
    }

    #[test]
    fn link_cache_bounded_and_clearable() {
        let mut cache = super::LinkCache::new();
        for i in 0..(super::LINK_CACHE_MAX + 20) {
            cache.insert(format!("https://example.com/{i}"), None);
        }
        assert_eq!(cache.map.len(), super::LINK_CACHE_MAX);
        assert!(cache.get("https://example.com/0").is_none());
        assert!(
            cache
                .get(&format!("https://example.com/{}", super::LINK_CACHE_MAX + 19))
                .is_some()
        );
    }
}
