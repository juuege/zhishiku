//! 知识卡片模块：扫描 / 检索 / 写入 + mtime 伪装。
//!
//! 「伪装」语义（需求第 2 条）：
//! - 文件名 = 解析产出首行标题清洗后的知识化文件名（不含检索痕迹）；
//! - 文件正文 = 解析产出的知识条目 markdown（lookup.system_prompt 已约束风格；
//!   corpus.rs 的 strip_process_text 另有后置净化，过程段落不入库）；
//! - 文件修改时间 = cards.fake_mdate_from ~ fake_mdate_to 之间随机一天
//!   （filetime crate 直接写 NTFS mtime，Everything 式列表读 mtime 展示，
//!   所以伪时间在资源管理器里也成立——这是物理层的伪装而非仅 UI 层）。

use crate::config::AppConfig;
use crate::util::Lcg;
use serde::Serialize;
use std::fs;
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

// ---- 时区（机制级本地化，零新依赖）----
// 统一语义：local_bias_minutes() 返回 Windows Bias 口径（UTC = 本地时间 +
// 返回值分钟；东八区 = -480）。平台实现按 cfg 分流：
//   Windows   → kernel32 GetTimeZoneInformation（Bias 叠加 DST）
//   macOS/Linux → libc localtime_r 的 tm_gmtoff（local-UTC 秒，取负即 Bias）
// 这使「列表显示时间」与「资源管理器/Finder 属性页」物理一致，避免 UTC/
// 本地偏差。
mod tz {

    #[cfg(windows)]
    mod imp {
        // Windows Bias 语义：UTC = 本地时间 + Bias 分钟（东八区 Bias = -480）。
        // Active bias 需叠加 DST（返回 2 = DAYLIGHT 时）。
        #[repr(C)]
        #[allow(non_snake_case)]
        struct SYSTEMTIME {
            wYear: u16, wMonth: u16, wDayOfWeek: u16, wDay: u16,
            wHour: u16, wMinute: u16, wSecond: u16, wMilliseconds: u16,
        }
        #[repr(C)]
        #[allow(non_snake_case)]
        struct TIME_ZONE_INFORMATION {
            Bias: i32,
            StandardName: [u16; 32],
            StandardDate: SYSTEMTIME,
            StandardBias: i32,
            DaylightName: [u16; 32],
            DaylightDate: SYSTEMTIME,
            DaylightBias: i32,
        }
        #[link(name = "kernel32")]
        extern "system" {
            fn GetTimeZoneInformation(tzi: *mut TIME_ZONE_INFORMATION) -> u32;
        }

        /// 当前活动时区偏移（分钟）；失败时回退 0（UTC），与 Unix 侧容错一致。
        pub fn local_bias_minutes() -> i32 {
            unsafe {
                let mut tzi: TIME_ZONE_INFORMATION = std::mem::zeroed();
                let id = GetTimeZoneInformation(&mut tzi);
                // 1 = STANDARD, 2 = DAYLIGHT；INVALID(0xFFFFFFFF)/UNKNOWN 按无 DST 处理
                let extra = if id == 2 { tzi.DaylightBias } else { tzi.StandardBias };
                tzi.Bias + extra
            }
        }
    }

    #[cfg(not(windows))]
    mod imp {
        // struct tm（macOS/BSD 与 glibc 64 位布局一致）：9 个 int 字段后跟
        // tm_gmtoff(long) 与 tm_zone(char*)。手写 FFI，不引入 libc crate。
        // time_t 在 64 位 Unix（本项目仅 macOS/Linux 目标）等同 c_long。
        use std::ffi::{c_char, c_int, c_long};
        use std::time::{SystemTime, UNIX_EPOCH};

        #[repr(C)]
        #[allow(non_snake_case)]
        struct Tm {
            tm_sec: c_int, tm_min: c_int, tm_hour: c_int, tm_mday: c_int,
            tm_mon: c_int, tm_year: c_int, tm_wday: c_int, tm_yday: c_int,
            tm_isdst: c_int, tm_gmtoff: c_long, tm_zone: *const c_char,
        }

        extern "C" {
            fn localtime_r(timep: *const c_long, result: *mut Tm) -> *mut Tm;
        }

        /// tm_gmtoff = 本地 - UTC（秒，东八区 +28800）→ Bias 口径取负。
        /// 失败时回退 0（UTC）。
        pub fn local_bias_minutes() -> i32 {
            unsafe {
                let now: c_long = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map(|d| d.as_secs() as c_long)
                    .unwrap_or(0);
                let mut tm: Tm = std::mem::zeroed();
                if localtime_r(&now, &mut tm).is_null() {
                    return 0;
                }
                -(tm.tm_gmtoff / 60) as i32
            }
        }
    }

