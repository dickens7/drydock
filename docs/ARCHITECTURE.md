# Drydock 架构设计文档

> **项目定位**：面向 Windows 研发环境的高性能应用与 Unity Editor 启动器（Launcher），基于 Rust + `gpui-kit` 构建，支持内网 Samba (SMB) 与 HTTP/HTTPS 双源分发、官方安装包直接安装 Unity Editor 及模块、便携模式与按应用自选目录，以及 Launcher 安全自更新。

---

## 1. 设计目标与工程红线

1. **Windows 优先、逻辑跨平台可测**：Windows 原生能力（WNet/SMB、快捷方式、自更新、提权、注册表探测）隔离在 `drydock-win` 与 `drydock-helper` 中；核心状态机、清单解析与传输层可在 Linux 远程机与 CI 上完整跑单元测试与集成测试。
2. **UI 与业务彻底解耦**：`gpui-kit` 处于快速演进期，UI 层仅负责渲染视图和派发命令，不直接操作文件系统、Win32 API 或网络流。
3. **零脚本解释器红线（防杀软行为查杀）**：借鉴 `storytold/craft-launcher` 的 Windows 杀软实战教训，**严禁调用 `powershell.exe`、`cmd.exe`、`net.exe` 或任何隐藏脚本**来执行 SMB 连接、环境探测、提权安装或快捷方式修改；所有系统交互一律走纯 Win32 API 或直接拉起目标可执行文件。
4. **严格 `unsafe` 与安全边界**：Workspace 级配置 `unsafe_code = "forbid"`，仅在 `drydock-win` 与 `drydock-helper` 放宽为 `unsafe_code = "deny"` 并做函数级审计；生产 crate 禁止 `unwrap_used`、`expect_used` 与 `panic`。
5. **先验签再解析 + 持锁复验防篡改**：自更新清单强制 Ed25519 验签后再反序列化；提权执行的安装包在落盘后、安装前通过独占写锁句柄重新计算 SHA256，并持锁至安装进程退出（防 TOCTOU 替换）。
6. **灵活的目录管理**：同时支持**标准模式**与**便携模式（Portable）**，统一根目录可配置，且每个应用/Unity 安装时均可单独指定安装目录。

---

## 2. 系统分层与 Workspace 目录结构

### 2.1 系统分层架构

```mermaid
flowchart TD
    UI["drydock-ui (gpui-kit)"]
    Core["drydock-core (Catalog / DownloadPool / InstallQueue / Installer / State)"]
    Transport["drydock-transport (Transport Trait / HTTP / SMB / Local)"]
    Win["drydock-win (WNet Auth / Held Lock / SelfUpdate / Registry / Shortcut)"]
    Helper["drydock-helper (极简独立提权助手, System32 DLL 锁定)"]
    Pack["drydock-pack (CLI 清单生成与辅助打包工具)"]
    Server["分发源 (内网 SMB 共享 / HTTP 静态服务)"]

    UI --> Core
    Core --> Transport
    Core --> Win
    Core --> Helper
    Transport --> Win
    Transport --> Server
    Pack --> Server
```

### 2.2 Rust Workspace 代码目录结构

