# Unity 离线全量包导入

最新模块识别与旧清单修复规则见 [UNITY_MODULE_DISCOVERY.md](UNITY_MODULE_DISCOVERY.md)。下方目录是最初的样例，不再限定只能识别 Android/iOS。仅编辑器或其他平台无需提供 Android；只有 Android 工具包需要对应的 Android Support 依赖。

## 支持的原始目录布局

导入器按相对路径识别用户提供的 Unity 离线包：

- 01-编辑器/UnitySetup64-<version>.exe：必需的主编辑器安装器。
- 02-平台模块/UnitySetup-Android-Support-for-Editor-<version>.exe：Android Build Support。
- 02-平台模块/UnitySetup-iOS-Support-for-Editor-<version>.exe：iOS Build Support。
- 02-平台模块/android-ndk-*.zip：Android NDK。
- 02-平台模块/open-jdk-*.zip：OpenJDK。
- 02-平台模块/commandlinetools-*.zip：Android Command-line Tools。
- 03-一键激活/ 和 04-脚本/：保留为辅助资源，不执行、不加入安装模块。

## 导入行为

1. 原始目录只读，拒绝符号链接和重解析点。
2. 把整个目录树复制到 <repo>/apps/unity-<官方版本>/，保留中文目录名和原始相对路径。
3. manifest 中的 artifact URL 使用仓库内相对路径。
4. 主安装器和平台组件计算 SHA-256 与文件大小。
5. 写入 UnityEditor manifest，再重建 catalog.json；只有 catalog 更新成功才报告发布成功。
6. 已签名仓库要求原签名私钥，不能静默移除签名。
7. 导入报告记录已识别的组件和保留文件数量。

官方版本号使用安装器文件名中的数字，例如 6000.7.0f1；界面名称将 6000. 前缀显示为 Unity 6 系列版本，例如 Unity 6.7.0f1。

## 安装模块行为

Android NDK、OpenJDK 和 Command-line Tools 作为 Android Build Support 的依赖模块；选择这些模块会自动选择 Android 主模块。iOS Build Support 是独立可选模块。所有平台模块默认不勾选，由安装者明确选择。

压缩包内部目录没有在本次目录结构检查中读取；归档剥离层级按常见官方 ZIP 布局配置，仍需用真实安装包做隔离环境端到端验证后才能视为生产验证。

## 不在本次范围内执行的内容

- 不执行 03-一键激活 中的任何内容。
- 不执行 04-脚本 中的 PowerShell、Python 或构建脚本。
- 不将辅助脚本当作 Unity 安装器。
- 不修改、删除或移动原始离线包。
- 不声称仅生成 manifest 就已发布；正式成功必须包含 catalog 更新。

## 安装时选择模块

仓库导入与本机安装是两个独立操作。仓库保存的全量包不意味着客户端需要安装全部平台模块。

在「发现应用 → Unity → 安装」弹窗中，模块选择现在位于安装目录之前。Editor 是必装项；iOS、Android、NDK、OpenJDK、Command-line Tools 等是单独的可选项，显示各自安装包大小。

快捷选择：
- 「仅编辑器」：清空所有可选模块，本次不下载或安装平台组件。
- 「Android 相关组件」：用仓库中的 Android 组件替换当前选择，不顺带选择 iOS。只覆盖仓库实际提供的组件，不表示 Android 工具链已完整验证。
- 「全部模块」：明确选择全部可用模块；仍可以逐项取消 iOS 等不需要的组件。

模块依赖通过清单解析。例如勾选 NDK 会补选它依赖的 Android Support；取消 Android Support 会取消依赖它的工具模块。安装按钮和汇总随选择实时更新。取消已安装模块的勾选只表示本次不处理，不会删除其已有文件。

回归覆盖包含真实安装下载/解压流程的微型 ZIP 测试：iOS 安装包故意不存在，仅选 Android 仍应成功；所有可选包不存在，仅装 Editor 仍应成功。测试载荷不可执行，不涉及真实 Unity 安装或提权。