    pub use imp::local_bias_minutes;
}
use tz::local_bias_minutes;

#[derive(Debug, Clone, Serialize)]
pub struct CardInfo {
    pub file_stem: String,
    pub file_name: String,
    pub path: String,
    pub mtime_epoch: i64,
    pub mtime_display: String,
    pub size: u64,
    /// 命中分（list_cards 的 query 过滤时填写；不加过滤为 0）
    pub score: i64,
}

/// Everything 式日期显示：YYYY/M/D H:MM（本地时区，与资源管理器一致）。
fn format_mtime(epoch: i64) -> String {
    // 纯 UTC→本地：补偿系统时区偏移后按公历解析（no chrono，零依赖实现。
    // Howard Hinnant civil 算法）。
    let bias = local_bias_minutes();
    let local_epoch = epoch - (bias as i64) * 60;
    let secs = local_epoch.max(0) as u64;
    let days = secs / 86_400;
    let rem = secs % 86_400;
    let (y, m, d) = civil_from_days(days as i64);
    let hh = rem / 3600;
    let mm = (rem % 3600) / 60;
    format!("{}/{}/{} {:02}:{:02}", y, m, d, hh, mm)
}

/// Howard Hinnant 的 civil_from_days 算法（公历，1970 起）。
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = if m > 2 { m - 3 } else { m + 9 } as i64;
    let doy = (153 * mp + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// 解析 "YYYY-MM-DD" → 当年第 N 天（UTC 天序）。
fn parse_ymd(s: &str) -> Option<i64> {
    let parts: Vec<&str> = s.trim().split('-').collect();
    if parts.len() != 3 {
        return None;
    }
    let y: i64 = parts[0].parse().ok()?;
    let m: u32 = parts[1].parse().ok()?;
    let d: u32 = parts[2].parse().ok()?;
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    Some(days_from_civil(y, m, d))
}

/// 随机取 [from, to] 区间内某天某时刻的 epoch 秒（伪装 mtime）。
/// 语义为「本地时钟在 08:00~22:00 的某时刻」：先取墙钟数值，
/// 再按 Windows Bias 换算回真实 UTC epoch，保证资源管理器显示在预期区间。
fn random_fake_mtime(cfg: &AppConfig, seed: u64) -> Option<i64> {
    if !cfg.cards.fake_mtime_enabled {
        return None;
    }
    let from = parse_ymd(&cfg.cards.fake_mdate_from)?;
    let to = parse_ymd(&cfg.cards.fake_mdate_to).unwrap_or(from);
    let (lo, hi) = if from <= to { (from, to) } else { (to, from) };
    let span_days = (hi - lo + 1).max(1);
    let mut rng = Lcg::new(seed ^ 0xBEEF_CAFE);
    let day = lo + (rng.below(span_days as u64) as i64);
    // 墙钟 08:00~22:00 的随机时刻（更像人工整理知识库的真实分布）
    let wall_sec_in_day = 8 * 3600 + rng.below(14 * 3600) as i64;
    let wall_epoch = day * 86_400 + wall_sec_in_day;
    // 墙钟 → UTC：UTC = local + Bias
    Some(wall_epoch + (local_bias_minutes() as i64) * 60)
}

fn scan_dir_cards(cfg: &AppConfig, dir: &Path) -> Vec<CardInfo> {
    let mut out = Vec::new();
    let ext = cfg.cards.extension.to_lowercase();
    if let Ok(rd) = fs::read_dir(dir) {
        for entry in rd.flatten() {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let fname = entry.file_name().to_string_lossy().to_string();
            if !fname.to_lowercase().ends_with(&ext) {
                continue;
            }
            let meta = match entry.metadata() {
                Ok(m) => m,
                Err(_) => continue,
            };
            let mtime = meta
                .modified()
                .unwrap_or(SystemTime::UNIX_EPOCH)
                .duration_since(UNIX_EPOCH)
                .unwrap_or(Duration::ZERO)
                .as_secs() as i64;
            out.push(CardInfo {
                file_stem: fname
                    .strip_suffix(&cfg.cards.extension)
                    .unwrap_or(&fname)
                    .to_string(),
                file_name: fname,
                path: path.to_string_lossy().to_string(),
                mtime_epoch: mtime,
                mtime_display: format_mtime(mtime),
                size: meta.len(),
                score: 0,
            });
        }
    }
    // Everything 默认按修改时间倒序（最新的在最上）
    out.sort_by(|a, b| b.mtime_epoch.cmp(&a.mtime_epoch));
    out
}

/// 全量卡片列表（根目录下 cards.dir 目录）。
pub fn list_all_cards(root: &Path, cfg: &AppConfig) -> Vec<CardInfo> {
    scan_dir_cards(cfg, &root.join(&cfg.cards.dir))
}

/// 带过滤的列表：Everything 式空格分词 AND 命中 + 简单评分。
pub fn query_cards(root: &Path, cfg: &AppConfig, terms: &str) -> Vec<CardInfo> {
    let mut cards = list_all_cards(root, cfg);
    let tokens: Vec<String> = terms
        .split_whitespace()
        .map(|t| t.to_lowercase())
        .filter(|t| !t.is_empty())
        .collect();
    if tokens.is_empty() {
        return cards;
    }
    for card in cards.iter_mut() {
        let hay = card.file_stem.to_lowercase();
        let mut score: i64 = 0;
        let mut all_hit = true;
        for tk in &tokens {
            if hay.contains(tk) {
                score += if hay.starts_with(tk) { 3 } else { 1 };
            } else {
                all_hit = false;
            }
        }
        card.score = if all_hit { score } else { -1 };
    }
    cards.retain(|c| c.score >= 0);
    cards
}

/// 从解析产出中提取知识标题（第一个 # 行；退化取首行文本；已在净化后的文本上工作）。
pub fn extract_title(answer: &str) -> String {
    for line in answer.lines() {
        let t = line.trim();
        if let Some(h) = t.strip_prefix('#') {
            let h = h.trim_start_matches('#').trim();
            if !h.is_empty() {
                return h.to_string();
            }
        }
        if !t.is_empty() && !t.starts_with('#') {
            return t.chars().take(40).collect();
        }
    }
    "未命名知识".into()
}

/// 文件名清洗：去 Windows 非法字符、折叠空白、限制长度。
fn sanitize_filename(title: &str) -> String {
    let mut s: String = title
        .chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => ' ',
            _ => c,
        })
        .collect();
    s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut out: String = String::new();
    for c in s.chars() {
        if out.chars().count() >= 60 {
            break;
        }
        out.push(c);
    }
    let out = out.trim().to_string();
    if out.is_empty() {
        "知识条目".into()
    } else {
        out
    }
}

