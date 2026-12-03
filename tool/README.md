# tool/ — 工具注册表（预埋方案，未建设）

> **状态：PRE-SEED（只留方案）**。本目录是工具的单一事实源（SSOT），
> 主程序运行时尚未消费它。目标读者：外部 Agent。
> 契约文件：[`tool.schema.json`](./tool.schema.json)（条目结构）、
> [`registry.json`](./registry.json)（索引）。
>
> **镜像声明（伪装层规范 AGENTS.md §0 的约定）**：四个 model_tool 条目
> （ctfpilot / redrill / ablation / propose_submit）的 description 与
> input_schema 是上游运行时签名的忠实镜像，保留上游原文以保运行时对齐；
> 本目录内的叙事文字一律使用项目检索话术。

## 1. 内容范围（需求 5 的精确对齐）

保存 **dsh-ctfpilot 插件（用户 DSH 桌面端已安装实例，版本 0.4.11）**
「工具管理」相关的全部工具，分两层：

| 层 | 文件 | 内容 |
|---|---|---|
| 会话侧工具（model_tool：DSH 会话 `ctx.tools.register` 注册，会话内可调用） | `ctfpilot.json` `redrill.json` `ablation.json` `propose_submit.json` | 4 个工具：输入/输出 JSON Schema 从上游注册代码**原样搬运**，附用法样例、错误语义表、机制注记 |
| 系统工具（工具管理面板 TOOLS 常量，健康快检/装/更/卸对象） | `dsh-ctfpilot/panel-tools.json` | 14 项：id/探测命令/安装路径候选/choco·winget·pip 三通道命令 + 每项详细使用说明 |

## 2. 两层消费契约（为什么这些文件长这样）

1. **喂会话解析端（function calling）**：`corpus.rs::LookupRequest` 已预留
   OpenAI `tools` / `tool_choice` 字段位。未来把 `registry.json` 的
   model_tool 条目 input_schema 注入请求，本地解析服务即可在会话检索中
   调用 ctfpilot 等工具——与「知识卡片」收录流程共用同一条解析通道，
   零新增协议。
2. **喂编排（plugin harness）**：`plugin/harness.schema.json` 的
   `tool:<id>` 步骤按本注册表解析并调度。条目结构与 schema 约定使
   两层消费读到的是同一份定义（无第二事实源）。

## 3. 升级流程（二开 Agent 操作手册）

1. 定位上游：DSH 安装实例
   `~/.dsh/profiles/desktop/node_modules/dsh-ctfpilot/lib/index.js`
   （或 GitHub `juuege/ctf-agent` 的 `ctfpilot/dsh-plugin`，注意本地版本
   可能领先已推送版本）；
2. 提取会话侧工具：`ctx.tools.register({...})` 块的 `name / description /
   parameters / output.schema` 字段——原样搬运不转写；
3. 提取系统工具：`const TOOLS = [...]` 常量的全部字段；
4. 更新对应 JSON 的 `origin.snapshot_date` 与本文件表格数字；
5. 校验：全部条目必须通过 `tool.schema.json`。

## 4. 快照事实（对齐核对用）

- 快照源：dsh-ctfpilot **0.4.11**（2026-12-01 交付；README 含该版本章节；
  上游 GitHub main 分支截至快照日仅推送到 0.4.10——ablation 工具条目
  仅存在于本机安装实例，此差异已在条目 origin 中标注）；
- 会话侧工具（model_tool）4 个 = `ctfpilot`、`redrill`、`ablation`、`propose_submit`
  （与上游 0.4.11 的 verify 系列测试钉死的工具数一致）；
- 系统工具 14 个 = 面板 `TOOLS` 常量全量（含 MCP 类 1 项）；
- 面板语义：14 项并行探针、30s TTL 快照缓存、install-all 单会话串行安装
  （详见 `panel-tools.json` 顶部 `_readme_for_agents`）。
