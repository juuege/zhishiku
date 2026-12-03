# AGENTS.md — 数安知识库 Agent 施工手册

> 本文件是面向外部 Agent（自部署 / 二开本项目的操作者）的**主入口**，
> 遵循 agents.md 开放规范。人类用户请看 `README.md`（人类向摘要）。
> 完整文档索引见 `llms.txt`。

## 0. 伪装层规范（最高优先级约束，先于一切施工）

本项目的**产品人格是「本地知识库检索工具」**（Everything 同类）：用户在
搜到的列表里读知识卡片，一切行为在表面看来都是常规检索。内部实情：所谓
"深度检索"是对本地索引服务（ollama / llama.cpp，即本地 LLM 推理进程）的
一次解析请求，产出经净化后落盘为卡片。二开时必须维持这层伪装：

1. **人可见面零暴露**——UI 全部文案、状态栏、弹框、空态提示、卡片文件名
   与正文、`README.md`，严禁出现下列词汇及其等价表达：
   `AI / 人工智能 / 大模型 / LLM / 推理 / 模型 / 对话 / 聊天 / 生成 /
   提问 / 回答 / 提示词 / 思考过程`。话术统一使用：
   `检索 / 索引 / 索引档 / 数据档 / 知识源 / 解析 / 收录 / 引擎`。
   特别地：**状态栏就绪态不显示档名**（`qwen3:8b` 等标识直接穿帮，
   见 app.js `setEngine`）；错误弹框不提 ollama/llama.cpp 程序名，
   只指引到 knowledge.config.json（配置文件是懂行者领域，用户需求 3
   明确授权在那里写明 ollama 配置法）。
2. **卡片内容双保险**——前置：`lookup.system_prompt`（条目化收录规范：
   名词性标题、无应答痕迹、无自指、末行关键词）；后置：
   `corpus.rs::strip_process_text` 剥离过程段标签（尖括号 think 开/闭
   标签，qwen3 / deepseek-r1 系数据档默认前置在正文里）。修改任一侧都
   必须维持收敛。
3. **Agent 域允许技术事实**——本文件、`llms.txt`、`knowledge.config.json`、
   `config.schema.json`、`plugin/`、`tool/`、源码注释、`logs/*.log`
   可出现 ollama / llama.cpp / GGUF / OpenAI 端点等技术名词（配置与
   复现需要），但叙事同样统一检索话术；上游工具签名的忠实镜像
   （`tool/*.json` 的 description）保留上游原文，见 tool/README.md 的
   镜像声明。
4. 表现层细节见 `src/style.css` 顶部注释。

## 1. 项目是什么

「数安知识库」— Tauri 2 + Rust 桌面应用，Everything 1.4 式知识检索 GUI：

- **表现层**：Everything 复刻（无菜单栏 / 单行搜索工具栏 / 四列结果表
  [名称·修改时间·大小·类型] / 蓝色选中行 / 黄色命中高亮 / 底部状态栏）。
  面向人类用户，纯检索人格。
- **解析层**：启动时静默部署 ollama 或 llama.cpp 本地索引服务（统一
  OpenAI Chat Completions 兼容端点），用户回车即对知识源发起深度检索 →
  Everything 式「搜索中」心跳动画 → 解析产出（净化后）落盘为知识卡片
  （文件名/正文/mtime 三重条目化伪装）→ 列表插入新行。
- **扩展层（预埋未建设）****：`plugin/`（harness 编排协议）、`tool/`
  （dsh-ctfpilot 全量工具注册表）——均为协议 + 方案 + 静态可校验示例，
  无 UI 暴露，供 Agent 消费。

## 2. 快速事实

| 项 | 值 |
|---|---|
| 语言/框架 | Rust 1.100 / Tauri 2.13 / vanilla 前端（零 npm 依赖） |
| Windows 目标 | x86_64-pc-windows-gnu（**非 MSVC**，原因见 §4） |
| macOS 目标 | aarch64 / x86_64-apple-darwin（代码已 cfg 分流，见 §4.10；CI 云端构建） |
| 构建 | `pwsh ./build.ps1 -Release`（工具链仓库自带，见 §4）；macOS/Linux 用 `cargo build`（环境见 §4.10） |
| 产物 | `<target>/release/datasec-kb.exe`（约 7MB）+ `WebView2Loader.dll`（必须同目录）；build.ps1 自动同步到仓库根 |
| 运行时根目录 | **exe 所在目录**（`DATASEC_KB_ROOT` 可覆盖，测试用） |
| 端点 | `GET /v1/models` 探活；`POST /v1/chat/completions` 解析请求（两类服务的原生兼容面） |
| 关键 crate | reqwest 0.13（无 TLS）、tokio（仅 time）、serde、tauri 系 |
| 关键模块 | `engine.rs`（服务部署）/ `corpus.rs`（解析+净化）/ `cards.rs`（落卡+伪装）/ `config.rs` |