```text
drydock/
├── Cargo.toml                        # Workspace 定义 + 严格 lints + dev 链接加速配置
├── Cargo.lock                        # 锁定 gpui-kit / gpui-pre 配套版本
├── docs/
│   ├── ARCHITECTURE.md               # 本文档：架构、目录、Unity 安装、SMB、自更新
│   └── MANIFEST_SPEC.md              # Manifest v1 协议规范与完整示例
├── .github/
│   └── workflows/
│       ├── ci.yml                    # Linux 单测 + Windows-latest 真机编译 drydock.exe & helper
│       └── release.yml               # 打 tag 自动构建、Ed25519 签名并发布 Release
├── crates/
│   ├── drydock-manifest/             # 纯数据结构：三层清单、VerifiedManifest 验签约束、state.json
│   ├── drydock-transport/            # 分发源抽象：Transport trait + HttpSource + SmbSource + LocalSource
│   ├── drydock-win/                  # Windows 平台封装（非 Windows 提供 stub/mock 以便开发测试）
│   │   └── src/
│   │       ├── smb_auth.rs           # WNetUseConnectionW / WNetCancelConnection2W / 1219 冲突处理
│   │       ├── held_file.rs          # RAII Held(File) 持锁复验 SHA256（防 TOCTOU）
│   │       ├── self_update.rs        # exe 重命名热替换、旧进程等待与清理、失败回滚
│   │       ├── elevation.rs          # ShellExecuteExW(runas) 拉起 drydock-helper
│   │       ├── shortcut.rs           # 纯原生 .lnk 快捷方式创建
│   │       ├── single_instance.rs    # Named Mutex 单实例与窗口唤醒
│   │       └── env_detect.rs         # 直接读注册表 / vswhere.exe 探测 MSVC 与 Unity
│   ├── drydock-core/                 # 核心引擎
│   │   └── src/
│   │       ├── catalog.rs            # 源管理、清单拉取、缓存与验签
│   │       ├── download_pool.rs      # 有界并发下载池（RAII Place/Turn，默认 1~4 并发）
│   │       ├── install_queue.rs      # 系统安装器串行队列（防多安装器冲突 + 批量汇合）
│   │       ├── installer/
│   │       │   ├── mod.rs            # Installer trait + staging 原子提交框架
│   │       │   ├── unity.rs          # Unity 官方安装器 (/S /D=...) + 配套 zip 模块 + modules.json
│   │       │   ├── portable.rs       # 绿色自研软件解压安装、keep_paths 保配置升级
│   │       │   └── native.rs         # 通用 EXE / MSI 静默安装器封装
│   │       ├── relocate.rs           # Copy-First 目录安全迁移（二期）
│   │       ├── updater.rs            # Launcher 自更新协调器
│   │       └── state.rs              # 本地 state.json 原子读写与便携相对路径解析
│   └── drydock-ui/                   # gpui-kit 桌面端入口（二进制 drydock.exe）
│       └── src/
│           ├── main.rs               # 入口：便携模式探测、单实例、--cleanup-old、启动 UI
│           ├── app_state.rs          # Core 事件桥接到 GPUI Entity
│           └── views/                # 应用列表、SMB 登录提示条、安装路径与模块弹窗、任务队列、设置
├── apps/
│   └── drydock-helper/               # 独立极简提权执行器（drydock-helper.exe，无任何 GUI 依赖）
├── tools/
│   └── drydock-pack/                 # CLI 工具：扫描官方安装包/压缩包 -> 计算 SHA256 -> 生成 manifest
└── xtask/                            # 本地自动化构建与检查入口（cargo xtask ci / check）
```

### 2.3 Workspace 工程与编译加速约定

借鉴 `craft-launcher` 的根 `Cargo.toml` 实践：

```toml
[workspace.lints.rust]
unsafe_code = "forbid"

[workspace.lints.clippy]
cognitive_complexity = "deny"
too_many_arguments = "deny"
wildcard_imports = "deny"

[profile.dev.package."*"]
opt-level = 2
debug = false

[profile.dev]
opt-level = 1
debug = "line-tables-only"
```

- 仅优化第三方依赖（含 `gpui-pre`、`gpui-component`、`taffy`），保持业务代码 Debug 可调试，同时显著减少 Windows PDB 体积与 CI 缓存、加快链接速度。
- 生产 crate 根模块显式声明 `#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)]`。

---

## 3. 目录策略：便携模式 + 可配置根目录 + 单应用自选路径

Drydock 同时支持**标准模式**与**便携模式（Portable）**，核心思路是**统一由 `PathLayout` 抽象解析所有路径**。

### 3.1 运行模式判定与可配置根目录

