# GitHub Release application subscriptions — WORKSPACE 04

## 使用

统一从项目根目录 `Start-Drydock.cmd` 启动，侧栏选择「GitHub 应用源」。没有创建新的临时可执行文件名。

1. 输入 `owner/repository` 或项目 HTTPS 地址，选择稳定版（默认）或包含预发布，点击「读取 Release」。
2. 在实际上游资产列表中选择适合 Windows 和本机架构的文件。自动生成的文件名规则只替换该版本标签；仍需人工核对。规则必须恰好匹配一个文件。
3. 确认安装方式：绿色 ZIP、独立 EXE、EXE 安装器或 MSI 安装器。EXE 默认按安装器处理，只有确认它是独立程序时才切换。
4. 对绿色程序填写解压后的相对 EXE 路径、去除的顶层目录数（0–8）和更新时保留的数据路径。没有检查真实 ZIP 内部结构，不自动猜测启动路径。
5. 核对所有者、资产、架构与规则，勾选信任后保存订阅。保存不执行安装，也不上传文件到内网。
6. 订阅卡片或「发现应用」中点击安装，使用统一安装确认和下载任务。更新也需要用户确认；应用已安装时可在「我的应用」看到更新提示。

普通 Windows 安装器以自己的界面处理安装，不猜测 `/S` 等静默参数。此版不自动检测它的实际 EXE 启动入口，启动请使用 Windows 开始菜单或「本机应用」；移除 Drydock 管理记录不等于 Windows 程序卸载。

## 更新策略

- 稳定通道使用上游 GitHub `/releases/latest`，不把“最新”猜成最大的字符串。
- 含预发布通道选择最近 100 条公开 Release 中按发布时间最新的非草稿项。
- 在应用启动/同步仓库时检查，已有缓存不足一小时则跳过；手动检查至少间隔 60 秒。没有另外安装后台守护程序，也不会自动执行升级。
- ETag 条件请求、串行 API 请求与限流退避降低请求量。错误保留上次 Release 和诊断，不把请求失败展示成“已是最新”。
- SemVer 使用数值和预发布优先级，忽略 build metadata；不把旧版推荐成升级。非 SemVer 标签依赖已接受版本的发布时间历史，不认识的旧标签不会凭空猜测大小。
- 文件名匹配零个或多个文件、安装格式改变、系统/架构标记变化、同一版本资产被替换、缺少摘要时停止自动接受新清单，需编辑规则并重新核对。
- 暂停只停止检查，不卸载应用；取消订阅也不删除安装目录、用户配置或下载缓存。

## 安全与数据

GitHub Releases 的公开上传资产可提供 `digest: sha256:...`。当前接入要求该值存在，下载后由原有安装器核对 SHA-256。缺少摘要的旧包目前不支持，不能使用本地下载后自行哈希冒充上游完整性校验。哈希证明下载内容与元数据一致，不证明项目作者或二进制本身无恶意。

API 请求固定访问 `api.github.com`，下载请求仅允许对应项目的 `github.com/.../releases/download/...` HTTPS URL及明确的 GitHub 资产 CDN 重定向。API 令牌不传给下载/CDN。上游项目转移/改名需人工重新核对；不会跟随 REST 重定向改变信任主体。

可选环境变量 `DRYDOCK_GITHUB_TOKEN` 仅用于 API 请求提高可用额度，不写入订阅配置、不打印、不用于公共下载请求。此版只承诺公开项目安装，未实现私有资产鉴权下载或凭据管理界面。

订阅与最后接受的 Release 保存在当前数据目录 `github-subscriptions.json`，原子写入；不改变传统 SMB/HTTP/本地源的配置格式。安装确认绑定当时的完整 manifest；点击确认后若元数据已变化，拒绝继续并要求重新核对。

## 当前边界

没有提供预审软件商店或许可证审核。GitHub 托管不自动意味着开源或安全。暂不自动支持 MSIX、7z、Linux/macOS 包、源码构建、脚本钩子、卸载检测、包签名证明、私有资产、自动回滚或无人值守安装。架构防护依据文件名标记，不是对 PE 二进制机器类型的检测。

## 验证

`target/verify-github.py` 执行格式、工作区编译、测试、严格 Clippy、规范入口构建和 git diff 检查；结果保存在 `target/github-verification.json` 与 `target/github-*.log`。

`github::tests::public_api_metadata_smoke` 为显式运行的网络测试，只读取 `sharkdp/bat` 公开 Release 元数据，验证 Windows 资产字段和摘要，不下载或执行它的程序。默认工作区测试将其忽略。其他安装/更新测试用隔离目录中的微型 ZIP 和非可执行文本，不触碰生产仓库或真实软件。

参考：GitHub REST API Releases / Release assets 文档和 REST API best practices；2025-06-03 官方发布的 release asset digests 更新说明。


## UI navigation

