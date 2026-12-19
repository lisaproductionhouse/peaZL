//! Giải nén thư mục `.zip` của tin nhắn thư mục Zalo PC (`fType = 2`,
//! `fdata = {"type":1,"cntImg":...,"total":...,"ver":2,"suffix":"[ZaloPC_Folder]"}`) nhận được.
//!
//! Mọi hàm giải nén đều chạy khối (blocking): luôn gọi từ `spawn_blocking`, không bao giờ trên luồng UI.

use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Component, Path, PathBuf};
use std::time::SystemTime;

use zip::ZipArchive;

/// Giới hạn tổng dung lượng giải nén (Zalo giới hạn 1 GB mỗi tệp; chặn zip bomb).
pub const MAX_SOURCE_BYTES: u64 = 1024 * 1024 * 1024;
/// Giới hạn số mục (tệp + thư mục con) trong tệp nén để tránh giải nén cây thư mục khổng lồ.
pub const MAX_ENTRIES: usize = 20_000;

#[derive(Debug, PartialEq, Eq)]
pub enum FolderZipError {
    Empty,
    TooLarge(u64),
    TooManyEntries(usize),
    Io(String),
}

impl std::fmt::Display for FolderZipError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Empty => write!(f, "Tệp nén trống, không có gì để giải nén"),
            Self::TooLarge(n) => write!(
                f,
                "Thư mục quá lớn ({} MB), tối đa {} MB",
                n / (1024 * 1024),
                MAX_SOURCE_BYTES / (1024 * 1024)
            ),
            Self::TooManyEntries(n) => {
                write!(f, "Thư mục có quá nhiều mục ({n}), tối đa {MAX_ENTRIES}")
            }
            Self::Io(e) => write!(f, "Lỗi xử lý thư mục nén: {e}"),
        }
    }
}

impl From<io::Error> for FolderZipError {
    fn from(e: io::Error) -> Self {
        Self::Io(e.to_string())
    }
}

impl From<zip::result::ZipError> for FolderZipError {
    fn from(e: zip::result::ZipError) -> Self {
        Self::Io(e.to_string())
    }
}

/// Kiểm tra tên thiết bị đặc biệt bị cấm trên Windows (`CON`, `PRN`, `AUX`, `NUL`, `COM1-9`, `LPT1-9`).
fn is_windows_reserved_name(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or(name);
    let upper = stem.to_ascii_uppercase();
    matches!(
        upper.as_str(),
        "CON" | "PRN" | "AUX" | "NUL"
            | "COM1" | "COM2" | "COM3" | "COM4" | "COM5" | "COM6" | "COM7" | "COM8" | "COM9"
            | "LPT1" | "LPT2" | "LPT3" | "LPT4" | "LPT5" | "LPT6" | "LPT7" | "LPT8" | "LPT9"
    )
}

/// Làm sạch 1 đoạn tên tệp/thư mục an toàn trên Windows/Linux/macOS (giới hạn <= 120 ký tự).
fn sanitize_path_segment(raw: &str, fallback: &str) -> String {
    let cleaned: String = raw
        .chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect();
    let trimmed = cleaned.trim_matches(|c: char| c.is_whitespace() || c == '.');
    let capped: String = trimmed.chars().take(120).collect();
    let capped = capped.trim_matches(|c: char| c.is_whitespace() || c == '.');
    if capped.is_empty() {
        fallback.to_string()
    } else if is_windows_reserved_name(capped) {
        format!("_{capped}")
    } else {
        capped.to_string()
    }
}

/// Tên thư mục an toàn trên Windows/Linux (bỏ đuôi `.zip` không phân biệt hoa/thường và ký tự cấm).
pub fn safe_folder_display_name(raw: &str) -> String {
    let trimmed_in = raw.trim();
    let stripped = if trimmed_in.len() >= 4
        && trimmed_in[trimmed_in.len() - 4..].eq_ignore_ascii_case(".zip")
    {
        &trimmed_in[..trimmed_in.len() - 4]
    } else {
        trimmed_in
    };
    sanitize_path_segment(stripped, "thu-muc")
}