1. **便携模式（Portable Mode）**——满足任一条件即激活：
   - `drydock.exe` 同目录存在 `portable.txt` 文件（文件为空则默认以 `drydock.exe` 所在目录为根；若文件内容为有效路径字符串，则以该路径作为便携根目录）；
   - 启动参数传入 `--portable` 或 `--root <PATH>`。
   - **目录结构（全部收口在同一个可设置的 `<PortableRoot>` 下）**：
     ```text
     <PortableRoot>\                   # 例如 E:\Drydock\（整目录拷盘即可迁移）
     ├── drydock.exe
     ├── drydock-helper.exe
     ├── portable.txt                  # 便携模式标记（可选指定自定义根目录）
     ├── data\
     │   ├── config.toml               # 源配置、默认安装根、并发数、通道
     │   ├── state.json                # 便携模式下自动优先存相对路径，搬盘不失效
     │   ├── cache\                    # 清单缓存 & 下载断点 .part
     │   ├── staging\                  # 解压临时工作区
     │   └── logs\                     # 按天滚动日志
     └── apps\                         # 便携模式默认安装根目录（可在设置中更改）
         ├── Unity\
         │   └── 2022.3.50f1\
         └── Tools\
             └── asset-inspector\
     ```
2. **标准模式（Standard Mode）**：
   - 程序与运行数据位于 `%LOCALAPPDATA%\Drydock\`（`bin\`、`config.toml`、`state.json`、`cache\`、`staging\`、`logs\`）。
   - **默认应用安装根目录（`default_install_root`）**可在设置中任意修改（首次启动自动优先建议非系统盘，如 `D:\DrydockApps`，若仅存在 C 盘则默认 `%LOCALAPPDATA%\Drydock\Apps`）。
   - 用户也可以在设置页一键切换为统一自定义根目录，将缓存与安装目录一并指向同一路径。

### 3.2 按应用单独选目录（Per-App Custom Path）

无论标准模式还是便携模式：
- 每次点击安装任意 Unity Editor 或自研软件时，确认弹窗都会给出**默认目标路径**（如 `<InstallRoot>\Unity\2022.3.50f1`），并允许用户**为该应用单独浏览/指定任意目录**。
- `state.json` 为每个已安装条目记录其实际安装目录：
  - 若目标位于 `<PortableRoot>` 内部，便携模式下保存为相对路径（如 `apps/Unity/2022.3.50f1`），移动整个便携目录后仍可直接启动；
  - 若目标位于外部自定义路径（如 `F:\CustomUnity\2022.3`），则保存绝对路径。
- **安装路径校验（借鉴 `craft-launcher`）**：禁止把新应用安装到**另一个已托管应用的安装目录内部**，防止后续卸载/迁移连带误删。

### 3.3 分发源（SMB / HTTP）统一目录布局

SMB 共享根目录与 HTTP 站点根目录保持 100% 相同结构：

```text
<SourceRoot>/                         # 例如 \\10.0.0.10\drydock-repo 或 https://apps.internal.local/drydock
├── catalog.json                      # 根索引（入口文件）
├── catalog.json.sig                  # 可选：Ed25519 分离签名
├── launcher/
│   ├── launcher.json                 # Launcher 自更新清单
│   ├── launcher.json.sig             # 强制：Ed25519 分离签名
│   ├── drydock-0.2.0-win64.exe
│   └── drydock-helper-0.2.0-win64.exe
├── apps/
│   ├── unity-2022.3.50f1/
│   │   ├── manifest.json             # Unity Editor 与模块清单（直接引用官方安装包）
│   │   ├── UnitySetup64-2022.3.50f1.exe
│   │   ├── UnitySetup-Android-Support-for-Editor-2022.3.50f1.exe
│   │   ├── UnitySetup-Windows-IL2CPP-Support-for-Editor-2022.3.50f1.exe
│   │   ├── android-sdk-platforms.zip
│   │   ├── android-ndk-r23b.zip
│   │   └── openjdk-11.0.9.zip
│   ├── asset-inspector/
│   │   ├── manifest.json
│   │   └── asset-inspector-1.4.2-win64.zip
│   └── shader-checker/
│       ├── manifest.json             # 单文件绿色 EXE，无需压缩、无安装过程
│       └── shader-checker-0.8.0.exe
└── prereqs/
    └── vs_BuildTools.exe