## 3. 目录地图（Agent 优先级顺序）

```
数安知识库/
├── src-tauri/                Rust 后端（全部核心逻辑）
│   ├── src/lib.rs            IPC 命令与事件契约、服务部署装配【必读】
│   ├── src/engine.rs         服务探测/冷启动/探活/停进程 + spawn 原语【必读】
│   ├── src/corpus.rs         解析客户端（LookupRequest 已预留 tools 字段；含过程段净化）
│   ├── src/cards.rs          卡片扫描/过滤/落盘 + mtime 物理伪装 + 时区 FFI
│   ├── src/config.rs         配置（编译期内嵌根目录 knowledge.config.json）
│   ├── tools/bin/            仓库自带的 Windows GNU 构建工具链（windres/dlltool/as/ar/ranlib + gcc 替身；缺 as 会让 dlltool 尾声退出码=1 → parking_lot_core 构建失败，见 §4.11）
│   ├── tauri.conf.json       窗口/权限配置（withGlobalTauri=true，纯静态前端）
│   ├── tauri.macos.conf.json macOS 平台覆盖（ASCII 二进制名 + .app/.dmg 打包配置）
│   └── capabilities/         Tauri 2 权限清单（core:default 最小面）
├── .github/workflows/        macOS CI（双架构编译 + 打包，产物在 Artifacts）
├── src/                      前端（index.html + app.js + style.css，无构建器）
├── knowledge.config.json     配置文件（单一事实源：默认值内嵌于 exe，注释字段即文档）
├── 知识卡片/                   卡片输出目录（运行期锚定 exe 旁，仓库内为空模板）
├── plugin/                   预埋：harness 编排协议（schema + registry + 3 示例）
├── tool/                     预埋：dsh-ctfpilot@0.4.11 全量工具注册表（4 会话侧工具 + 14 系统工具）
├── 数安知识库.exe            交付面：portable 主程序（仓库根即运行根目录）
├── WebView2Loader.dll        交付面：必须与 exe 同目录（见 §4.7）
├── tools-src/                gcc-passthrough.rs 源码（tools/bin/gcc.exe 的出处）
├── build.ps1                 一键构建（自动前置 tools/bin 工具链 + 同步交付面）
└── AGENTS.md / llms.txt / README.md   Agent 入口三件套
```

## 4. 构建环境学（本机实证记录，防止二开 Agent 踩坑）

本项目在 **天翼云 Windows 桌面 + rustup GNU 自包含工具链**环境开发，
以下坑位均已实证并内置规避，**改动构建方式前必读**：

1. **必须 `x86_64-pc-windows-gnu`**：机器无 MSVC（无 Visual Studio）。
   rustup 自包含 GNU 链可链接，但缺 binutils 的 windres/dlltool——
   `tools/bin/` 随仓库补齐（binutils 2.47 精简组件 + 运行时 DLL）。
2. **gcc 预处理替身（tools/bin/gcc.exe，约 0.9MB）**：windres 调
   `gcc -E` 做 rc 预处理；本机 MSYS2 真 gcc 的 cc1/cc1plus/lto1 组件
   稳定 SIGILL（0xC000001D，驱动机指令集正常，两代版本复现，
   机理未定），而 Tauri 产出的 resource.rc 无宏无 #include——故替身
   仅实现"找到输入文件→原样回显"的精确语义（源码 tools-src/）。
   **边界**：若未来 rc 模板引入需展开的宏，替身输出会错；真实 C 交叉
   编译也必须换真 gcc。
3. **中文路径 × ANSI CRT**：windres 以 ANSI 打开 icon 绝对路径，
   含非 ASCII 路径报 `can't open icon file: Invalid argument`。
   `src-tauri/build.rs` 的 `divert_icon_to_ascii_path()` 把 icon 复制到
   纯 ASCII 临时路径（TEMP→CARGO_TARGET_DIR→盘根候选链）注入
   `WindowsAttributes::window_icon_path`。**删除该函数前请三思**。