GitHub Release subscriptions live under the Publishing Management group in the sidebar, nested beneath the main Publishing Center entry. They are no longer a first-level Workbench destination. The publishing parent remains highlighted while GitHub Release is active; the title bar identifies `管理与分发 / 发布管理 / GitHub Release`.


## Team-curated projects vs personal subscriptions

The primary shared repository can publish curated GitHub project recipes in the optional `github_apps` array in its root `catalog.json`. This metadata is part of the catalog payload (and therefore covered by the existing catalog signature when the repository is signed). Each entry defines the project, release channel, one unambiguous asset filename rule, explicit install mode, portable entrypoint, archive strip count, and paths to preserve during updates.

Example:

```json
{
  "github_apps": [
    {
      "id": "team-bat",
      "name": "bat",
      "repository": "sharkdp/bat",
      "channel": "stable",
      "asset_pattern": "bat-*-x86_64-pc-windows-msvc.zip",
      "install_mode": "portable-zip",
      "entrypoint": "bat.exe",
      "strip_components": 1,
      "keep_paths": [],
      "description": "A cat clone with syntax highlighting",
      "category": "Developer tools",
      "policy": "recommended"
    }
  ]
}
```

The optional policy field is `required`, `recommended`, or `optional` (defaults to recommended for older catalogs). It is a team classification and does not silently install software or force a personal subscription.

Allowed `install_mode` values: `portable-zip`, `standalone-exe`, `exe-installer`, `msi-installer`. `channel` is `stable` or `preview`. Portable recipes require a safe relative `.exe` entrypoint. The app ID must be unique within the recommendation list. Catalog validation rejects malformed repositories, unsafe paths, unsupported modes, duplicate IDs and oversized lists.

The GitHub Release page shows two distinct groups: **Team recommendations** from the currently selected primary shared catalog, and **My subscriptions** persisted in the current user's local `github-subscriptions.json`. Choosing a team recommendation copies its recipe into the personal add/edit form, fetches current public Release metadata, and still requires the individual user to review the asset and explicitly acknowledge trust before subscribing. Team recommendations never silently install software or create a personal subscription.

Rebuilding `catalog.json` with Drydock's repository publishing tools preserves the existing `github_apps` array. If the existing catalog is malformed, rebuilding fails instead of silently dropping team recommendations. Removing a team recommendation from the shared catalog only removes the recommendation; it does not remove a user's personal subscription or uninstall their application. Personal unsubscribe likewise does not change the shared catalog.


## Team software directory: categories, departments and version policy

The shared catalog supports three additional fields: `github_categories`, `github_teams`, and per-recommendation `team_ids`, `minimum_version`, and `recommended_version`.

Recommended categories include Developer Tools, Art Tools, Design Tools, and Productivity. Category IDs are stable lowercase slugs. Teams/departments are also stable IDs and can be assigned to one or more recommendations. The GitHub Release page exposes team filters; users can view the shared recommendation collection and filter it by their department/team. Team directory definitions are currently configured in Publishing Management -> Repository Management -> Team GitHub Recommendations using comma-separated `id=display name` entries. Each team currently receives all configured categories; the recommendation's `category` selects its primary category.

Example catalog fragment:

```json
{
  "github_categories": [
    {"id":"developer-tools","name":"开发工具"},
    {"id":"art","name":"美术工具"},
    {"id":"design","name":"设计工具"},
    {"id":"productivity","name":"效率工具"}
  ],
  "github_teams": [
    {"id":"client","name":"客户端团队","category_ids":["developer-tools","art","design","productivity"]},
    {"id":"art-team","name":"美术团队","category_ids":["developer-tools","art","design","productivity"]}
  ],
  "github_apps": [
    {
      "id":"team-bat","name":"bat","repository":"sharkdp/bat",
      "channel":"stable","asset_pattern":"bat-*-x86_64-pc-windows-msvc.zip",
      "install_mode":"portable-zip","entrypoint":"bat.exe","strip_components":1,
      "category":"developer-tools","policy":"recommended",
      "team_ids":["client"],"minimum_version":"1.2.0","recommended_version":"1.4.0"
    }
  ]
}
```

`minimum_version` is an enforced SemVer floor: installation and refresh/update asset selection below it is rejected. Tags that cannot be parsed as SemVer fail closed when a floor is configured. `recommended_version` is an exact GitHub Release tag (for example `v1.4.0`). When present, Drydock fetches that tag during review and checks that tag on subsequent update checks; it therefore acts as the team's pinned recommended target rather than silently following a newer upstream release. Changing the shared recommendation does not overwrite an existing user's personal subscription; the user can reload the team recipe to adopt the new target. If the field is empty, Drydock follows the latest release in the selected stable/preview channel.

The repository editor validates category IDs, team IDs, and project assignments. Removing a category/team removes its assignments from affected recommendations; it does not delete subscriptions or installed software. Directory and recommendation edits use catalog fingerprints and signed-repository key verification. Rebuilding the catalog preserves all three shared directory fields.
