//! 数安知识库 — build script。
//!
//! 核心职责：调用 tauri_build 前处理「中文工作区路径 × windres ANSI fopen」
//! 的兼容性问题——详见下方 `divert_icon_to_ascii_path`。
//!
//! 给二开 Agent 的环境学说明（本机已实证）：
//! 1. Windows GNU 工具链（x86_64-pc-windows-gnu，self-contained）编译 Tauri 需要
//!    PATH 上有 windres.exe（资源编译）与 dlltool.exe（windows crate 的 .def→.a）。
//!    本机从 MSYS2 镜像取 binutils 2.47 放在 C:\mb64\bin（随仓库 tools/bin 交付
//!    精简版），构建时前置 PATH 即可。
//! 2. MSYS2 windres 会 spawn `gcc -E` 做 rc 预处理，且 gcc 调 cc1 的场景在本机
//!    （天翼云桌面）无法运行（cc1/cc1plus/lto1 稳定 SIGILL，驱动程序正常）。
//!    Tauri 产出的 resource.rc 无宏无 #include，故 tools/bin/gcc.exe 用 rustc
//!    编译的 passthrough 替身（找到输入文件 → 原样回显），语义精确等价。
//! 3. windres 以 ANSI 打开 icon 绝对路径：路径含非 ASCII（本仓库位于中文目录
//!    内）时报 EINVAL「can't open icon file」。因此构建时把 icon 复制到纯
//!    ASCII 临时路径（优先 TEMP，回退 CARGO_TARGET_DIR），用
//!    `WindowsAttributes::window_icon_path` 注入。

use std::path::{Path, PathBuf};

fn main() {
    let attrs = divert_icon_to_ascii_path(Path::new("icons/icon.ico"))
        .map(|icon| {
            println!("cargo:rerun-if-changed=icons/icon.ico");
            tauri_build::Attributes::new().windows_attributes(
                tauri_build::WindowsAttributes::new().window_icon_path(icon),
            )
        })
        .unwrap_or_default();

    tauri_build::try_build(attrs).expect("failed to run tauri build script");
}

/// icons/icon.ico（相对 src-tauri）→ 若其绝对路径含非 ASCII，复制一份到纯
/// ASCII 临时目录并把该路径交给 WindowsAttributes；否则返回 None（走默认）。
fn divert_icon_to_ascii_path(rel: &Path) -> Option<PathBuf> {
    let abs = std::fs::canonicalize(rel).ok()?;
    let abs_str = abs.to_string_lossy();
    if abs_str.is_ascii() {
        return None; // 路径本身干净，无需转投
    }

    // 候选目录：TEMP → CARGO_TARGET_DIR → 盘根临时目录。取第一个纯 ASCII 可写者。
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Ok(t) = std::env::var("TEMP") {
        candidates.push(PathBuf::from(t));
    }
    if let Ok(t) = std::env::var("CARGO_TARGET_DIR") {
        candidates.push(PathBuf::from(t));
    }
    if let Some(root) = abs.ancestors().nth(3).and_then(|p| p.ancestors().last()) {
        candidates.push(root.join(".datasec-kb-build"));
    }

    for dir in candidates {
        let dir_canon = dir.to_string_lossy();
        if !dir_canon.is_ascii() {
            continue;
        }
        let target_dir = dir.join("datasec-kb-build");
        if std::fs::create_dir_all(&target_dir).is_err() {
            continue;
        }
        let target = target_dir.join("icon.ico");
        if std::fs::copy(&abs, &target).is_err() {
            continue;
        }
        println!(
            "cargo:warning=icon diverted to ASCII path: {} -> {}",
            abs_str, target.display()
        );
        return Some(target);
    }
    None
}
