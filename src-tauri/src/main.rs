// 数安知识库 — Windows 入口。
// 二开说明：Tauri 2 将主要逻辑置于 lib.rs（供移动端/测试复用），main.rs 仅装配。
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    datasec_kb_lib::run();
}