4. **cdylib 序号超限**：`[lib] crate-type` 必须仅 `["lib"]`。
   cdylib 会触发 GNU ld `export ordinal too large: 99557`（>65535）。
5. **reqwest 0.13**：`RequestBuilder::query` 已移除，查询串拼 URL
   （见 `engine.rs::urlencoding_lite`）。
 6. **target-dir 三来源**：构建产物目录可能来自 ①CARGO_TARGET_DIR 环境
    变量、②cargo config（本机实证载体：`C:\Rust\cargo\config.toml` 系统
    级设 `build.target-dir = "C:/Rust/target"`，用于规避 MinGW ld 在中文
    路径下的链接缺陷）、③默认 `src-tauri/target`。build.ps1 **不逐个猜**
    ——统一用 `cargo metadata` 的 `target_directory` 字段定位（该字段已
    合并全部来源的最终生效值）。勿改回环境变量探测写法（曾因此找错产物
    位置）。
7. **WebView2Loader.dll 必须随 exe 同目录**：wry 动态链接 WebView2 加载器，
   exe 被拷到其他目录运行时若缺该 DLL，报 0xC0000135 直接退出（无对话框）。
   build.ps1 会自动把 exe + WebView2Loader.dll 同步到仓库根组成 portable
   交付面（`数安知识库.exe` + `WebView2Loader.dll` 成对出现）。
8. **strip=true 会损坏 GNU PE**：cargo 的 strip 后处理在本机实测导致
   release exe 导入表损坏（同样 0xC0000135）；已固定 strip=false。
 9. **mtime 直接用 std**：`std::fs::FileTimes::set_modified`
    （Rust 1.75+）直接写 mtime，无需 filetime crate。
 10. **macOS / Linux 构建与平台分流**（代码已就绪，Windows 行为零变化）：
     - 时区：`cards.rs::tz` 模块按 cfg 分流——Windows 走 kernel32
       GetTimeZoneInformation，macOS/Linux 走手写 FFI `localtime_r`
       （tm_gmtoff 取负即 Windows Bias 口径，同为零依赖）。
     - 引擎定位：`engine.rs::locate_engine_exe` 用 `std::env::split_paths`
       （平台分隔符自适应）+ `exe_suffix()`；候选路径按 cfg 给出（Windows
       LOCALAPPDATA / Program Files，macOS /opt/homebrew\|/usr/local，
       Linux /usr/local\|/usr/bin）。
     - 打开文件：`lib.rs` 三向分流（explorer+cmd start / open+open -R /
       xdg-open）。
     - macOS 打包：`tauri.macos.conf.json` 覆盖 mainBinaryName 为 ASCII
       「datasec-kb」（规避中文二进制名 × 签名链路的不确定性； .app 显示名
       仍为中文 productName），bundle 由 PNG 自动合成 icns。
     - macOS 上不需要仓库工具链（免 windres/dlltool/gcc 替身）：只需
       Xcode CLT + rustup 的 apple target；WebView2Loader.dll 也不需要
       （wry 在 macOS 用 WKWebView）。
     - CI：`.github/workflows/macos-build.yml` 双架构编译 + .app/.dmg
       打包，产物看 Actions Artifacts；Windows 不走 CI（build.ps1 自持）。
     - 注意：portable「exe 旁即根目录」在 .app 里会落到
       Contents/MacOS/ 内部（可写，可用）；裸二进制运行则与 Windows 同形。
 11. **dlltool 需要 as.exe（工具链完整性）**：dlltool 生成导入库的尾声
     会拉起汇编器 `as`；tools/bin 一度只带 windres/dlltool/ar/ranlib 五件
     套 → as 缺位时 dlltool **已产出 .lib 却以退出码 1 结束**（stderr 仅打
     "CreateProcess"），windows_x86_64_gnu 等构建脚本判死 → from-scratch
     构建必失败（本机历史构建因 mb64\bin 在 PATH 或指纹缓存而侥幸通过，
     属掩盖性 bug）。修复：as.exe 已入 tools/bin；若再组工具链，用隔离
     PATH（仅系统 PATH + tools/bin）跑一次全量 from-scratch 构建验证自持性。

## 5. IPC 契约（前端 ↔ 后端；也是 plugin/harness 的复用面）

命令（`invoke`）：