```

---

## 4. 应用安装规范（Unity 官方安装包 + 自研免安装 EXE）

### 4.1 Unity Editor 与模块：官方安装包直装 + 配套压缩包

采用**官方安装包直装**路线：运维人员无需手工拆包或维护镜像，只需将 Unity 官方发布的安装包和配套组件放进 SMB/HTTP 目录，用 `drydock-pack` 扫描计算 SHA256 即可发布。

Unity 官方在 Windows 上对 Editor 本体和各模块的分发格式分为两类：
- **Editor 本体与核心引擎模块**：官方提供 NSIS `.exe` 安装器（`UnitySetup64.exe`、`UnitySetup-Android-Support-for-Editor.exe`、`UnitySetup-Windows-IL2CPP-Support-for-Editor.exe` 等），支持静默安装参数 `/S /D=<TargetDir>`。
- **Android 工具链（SDK / NDK / OpenJDK）**：Unity 官方以标准 `.zip` 压缩包分发，直接解压到 `Editor\Data\PlaybackEngines\AndroidPlayer\{SDK,NDK,OpenJDK}` 即可被 Unity Editor 自动识别。

因此，`unity-editor` 清单中的 `base` 和每个 `module` 均支持两种安装策略：

| `install_method` | 适用对象 | 执行方式 | 是否需 UAC |
| :--- | :--- | :--- | :--- |
| `nsis-installer` | Unity Editor 本体、Android/IL2CPP/WebGL 等官方 `.exe` 模块 | 串行执行 `<installer.exe> /S /D=<InstallDir>` | 按需（默认由 `drydock-helper` 合并一次 UAC） |
| `archive` | Android SDK / NDK / OpenJDK `.zip`（或团队自定义 `.tar.zst`） | 校验后直接流式解压到 `<InstallDir>\<extract_to>` | 否（若目标目录可写） |

> **NSIS `/D=` 关键陷阱（代码强制处理）**：
> 1. `/S` 和 `/D=` 严格区分大小写；
> 2. `/D=<PATH>` **必须是最后一个参数**，且**路径绝不能用双引号包裹**（即使路径包含空格也不能加引号，这是 NSIS 解析器的硬性约定）；
> 3. `<PATH>` 必须是绝对路径，且指向版本根目录（例如 `D:\DrydockApps\Unity\2022.3.50f1`，安装后可执行文件位于 `<PATH>\Editor\Unity.exe`）。

### 4.2 一次 UAC 批量安装架构（`drydock-helper.exe` + `Held` 持锁复验）

当用户选择安装「Unity 2022.3.50f1 + Android + Windows IL2CPP」时，如果逐个调用 `ShellExecuteExW(runas)` 会连弹 3 次 UAC 盾牌；而用 PowerShell 脚本合并又会触发杀软误报。

参考 `craft-launcher` 的安全设计，Drydock 采用 **独立极简提权助手 `drydock-helper.exe`**：

1. **下载与准备阶段（非提权）**：
   - `download_pool` 并行下载选中的所有官方 `.exe` 与 `.zip` 到缓存目录并校验 SHA256。
2. **持锁复验阶段（非提权，`drydock-win::held_file`）**：
   - 对所有即将交给提权安装器的 `.exe`，以独占写共享模式打开文件句柄（`FILE_SHARE_READ`，禁止修改/重命名/删除），通过该句柄**重新计算 SHA256**，防止下载完成后被本机其他进程篡改。
3. **单次提权执行阶段（`drydock-helper.exe`）**：
   - `drydock.exe` 通过 `ShellExecuteExW(runas)` 启动同目录的 `drydock-helper.exe`（仅弹 **1 次 UAC**），命令行传入校验通过的安装计划（路径 + 预期 SHA256 + 固定参数，绝不执行任意外部命令）。
   - `drydock-helper.exe` 不引入任何 GUI/图形库依赖，**`main()` 第一条语句调用 `SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32)`**，杜绝从用户目录劫持提权 DLL。
   - 助手再次验证每个待执行安装包的 SHA256，按依赖顺序（先 `editor-base`，再各 `.exe` 模块）逐个以 `CreateProcessW` 同步执行，通过命名管道 / 标准句柄向主进程回传当前步骤进度与退出码。
4. **配套压缩包与收尾阶段**：
   - 所有 `.exe` 安装完毕后，解压勾选的 `archive` 模块（如 Android SDK / NDK / OpenJDK `.zip`）到目标子目录；
   - 生成/更新 `<InstallDir>\modules.json`（兼容 Unity Hub 识别）；
   - 检测 `windows-il2cpp` 所需的前置依赖（直接读注册表或调用 `vswhere.exe` 检测 VS Build Tools），缺失时引导一键安装；
   - 原子提交 `state.json`，释放 `Held` 文件锁。

### 4.3 自研免安装应用：单文件 `.exe` 直装与绿色压缩包

对于团队自研的无安装过程软件，`kind: "portable"` 原生支持两种零负担形态（全程**无需 UAC 提权**）：

1. **单文件免安装 EXE（`format: "raw-exe"`）**：
   - 服务端直接放编译出来的单个 `.exe`（例如 `shader-checker-0.8.0.exe`），不需要再额外打包成 `.zip`。
   - 下载并校验 SHA256 后，直接原子落盘为 `<InstallDir>\<entrypoint>`（例如 `ShaderChecker.exe`）即可立即启动。
   - **平滑升级**：升级新版本时仅原子替换该 `.exe` 文件，**完全保留同目录下软件自己生成的配置文件、缓存或日志**，且快捷方式路径保持不变。若旧版正在运行，先检测占用并提示用户关闭后再替换。
2. **多文件绿色压缩包（`format: "zip"` / `"tar.zst"`）**：
   - 当软件除 `.exe` 外还附带 DLL、资源文件时使用。
   - 解压到同卷 staging 后原子切换，升级时按清单里的 `keep_paths` 保留用户数据目录。

---

## 5. 分发源抽象与 SMB 鉴权流程

### 5.1 统一 `Transport` 抽象

```rust
#[async_trait]
pub trait Transport: Send + Sync {
    fn id(&self) -> &str;
    async fn probe(&self) -> Result<(), TransportError>;
    async fn read_bytes(&self, rel_path: &str, max_bytes: usize) -> Result<Vec<u8>, TransportError>;
    async fn download_to(
        &self,
        rel_path: &str,
        dest: &Path,
        resume_offset: u64,
        on_progress: ProgressCallback,
        cancel: CancellationToken,
    ) -> Result<u64, TransportError>;
}
```

- 所有清单读取强制传入 `max_bytes` 上限（默认 `1 MiB`），防止异常文件导致 OOM。
- **HTTP 源**：基于 `reqwest` + `Range` 断点续传。
- **SMB 源**：基于 Windows 原生 UNC 路径（`\\server\share\rel_path`），**绝不映射盘符**，在专用阻塞线程池中以 1~4 MB 缓冲区流式拷贝并支持断点续传与取消。

### 5.2 SMB「先提示、点击后再拉起原生凭据框」流程

启动时不突兀地自动弹出系统密码框，而是**在界面明确提示未登录状态，由用户点击“登录”后再拉起 Windows 原生安全凭据框**：

```mermaid
sequenceDiagram
    participant User as 用户
    participant UI as drydock-ui
    participant Core as drydock-core
    participant SMB as SmbSource
    participant Win as Win32 WNet API

    Core->>SMB: probe("\\server\drydock\catalog.json")
    SMB->>Win: 探测 UNC 可访问性（纯 Win32 文件/网络接口，不调 cmd/net）
    alt 系统已有有效凭据
        Win-->>Core: Connected -> 直接拉取 catalog.json
    else 错误码 5 / 86 / 1326 / 1312 / 2202 (未登录或凭据过期)
        Win-->>Core: AuthRequired { share }
        Core->>UI: 展示顶部提示条 / 源状态卡片：“内网共享未登录 [登录]”
        Note over UI: 不主动弹系统框打断用户；可继续离线启动已安装应用
        User->>UI: 点击“登录”按钮（或在未登录时点击安装触发确认）
        UI->>Core: RequestSmbLogin(source_id)
        Core->>Win: WNetUseConnectionW(lpLocalName=NULL, CONNECT_INTERACTIVE | CONNECT_PROMPT)
        Note over Win: 拉起 Windows 原生安全凭据框（支持系统记住凭据，Launcher 不接触明文密码）
        alt 登录成功 (NO_ERROR)
            Win-->>Core: Connected
            Core->>SMB: 自动重试拉取 catalog.json 并刷新界面
        else 错误码 1219 (同主机多凭据冲突)
            Win-->>Core: Conflict (1219)
            Core->>UI: 提示存在旧凭据会话冲突，提供“断开旧连接并重试”按钮
            User->>UI: 确认断开
            Core->>Win: WNetCancelConnection2W(share, 0, TRUE) -> 重新调用 WNetUseConnectionW
        else 错误码 1223 (用户点击取消)
            Win-->>Core: Cancelled -> 维持“未登录”提示状态，不报错
        end
    else 错误码 53 / 67 / 1231 (网络不可达)
        Win-->>Core: Unreachable -> 标记离线，自动尝试备选 HTTP 源或提示检查内网/VPN
    end