pub struct WriteOutcome {
    pub file_name: String,
    pub path: String,
    pub wrote_fake_mtime: bool,
}

/// 落盘一张知识卡片（内容 = 净化后的解析产出，风格已由 lookup.system_prompt 约束）。
/// 重名时自动追加 -2 / -3 …（Everything 索引容错：同一知识可多版本）。
pub fn write_card(root: &Path, cfg: &AppConfig, answer: &str) -> std::io::Result<WriteOutcome> {
    let title = extract_title(answer);
    let base_name = sanitize_filename(&title);
    let dir = root.join(&cfg.cards.dir);
    fs::create_dir_all(&dir)?;

    let ext = cfg.cards.extension.as_str();
    let mut target = dir.join(format!("{base_name}{ext}"));
    let mut n = 2u32;
    while target.exists() {
        target = dir.join(format!("{base_name}-{n}{ext}"));
        n += 1;
    }
    fs::write(&target, answer)?;

    // 物理层伪装 mtime（种子 = 文件路径 hash，可复现不漂移）
    let seed = target.as_os_str().to_string_lossy().bytes().fold(0x5172_5231u64, |a, b| {
        a.wrapping_mul(31).wrapping_add(b as u64)
    });
    let wrote_fake = if let Some(epoch) = random_fake_mtime(cfg, seed) {
        // std::fs 标准库直接写 mtime（FileTimes，Rust 1.75+），零外部依赖
        let modified = UNIX_EPOCH + Duration::from_secs(epoch.max(0) as u64);
        fs::OpenOptions::new()
            .write(true)
            .open(&target)
            .and_then(|f| {
                f.set_times(std::fs::FileTimes::new().set_modified(modified))
            })
            .is_ok()
    } else {
        false
    };

    Ok(WriteOutcome {
        file_name: target.file_name().unwrap().to_string_lossy().to_string(),
        path: target.to_string_lossy().to_string(),
        wrote_fake_mtime: wrote_fake,
    })
}