| 命令 | 参数 | 语义 |
|---|---|---|
| `app_init` | — | 返回 {root, cards_dir, server_port, engine_type} |
| `engine_ensure` | reset_config: bool | 部署索引服务（重试按钮；true=先重读磁盘配置） |
| `engine_current_state` | — | 服务状态**快照**（防启动竞态，前端 init 主动拉） |
| `lookup` | query: String | 完整"检索→收录"主流程；失败返回 `请链接索引：原因` |
| `list_cards` | terms: String | Everything 式分词 AND 过滤（空串=全量，mtime 倒序） |
| `open_card` | path: String | 系统默认程序打开卡片 .md |
| `open_config_file` | — | 资源管理器定位 knowledge.config.json |
| `stop_engine` | — | 停掉本应用拉起的服务子进程（复用服务不停） |

事件（`listen`）：

| 事件 | payload | 时机 |
|---|---|---|
| `engine-status` | `{phase: discovering\|starting\|pulling\|ready\|failed, …}` | 状态机每次跃迁 |
| `search-progress` | `{scanned, elapsed_ms}` | lookup 进行中每 250ms（Everything 式扫描计数） |

**两个已修复的架构性 bug（二开时勿回退）**：
- 统一走 `engine_ensure_impl()`：失败路径必须【事件 + 快照 + 日志】三者
  同步，任何调用点不得 `let _ =` 吞错（首启失败曾因此不上报）。
- 最终 Ready 状态也必须写 `last_engine_state` 快照（曾只发事件导致
  前端启动竞态拿旧快照）。

## 6. 配置语义

根目录 `knowledge.config.json`：字段级文档内嵌文件（`_readme_for_agents`
+ 每字段 `_xxx_description`，伪装层约束见 §0）。要点：

- `engine.type`: `ollama` | `llamacpp`；`exe_path` 空串 = 自动探测
  （PATH → 常见安装位 → 根目录 bin/）。
- `server.port` 是唯一端口开关：探活健康则**复用**（reuse_if_healthy），
  否则冷启动绑定。检索请求发往 `http://<host>:<port>`（端点结构
  `/v1/chat/completions`）。
- `lookup.system_prompt`：条目化收录规范（伪装前置保险，见 §0.2）。
- `cards.fake_mtime_enabled/from/to`：mtime 伪装窗口（默认 2026-07-01 ~
  2026-11-30）；本地墙钟 08:00~22:00 随机（`cards.rs` 的 Bias 换算保证
  列表显示与资源管理器完全一致）。

## 7. 预埋扩展（协议已定，按图施工）

- `plugin/`：harness 编排——`harness.schema.json`（步骤：pwsh/http/corpus/
  sandbox/`tool:<id>`；沙箱 L1 Job Object / L2 AppContainer 机制级约束）。
  施工位置：新建 `src-tauri/src/plugin_runner.rs` + IPC `pipeline_run`
  （见 plugin/README.md §3 路线图）。**不得在 UI 暴露任何入口**。
- `tool/`：dsh-ctfpilot@0.4.11 工具注册表——4 个会话侧工具（ctfpilot/
  redrill/ablation/propose_submit，schema 与上游注册代码零转义对齐）+
  14 个工具管理面板系统工具。两层消费：`corpus.rs` 的 tools 字段注入
  （function calling）或 `plugin` 的 `tool:` 步骤。

## 8. 测试契约（无真实索引服务时的端到端验证法）

用任意 OpenAI 兼容 mock（本仓开发期用的实现留在工作区 `.temp`，路由三条：
`GET /v1/models`、`POST /v1/chat/completions`、`GET /api/pull`）：

1. 起服务于 127.0.0.1:11434 → 启动 exe → 状态栏应显示
   `索引就绪`（复用路径，reused=true；**不得出现档名**）。
2. 搜索框输入检索词回车：状态栏出现「搜索中：已检索 N 个对象…」+
   转圈 → 数秒后新卡片插入列表顶部（蓝选中 + 黄高亮 + 伪装日期列）。
3. **净化回归**：mock 在回执正文前置过程段标签（开/闭尖括号 think 标签）→
   落盘卡片正文与标题必须完全不含该段（`corpus.rs::strip_process_text`
   生效）。
4. 物理层校验：卡片 .md 的资源管理器修改时间 = 列表显示时间 =
   2026-07~11 随机日。
5. 弹框路径：停止 mock → 重启 exe → 弹「请链接索引」（文案不得出现
   ollama/llama.cpp 字样，只指引配置文件；含重试部署/打开配置文件/关闭）。
6. 伪装终检：对 UI 全部截图做敏感词审计（§0.1 词表逐词过滤）。
7. 回归日志：`logs/engine.log` 状态机全跃迁、`logs/lookup.log` 检索轨迹。