```

---

## 6. 下载并发池与安装器串行队列

借鉴 `craft-launcher` 的并发控制模型，避免「多任务下载抢带宽」与「多安装器并发冲突」：

1. **有界下载并发池（`DownloadPool`）**：
   - 默认最大并发下载数为 `2`（用户可在设置中调整 `1..=4`）。
   - 每个任务申请一个 RAII `DownloadPermit`（`Drop` 自动归还名额并唤醒下一个等待任务），确保取消或异常不会泄漏名额。
   - 单个大文件（如数 GB 的 Unity 安装包）支持按 `.part` 文件断点续传。
2. **系统安装器串行队列（`InstallQueue`）**：
   - 所有 `.exe` / `.msi` 安装任务必须通过 `InstallQueue` 串行执行，避免 Windows Installer / NSIS 并发冲突。
   - 同一批点击安装的 Unity 本体 + 多个 `.exe` 模块，先等该批次全部下载并 `Held` 复验完成后，汇合为**同一次 `drydock-helper.exe` 提权会话**串行安装完毕。

---

## 7. Launcher 自更新流程

### 7.1 安全校验：先验签、再解析、双校验

- 编译期将 32 字节 Ed25519 公钥内嵌到 `drydock.exe`。
- `launcher.json` 必须附带 `launcher.json.sig`：下载后**先验证 `launcher.json` 原始字节的 Ed25519 签名**，再反序列化（连本地缓存也遵循此规则）。
- 下载的新版 `drydock.exe`（以及配套更新的 `drydock-helper.exe`）必须同时通过 SHA256 与 Ed25519 验签，才允许替换。

### 7.2 Windows 热替换与回滚流程

利用 Windows 允许重命名运行中的 `.exe` 特性，直接完成零依赖热替换：

```mermaid
flowchart TD
    Start["启动: 检查 --cleanup-old 并异步拉取 launcher.json(.sig)"] --> Clean{"参数含 --cleanup-old ?"}
    Clean -- 是 --> Del["等待旧进程 PID 退出并删除 *.old"]
    Clean -- 否 --> VerifyMeta
    Del --> VerifyMeta["Ed25519 验签 launcher.json 后解析版本"]

    VerifyMeta -- 无新版本 --> Ready["正常运行"]
    VerifyMeta -- 有新版本 --> DL["下载新包到同卷 updates/ 并校验 SHA256 + 签名"]
    DL -- 失败 --> Abort["清理临时文件并写告警日志"]
    DL -- 通过 --> Prompt{"是否 mandatory / 低于 min_supported ?"}

    Prompt -- 否 --> Banner["界面提示“新版本就绪，点击重启更新”"]
    Banner --> Click["用户点击重启更新"]
    Prompt -- 是 --> Apply
    Click --> Apply["1. 释放单实例 Mutex, rename drydock.exe -> drydock.exe.old"]
    Apply --> SwapHelper["2. 若含 helper 更新，同步安全替换 drydock-helper.exe"]
    SwapHelper --> MoveNew["3. 原子移动新版 -> drydock.exe"]
    MoveNew -- 成功 --> Spawn["4. 启动新 drydock.exe --cleanup-old --wait-pid <old_pid>"]
    Spawn -- 成功 --> Exit["5. 旧进程退出"]
    MoveNew -- 失败 --> Rollback["回滚: 恢复 drydock.exe.old 与 helper.old"]
    Spawn -- 失败 --> Rollback