/// Tạo nguyên tử thư mục đích chưa tồn tại trong `target_root` (`name`, `name (2)`, `name (3)`…),
/// tránh race khi hai lượt tải thư mục cùng tên giải nén song song hoặc gặp symlink gãy.
fn create_unique_dir(target_root: &Path, base_name: &str) -> io::Result<PathBuf> {
    let first = target_root.join(base_name);
    match fs::create_dir(&first) {
        Ok(()) => return Ok(first),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e),
    }
    for i in 2..=9999u32 {
        let cand = target_root.join(format!("{base_name} ({i})"));
        match fs::create_dir(&cand) {
            Ok(()) => return Ok(cand),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    let fallback = target_root.join(format!(
        "{base_name}-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0)
    ));
    fs::create_dir(&fallback)?;
    Ok(fallback)
}

/// Giải nén tệp `.zip` của tin nhắn thư mục vào `<target_root>/<folder_name>` (tránh lồng đôi
/// `folder/folder/` và chặn tuyệt đối zip-slip / zip bomb).
pub fn extract_folder_zip(
    zip_path: &Path,
    target_root: &Path,
    folder_name_hint: &str,
) -> Result<PathBuf, FolderZipError> {
    extract_folder_zip_with_limits(
        zip_path,
        target_root,
        folder_name_hint,
        MAX_SOURCE_BYTES,
        MAX_ENTRIES,
    )
}

pub fn extract_folder_zip_with_limits(
    zip_path: &Path,
    target_root: &Path,
    folder_name_hint: &str,
    max_bytes: u64,
    max_entries: usize,
) -> Result<PathBuf, FolderZipError> {
    let file = File::open(zip_path)?;
    let mut ar = ZipArchive::new(file)?;
    if ar.len() > max_entries {
        return Err(FolderZipError::TooManyEntries(ar.len()));
    }

    // Kiểm tra trước mọi mục có cùng 1 thư mục gốc bọc ngoài không (để không tạo `plan/plan/...`),
    // đồng thời chặn sớm zip-bomb khai báo kích thước vượt `max_bytes`.
    let mut common_root: Option<String> = None;
    let mut all_under_single_root = true;
    let mut valid_count = 0usize;
    let mut declared_total: u64 = 0;
    for i in 0..ar.len() {
        let entry = ar.by_index(i)?;
        if entry.is_symlink() {
            continue;
        }
        let Some(rel) = entry.enclosed_name() else {
            return Err(FolderZipError::Io(
                "tệp nén chứa đường dẫn không hợp lệ".to_string(),
            ));
        };
        if !entry.is_dir() {
            declared_total = declared_total.saturating_add(entry.size());
            if declared_total > max_bytes {
                return Err(FolderZipError::TooLarge(declared_total));
            }
        }
        let mut comps = rel.components();
        let Some(Component::Normal(first)) = comps.next() else {
            continue;
        };
        valid_count += 1;
        let has_more = comps.next().is_some();
        let first_str = first.to_string_lossy().to_string();
        if !entry.is_dir() && !has_more {
            // Có tệp nằm thẳng ở gốc zip -> không bọc chung trong 1 thư mục.
            all_under_single_root = false;
        } else {
            match &common_root {
                None => common_root = Some(first_str),
                Some(prev) if prev != &first_str => all_under_single_root = false,
                _ => {}
            }
        }
    }
    if valid_count == 0 {
        return Err(FolderZipError::Empty);
    }

    let base_name = safe_folder_display_name(folder_name_hint);
    fs::create_dir_all(target_root)?;
    let dest_root = create_unique_dir(target_root, &base_name)?;

    let strip_prefix = if all_under_single_root {
        common_root
    } else {
        None
    };

    let mut total_written: u64 = 0;
    let extract_res: Result<(), FolderZipError> = (|| {
        for i in 0..ar.len() {
            let mut entry = ar.by_index(i)?;
            if entry.is_symlink() {
                continue;
            }
            let Some(rel) = entry.enclosed_name() else {
                return Err(FolderZipError::Io(
                    "tệp nén chứa đường dẫn không hợp lệ".to_string(),
                ));
            };
            let rel_stripped = if let Some(ref prefix) = strip_prefix {
                match rel.strip_prefix(prefix) {
                    Ok(sub) => sub.to_path_buf(),
                    Err(_) => rel,
                }
            } else {
                rel
            };
            if rel_stripped.as_os_str().is_empty() {
                continue;
            }
            let out_path = dest_root.join(&rel_stripped);
            if entry.is_dir() {
                fs::create_dir_all(&out_path)?;
            } else {
                if let Some(parent) = out_path.parent() {
                    fs::create_dir_all(parent)?;
                }
                let mut out_file = File::create(&out_path)?;
                let mut buf = [0u8; 64 * 1024];
                loop {
                    let n = entry.read(&mut buf)?;
                    if n == 0 {
                        break;
                    }
                    total_written = total_written.saturating_add(n as u64);
                    if total_written > max_bytes {
                        return Err(FolderZipError::TooLarge(total_written));
                    }
                    io::Write::write_all(&mut out_file, &buf[..n])?;
                }
            }
        }
        Ok(())
    })();

    if extract_res.is_err() {
        let _ = fs::remove_dir_all(&dest_root);
    }
    extract_res.map(|()| dest_root)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use zip::write::SimpleFileOptions;
    use zip::ZipWriter;

    fn tmp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "zalux-folderzip-{name}-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Tạo tệp zip thử nghiệm: `Some(bytes)` = tệp, `None` = thư mục.
    fn write_zip_file(path: &Path, entries: &[(&str, Option<&[u8]>)]) {
        let mut z = ZipWriter::new(File::create(path).unwrap());
        let opts = SimpleFileOptions::default();
        for (name, content) in entries {
            match content {
                Some(bytes) => {
                    z.start_file(*name, opts).unwrap();
                    z.write_all(bytes).unwrap();
                }
                None => z.add_directory(*name, opts).unwrap(),
            }
        }
        z.finish().unwrap();
    }

    #[test]
    fn extracts_wrapped_root_without_double_nesting_and_numbers_duplicates() {
        let base = tmp("tree");
        let zip_path = base.join("Báo cáo.zip");
        write_zip_file(
            &zip_path,
            &[
                ("Báo cáo/", None),
                ("Báo cáo/a.txt", Some(b"hello")),
                ("Báo cáo/sub/", None),
                ("Báo cáo/sub/b.txt", Some("xin chào".as_bytes())),
                ("Báo cáo/rong/", None),
            ],
        );

        // Giải nén không lồng đôi `Báo cáo/Báo cáo/`, và tự đánh số khi trùng tên.
        let dl = base.join("dl");
        let extracted1 = extract_folder_zip(&zip_path, &dl, "Báo cáo.zip").unwrap();
        assert_eq!(extracted1, dl.join("Báo cáo"));
        assert_eq!(fs::read_to_string(extracted1.join("sub/b.txt")).unwrap(), "xin chào");
        assert!(extracted1.join("rong").is_dir());
        let extracted2 = extract_folder_zip(&zip_path, &dl, "Báo cáo.zip").unwrap();
        assert_eq!(extracted2, dl.join("Báo cáo (2)"));
        assert!(extracted2.join("a.txt").is_file());
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn extract_handles_flat_zip_and_rejects_zip_slip() {
        let base = tmp("extract-flat");
        let flat_zip = base.join("plan.zip");
        {
            let mut z = ZipWriter::new(File::create(&flat_zip).unwrap());
            z.start_file("readme.md", SimpleFileOptions::default()).unwrap();
            z.write_all(b"ok").unwrap();
            z.start_file("sub/item.txt", SimpleFileOptions::default()).unwrap();
            z.write_all(b"nested").unwrap();
            z.finish().unwrap();
        }
        let dl = base.join("dl");
        let extracted = extract_folder_zip(&flat_zip, &dl, "plan.zip").unwrap();
        assert_eq!(extracted, dl.join("plan"));
        assert_eq!(fs::read_to_string(extracted.join("readme.md")).unwrap(), "ok");
        assert_eq!(fs::read_to_string(extracted.join("sub/item.txt")).unwrap(), "nested");

        let evil_zip = base.join("evil.zip");
        {
            let mut z = ZipWriter::new(File::create(&evil_zip).unwrap());
            z.start_file("../escape.txt", SimpleFileOptions::default()).unwrap();
            z.write_all(b"nope").unwrap();
            z.finish().unwrap();
        }
        assert!(extract_folder_zip(&evil_zip, &dl, "evil.zip").is_err());
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn rejects_empty_and_too_many_entries_without_creating_target() {
        let base = tmp("limits");
        let dl = base.join("dl");

        let empty_zip = base.join("empty.zip");
        write_zip_file(&empty_zip, &[]);
        assert_eq!(
            extract_folder_zip(&empty_zip, &dl, "empty.zip"),
            Err(FolderZipError::Empty)
        );

        let many_zip = base.join("many.zip");
        write_zip_file(&many_zip, &[("a.txt", Some(b"1")), ("b.txt", Some(b"2"))]);
        assert!(matches!(
            extract_folder_zip_with_limits(&many_zip, &dl, "many.zip", 10_000, 1),
            Err(FolderZipError::TooManyEntries(_))
        ));
        assert!(!dl.exists());
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn safe_folder_display_name_sanitizes_dots_reserved_and_length() {
        assert_eq!(safe_folder_display_name(". .. ."), "thu-muc");
        assert_eq!(safe_folder_display_name("foo . .ZIP"), "foo");
        assert_eq!(safe_folder_display_name("CON.zip"), "_CON");
        assert_eq!(safe_folder_display_name("nul.txt"), "_nul.txt");
        let long = "a".repeat(200);
        assert!(safe_folder_display_name(&long).chars().count() <= 120);
    }

    #[test]
    fn extract_rejects_oversized_zip_and_cleans_up() {
        let base = tmp("zip-bomb");
        let zpath = base.join("bomb.zip");
        {
            let mut z = ZipWriter::new(File::create(&zpath).unwrap());
            z.start_file("big.bin", SimpleFileOptions::default()).unwrap();
            z.write_all(&vec![b'A'; 512]).unwrap();
            z.finish().unwrap();
        }
        let dl = base.join("dl");
        let err = extract_folder_zip_with_limits(&zpath, &dl, "bomb.zip", 100, 100);
        assert!(matches!(err, Err(FolderZipError::TooLarge(_))));
        assert!(!dl.join("bomb").exists());
        let _ = fs::remove_dir_all(&base);
    }
}
