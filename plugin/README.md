# plugin/ — Harness 编排（预埋方案，未建设）

> **状态：PRE-SEED（只留方案）**。本目录定义协议与示例，主程序尚未消费。
> 目标读者：外部 Agent（自部署 / 二开本项目的操作者）。
> 协作契约文件：[`harness.schema.json`](./harness.schema.json)（唯一权威规范）、
> 插件清单 [`registry.json`](./registry.json)、示例 [`examples/`](./examples/)。

## 1. 这是什么

「数安知识库」的 agent 化扩展层：把 **pwsh 子进程、HTTP 调用、本地知识源解析、
外部工具调用** 编排成可静态校验的 pipeline（JSON 文件），由主程序内置的
runner 执行。核心设计取向：

- **配置即代码的最小面**——只有顺序步骤 + `if` 条件跳过 + `${引用}` 数据流，
  刻意不做循环/函数/else 控制流（那是写代码而不是配管道）；
- **零 UI 暴露**——需求明确 harness 不在 UI 体现。执行入口只有两种：
  (a) Agent 直接调用未来暴露的 IPC `pipeline_run`；(b) CLI（同一 runner 模块，
  `数安知识库.exe --pipeline <id>`）；
- **机制级沙箱**——安全边界靠 Windows Job Object（L1）与 AppContainer（L2）
  物理约束，不依赖声明式纪律；
- **静态可验证**——pipeline 文件先过 JSON Schema 校验（步骤引用、工具 id、
  参数 schema 逐层核对），不通过即拒跑，运行期零猜。

## 2. 与既有代码的复用关系（预埋点清单）

主程序已建设并可直接复用的基建（避免未来 harness 重复造轮子）：

| 已有模块（src-tauri/src/） | harness 复用方式 |
|---|---|
| `engine.rs::spawn_headless` | `pwsh` / `sandbox` 步骤的进程原语（CREATE_NO_WINDOW + stdout/stderr 落盘 logs/） |
| `engine.rs::probe_once` | `http` 步骤与 `engine:ready` 前置检查 |
| `engine.rs::locate_engine_exe` | `requires: pwsh:7.4+` 等外置二进制定位（同一候选链思路） |
| `corpus.rs::resolve_lookup` | `corpus` 步骤直接复用；其 `LookupRequest` 已预留 `tools`/`tool_choice` 序列化位（OpenAI function-calling 结构），`tool:` 步骤即把 tool/registry.json 的 schema 塞进该字段交由本地解析服务调度，或由 runner 直接本地调度 |
| `config.rs::runtime_root` | `${root}` 内置变量的取值路径（含 `DATASEC_KB_ROOT` 覆盖，天然支持测试沙箱） |
| `lib.rs::append_log` | 执行轨迹落盘 `logs/pipeline.log`（Agent 诊断面） |

## 3. 启用路线（二开 Agent 的施工图）

1. 新建 `src-tauri/src/plugin_runner.rs`：解析 registry.json → 载入
   `plugin/*.pipeline.json` → schema 校验 → 顺序执行步骤（async，复用
   `tauri::async_runtime`），每步产出捕获值注入 `${ctx}`；
2. 挂 IPC 命令 `pipeline_run(id, vars)`（capabilities/default.json 加
   自定义权限）；CLI 入口读 `std::env::args`；
3. L1 Job Object 先行（`windows-sys` 已在依赖树）；L2 AppContainer 用
   `CreateAppContainerProfile` + `DeriveAppContainerSidFromAppContainerName`，
   仅在用户显式要求 `level: L2` 时启用的可选 feature；
4. 事件 `pipeline.<id>.step` 每步广播（复用 `Emitter`）——但**不渲染到 UI**
   （需求红线），仅写日志。

## 4. 沙箱分级语义（摘要）

| 级别 | 机制 | 默认策略 | 适用 |
|---|---|---|---|
| L1 | Job Object（内存上限、禁子进程、超时即杀整树） | net=loopback-only, fs 写限 logs/ | `pwsh` 步骤默认级 |
| L2 | AppContainer（零 ACL 起步，显式授权） | 同上 + 全隔离 SID | 不可信脚本（如下载的 exp） |

细节（字段级语义）见 `harness.schema.json` 的 `sandbox_policy` 定义。

## 5. 示例索引

| 文件 | 演示 |
|---|---|
| `examples/01-pwsh-probe.pipeline.json` | 最小 pwsh 步骤 + 输出捕获 + 条件跳过 |
| `examples/02-sandbox-pwsh.pipeline.json` | L2 沙箱 + 断网 + 白名单 ACL + 超时重试 |
| `examples/03-tool-chain.pipeline.json` | http→corpus→tool:ctfpilot 数据流编排 |