```

> **便携模式兼容**：自更新始终以 `std::env::current_exe()` 所在目录为替换目标（且下载暂存目录在同卷下），因此在标准模式和便携模式下均可无缝完成自更新，且不触碰 `portable.txt` 与 `data/`。

---

## 8. 跨平台开发与 CI/CD 策略

1. **Linux 远程机（日常高频开发与测试）**：
   - 通过 `cargo xtask ci` 运行 `fmt`、`clippy`、`cargo test --workspace`，完整覆盖 `drydock-manifest`、`drydock-transport`（HTTP Mock + 本地目录模拟 SMB）、`drydock-core`、`drydock-pack`。
   - `drydock-win` 在非 Windows 目标提供安全 Stub/Mock 实现，保证逻辑层测试全绿。
2. **GitHub Actions `windows-latest`（真机编译与发布）**：
   - `ci.yml`：每次 Push / PR 在 `windows-latest` 上真实编译 `drydock.exe` 与 `drydock-helper.exe`，跑 Windows 专属单测并上传可下载测试的 Artifact。
   - `release.yml`：推送 `v*` tag 时自动编译、计算 SHA256、使用 Secrets 中的 Ed25519 私钥签名并生成 `launcher.json` + `launcher.json.sig`，发布到 GitHub Release。

---

## 9. 分阶段落地里程碑

| 阶段 | 目标 | 核心产出 |
| :--- | :--- | :--- |
| **M1: 骨架与 Windows CI 闭环** | 初始化 Workspace、`xtask`、严格 lints、`drydock-manifest`、最小 `gpui-kit` 窗口与 Windows CI | 首个由 GitHub Actions 编译产出的可运行 `drydock.exe` + `drydock-helper.exe` |
| **M2: 双源传输、SMB 登录与目录策略** | 跑通 HTTP/SMB 双源、界面提示 + 原生 SMB 凭据登录 + `1219` 处理、便携/标准路径布局、`drydock-pack` | `drydock-transport`、`drydock-win::smb_auth`、`PathLayout`、`drydock-pack` |
| **M3: 安装引擎（Unity 官方包 + 绿色软件）** | 跑通 `DownloadPool` + `InstallQueue` + `Held` 持锁复验 + `drydock-helper` 单次 UAC 批量安装 Unity 官方包 & SDK/NDK zip、`modules.json`、绿色软件安装与自选目录 | 完整安装/卸载/启动闭环 UI |
| **M4: 自更新、迁移与生产打磨** | 跑通 Ed25519 验签自更新、单实例互斥锁、VS Build Tools 注册表/vswhere 检测、Copy-First 目录迁移、托盘与日志 | 完整 Release 流水线与团队运维手册 |
