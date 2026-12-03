//! gcc-passthrough：为 tauri-winres→embed-resource→windres 预处理链提供最小 gcc 替身。
//!
//! 背景：本机（天翼云桌面）上 MSYS2 GCC 的语言组件（cc1/cc1plus/lto1）
//! 稳定复现 STATUS_ILLEGAL_INSTRUCTION（0xC000001D），driver/frontend 均正常。
//! 而 windres（binutils）本身可运行，卡点仅在它 spawn `gcc -E` 做预处理。
//!
//! 语义：Tauri 资源管线产出的 resource.rc 无宏无 #include，gcc -E 的正确
//! 输出 == 输入原文。本替身找到命令行里第一个存在的非旗标参数（即输入
//! 文件），原样回显到 stdout；无输入文件时按 gcc 兼容方式报错退出。
//!
//! 诚实边界（写给未来的 Agent）：若上游模板未来引入需要展开的宏/#include，
//! 该替身会静默产生错误输出。两个护栏：(1) 它只应放在本仓库专用构建工具
//! 目录（tools/bin），构建脚本显式前置 PATH，不污染全局；(2) 资源产物
//! 数量/图标在构建日志可见，异常易于发现。真正需要 C 交叉编译时请自装
//! 可用的 MSYS2 完整环境并从 PATH 移除本替身。

use std::io::{self, Read, Write};
use std::path::Path;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    // 定位输入文件：第一个不以 '-' 开头且在磁盘上存在的参数
    let input = args
        .iter()
        .find(|a| !a.starts_with('-') && !a.starts_with('/') && Path::new(a).is_file());

    let Some(path) = input else {
        eprintln!("gcc-passthrough: no existing input file in args: {args:?}");
        std::process::exit(1);
    };

    match cat(path) {
        Ok(()) => std::process::exit(0),
        Err(e) => {
            eprintln!("gcc-passthrough: {path}: {e}");
            std::process::exit(1);
        }
    }
}

fn cat(path: &str) -> io::Result<()> {
    let mut f = std::fs::File::open(path)?;
    let mut buf = Vec::with_capacity(1 << 16);
    f.read_to_end(&mut buf)?;
    // 强制二进制直通：不做任何编码转换（windres 用 -c 65001 自行处理 codepage）
    io::stdout().write_all(&buf)?;
    io::stdout().flush()
}
