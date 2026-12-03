#!/usr/bin/env pwsh
<#
.SYNOPSIS
数安知识库一键构建脚本（供外部 Agent / CI 使用）。
.DESCRIPTION
定位：本项目面向 Windows GNU 工具链（x86_64-pc-windows-gnu），构建需要
PATH 上有 windres / dlltool / ar（tauri 资源编译 + windows crate 的 def
转换）。本脚本前置 src-tauri/tools/bin 里的精简工具链（仓库自带，10MB，
含 gcc 预处理替身），因此【无需安装 MSYS2】即可从源码完整构建。

环境要求（RustOnly 路线）：
  1. Rust GNU 工具链（rustup target x86_64-pc-windows-gnu），任一安装位置，
     由 RUSTUP_HOME/CARGO_HOME 或默认 PATH 解析；
  2. WebView2 运行时（Windows 11 自带；Server 需装 Evergreen Runtime）；
  3. 网络可达 crates.io（首次构建拉依赖）。

用法：
  pwsh ./build.ps1              # Debug 构建
  pwsh ./build.ps1 -Release     # Release 构建（LTO + size 优化，交付用）
  pwsh ./build.ps1 -Run         # Debug 构建后直接运行（root 目录取 exe 所在处）

产物：
  $env:CARGO_TARGET_DIR（未设时为 src-tauri/target）/debug|release/datasec-kb.exe
  注意：应用为 portable 模式——knowledge.config.json / 知识卡片/ / plugin/ /
  tool/ / logs/ 都锚定 exe 所在目录，首次运行自动自举。
#>
param(
    [switch]$Release,
    [switch]$Run
)

$ErrorActionPreference = 'Stop'
$root = $PSScriptRoot
$toolsBin = Join-Path $root 'src-tauri\tools\bin'

# ---- 工具链自检 ----
if (-not (Test-Path (Join-Path $toolsBin 'windres.exe'))) {
    throw "src-tauri/tools/bin 不完整（缺 windres.exe）——这是仓库自带构建工具链，请勿单独删除"
}
$env:Path = "$toolsBin;$env:Path"

# rustup 环境标准位（本机实测布局：C:\Rust；通用机器上默认 ~/.rustup ~/.cargo 亦可）
if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
    foreach ($cand in @('C:\Rust\cargo\bin')) {
        if (Test-Path (Join-Path $cand 'cargo.exe')) { $env:Path = "$cand;$env:Path"; break }
    }
}
cargo --version | Out-Null

# ---- 构建 ----
Push-Location (Join-Path $root 'src-tauri')
try {
    if ($Release) { cargo build --release } else { cargo build }
    if ($LASTEXITCODE -ne 0) { throw "cargo build 失败（exit $LASTEXITCODE）" }
} finally { Pop-Location }

# ---- 产物定位与部署面拼装 ----
# target-dir 有三个可能来源：$env:CARGO_TARGET_DIR、cargo config
# （本机 C:\Rust\cargo\config.toml 为规避 MinGW ld 中文路径链接缺陷，
# 系统级重定向到纯 ASCII 路径 C:/Rust/target）、默认 <project>/target。
# 不逐个猜——直接问 cargo：cargo metadata 的 target_directory 字段
# 已合并全部来源的最终生效值。
$metaJson = cargo metadata --format-version 1 --no-deps --manifest-path (Join-Path $root 'src-tauri\Cargo.toml')
if ($LASTEXITCODE -ne 0 -or -not $metaJson) { throw "cargo metadata 失败，无法定位 target 目录" }
$targetDir = ($metaJson | ConvertFrom-Json).target_directory
$profile = if ($Release) { 'release' } else { 'debug' }
$exe = Join-Path $targetDir "$profile\datasec-kb.exe"
if (-not (Test-Path $exe)) { throw "构建产物未找到：$exe" }
Write-Host "[build] OK -> $exe ($([math]::Round((Get-Item $exe).Length/1MB,1)) MB)"

# 便梯交付面：exe 必须与 WebView2Loader.dll 同目录（Tauri/wry 动态链接的
# WebView2 加载器；缺它时 exe 报 0xC0000135 直接退出）。把两者同步到仓库根
# 让根目录成为“即拷即用”的 portable 交付包。
$w2l = Join-Path $targetDir "$profile\WebView2Loader.dll"
if (Test-Path $w2l) {
    Copy-Item $exe (Join-Path $root '数安知识库.exe') -Force
    Copy-Item $w2l (Join-Path $root 'WebView2Loader.dll') -Force
    Write-Host "[deploy] portable 交付面已更新：$root\数安知识库.exe + WebView2Loader.dll"
} else {
    Write-Warning "[deploy] 未找到 $w2l（首次构建后请确认 webview2-com-sys 已产出）"
}

# ---- 可选运行 ----
if ($Run) {
    Write-Host '[build] 运行（根目录=exe 所在目录，配置与卡片刻由此自举）'
    & $exe
}
