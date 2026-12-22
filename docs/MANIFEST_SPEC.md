# Drydock Manifest 协议规范 (v1)

> 本文档定义 Drydock 分发源的**三层清单协议**（`catalog.json`、`launcher.json`、`apps/<id>/manifest.json`）以及客户端本地状态文件（`state.json`）的完整数据结构与校验规则。

---

## 1. 通用约定

1. **编码与体积上限**：所有清单均为 UTF-8（无 BOM）JSON 文件；客户端读取任意清单强制限制最大字节数（默认 `1 MiB`），超限直接拒绝。
2. **协议版本**：每个根对象必须包含 `"schema_version": 1`。客户端遇到高于自身支持的主版本时，应提示先升级 Launcher。
3. **先验签再解析**：对于携带分离签名文件（`.sig`，Base64 编码的 64 字节 Ed25519 签名）的清单（`launcher.json` 强制，`catalog.json` 可选），客户端**必须先验证原始字节签名再反序列化**，本地缓存文件同样遵守该规则。
4. **相对路径规则**：
   - 所有 `url` / `manifest` 字段**优先使用相对路径**（使用正斜杠 `/`，禁止 `..` 路径穿越）：
     - 无前导 `/`：相对于当前清单文件所在目录；
     - 有前导 `/`：相对于分发源根目录（便于跨版本共享 OpenJDK / NDK / 公共前置包）；
     - `http://` 或 `https://` 开头：视为绝对外链覆盖。
   - 在 SMB 源下，解析器自动将 `/` 转换为 `\` 并拼接 `\\server\share`。
5. **校验值与时间**：`sha256` 统一为 64 位小写十六进制字符串；时间统一使用 RFC 3339 UTC 格式。

---

## 2. 根索引清单：`catalog.json`

位置：`<SourceRoot>/catalog.json`（可选附带 `catalog.json.sig`）

### 2.1 示例

```json
{
  "schema_version": 1,
  "repo_name": "Studio Internal Software Repo",
  "generated_at": "2026-12-21T10:00:00Z",
  "launcher": {
    "manifest": "launcher/launcher.json",
    "signature": "launcher/launcher.json.sig",
    "sha256": "a1b2c3d4e5f60000000000000000000000000000000000000000000000000001"
  },
  "apps": [
    {
      "id": "unity-2022.3.50f1",
      "name": "Unity 2022.3.50f1 LTS",
      "kind": "unity-editor",
      "category": "Engine",
      "latest_version": "2022.3.50f1",
      "summary": "项目主力 LTS 版本（官方安装包 + Android / Windows IL2CPP）",
      "icon": "apps/unity-2022.3.50f1/icon.png",
      "manifest": "apps/unity-2022.3.50f1/manifest.json",
      "manifest_sha256": "b2c3d4e5f6000000000000000000000000000000000000000000000000000002",
      "tags": ["lts", "recommended"]
    },
    {
      "id": "asset-inspector",
      "name": "Asset Inspector",
      "kind": "portable",
      "category": "Tools",
      "latest_version": "1.4.2",
      "summary": "内部美术资源规范检查工具",
      "icon": "apps/asset-inspector/icon.png",
      "manifest": "apps/asset-inspector/manifest.json",
      "manifest_sha256": "c3d4e5f600000000000000000000000000000000000000000000000000000003",
      "tags": ["art", "qa"]
    },
    {
      "id": "vs-build-tools-2022",
      "name": "Visual Studio 2022 Build Tools (C++)",
      "kind": "installer",
      "category": "Runtime",
      "latest_version": "17.12.0",
      "summary": "Windows IL2CPP 编译所需的 MSVC 与 Windows SDK",
      "manifest": "apps/vs-build-tools-2022/manifest.json",
      "manifest_sha256": "d4e5f60000000000000000000000000000000000000000000000000000000004",
      "tags": ["prerequisite"]
    }
  ]
}
```

---

## 3. Launcher 自更新清单：`launcher/launcher.json`

位置：`<SourceRoot>/launcher/launcher.json` + 必须附带 `launcher/launcher.json.sig`

### 3.1 示例

```json
{
  "schema_version": 1,
  "channels": {
    "stable": {
      "version": "0.2.0",
      "published_at": "2026-12-21T09:30:00Z",
      "mandatory": false,
      "min_supported_version": "0.1.0",
      "release_notes": "- 支持 SMB 未登录状态提示与原生凭据登录\n- 支持 Unity 官方安装包批量静默安装",
      "platforms": {
        "windows-x86_64": {
          "launcher": {
            "url": "drydock-0.2.0-win64.exe",
            "format": "raw-exe",
            "size": 14823424,
            "sha256": "e5f6000000000000000000000000000000000000000000000000000000000005",
            "signature": "base64-ed25519-signature-of-sha256-bytes"
          },
          "helper": {
            "url": "drydock-helper-0.2.0-win64.exe",
            "format": "raw-exe",
            "size": 1245184,
            "sha256": "f600000000000000000000000000000000000000000000000000000000000006",
            "signature": "base64-ed25519-signature-of-sha256-bytes"
          }
        }
      }
    }
  }
}
```

- `helper` 为可选字段；若与本机已装 `drydock-helper.exe` 的 SHA256 一致则跳过下载，不一致则随主程序一并原子替换。

---

## 4. 通用工件（Artifact）对象

```json
{
  "url": "UnitySetup64-2022.3.50f1.exe",
  "format": "exe",
  "size": 2147483648,
  "uncompressed_size": 5500000000,
  "sha256": "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
}
```

| 字段 | 类型 | 必填 | 说明 |
| :--- | :--- | :--- | :--- |
| `url` | `string` | 是 | 相对路径或绝对 URL |
| `format` | `enum` | 是 | `"exe"` \| `"msi"` \| `"zip"` \| `"tar.zst"` \| `"7z"` \| `"raw-exe"` |
| `size` | `u64` | 是 | 下载文件精确字节数 |
| `uncompressed_size` | `u64` | 否 | 安装/解压后预计占用磁盘空间（用于磁盘空间预检） |
| `sha256` | `string` | 是 | 下载与持锁复验的强制校验值 |

---

## 5. 应用详情清单：`apps/<id>/manifest.json`

### 5.1 类型 A：`unity-editor`（官方安装包直装 + 配套压缩包模块）

`base` 和每个 `module` 均通过 `install` 字段声明具体安装方式（`nsis-installer` 或 `archive`），直接消费 Unity 官方发布的 `.exe` 和 Android 工具链 `.zip`，无需手工拆包：

```json
{
  "schema_version": 1,
  "id": "unity-2022.3.50f1",
  "name": "Unity 2022.3.50f1 LTS",
  "kind": "unity-editor",
  "version": "2022.3.50f1",
  "changeset": "c46a3a38511e",
  "default_subdir": "Unity/2022.3.50f1",
  "allow_custom_dir": true,
  "entrypoint": "Editor/Unity.exe",
  "base": {
    "artifact": {
      "url": "UnitySetup64-2022.3.50f1.exe",
      "format": "exe",
      "size": 2147483648,
      "uncompressed_size": 5500000000,
      "sha256": "1111111111111111111111111111111111111111111111111111111111111111"
    },
    "install": {
      "method": "nsis-installer",
      "requires_elevation": true,
      "silent_args": ["/S"],
      "dir_flag_prefix": "/D=",
      "success_exit_codes": [0]
    }
  },
  "modules": [
    {
      "id": "android",
      "name": "Android Build Support",
      "description": "Unity 官方 Android 构建支持安装包",
      "default_selected": true,
      "depends_on": [],
      "unity_hub_id": "android",
      "artifact": {
        "url": "UnitySetup-Android-Support-for-Editor-2022.3.50f1.exe",
        "format": "exe",
        "size": 450000000,
        "uncompressed_size": 1350000000,
        "sha256": "2222222222222222222222222222222222222222222222222222222222222222"
      },
      "install": {
        "method": "nsis-installer",
        "requires_elevation": true,
        "silent_args": ["/S"],
        "dir_flag_prefix": "/D=",
        "success_exit_codes": [0]
      }
    },
    {
      "id": "android-ndk",
      "name": "Android NDK (r23b)",
      "description": "官方匹配版本 Android NDK 压缩包",
      "parent": "android",
      "default_selected": true,
      "depends_on": ["android"],
      "unity_hub_id": "android-ndk",
      "artifact": {
        "url": "/shared/unity/android-ndk-r23b-windows.zip",
        "format": "zip",
        "size": 650000000,
        "uncompressed_size": 2100000000,
        "sha256": "3333333333333333333333333333333333333333333333333333333333333333"
      },
      "install": {
        "method": "archive",
        "extract_to": "Editor/Data/PlaybackEngines/AndroidPlayer/NDK",
        "strip_components": 1
      }
    },
    {
      "id": "android-open-jdk",
      "name": "OpenJDK 11",
      "description": "Android 构建所需 OpenJDK",
      "parent": "android",
      "default_selected": true,
      "depends_on": ["android"],
      "unity_hub_id": "android-open-jdk",
      "artifact": {
        "url": "/shared/unity/openjdk-11.0.9.zip",
        "format": "zip",
        "size": 180000000,
        "uncompressed_size": 340000000,
        "sha256": "4444444444444444444444444444444444444444444444444444444444444444"
      },
      "install": {
        "method": "archive",
        "extract_to": "Editor/Data/PlaybackEngines/AndroidPlayer/OpenJDK",
        "strip_components": 1
      }
    },
    {
      "id": "windows-il2cpp",
      "name": "Windows Build Support (IL2CPP)",
      "description": "Unity 官方 Windows IL2CPP 构建支持安装包",
      "default_selected": true,
      "depends_on": [],
      "prerequisites": ["vs-build-tools-2022"],
      "unity_hub_id": "windows-il2cpp",
      "artifact": {
        "url": "UnitySetup-Windows-IL2CPP-Support-for-Editor-2022.3.50f1.exe",
        "format": "exe",
        "size": 230000000,
        "uncompressed_size": 680000000,
        "sha256": "5555555555555555555555555555555555555555555555555555555555555555"
      },
      "install": {
        "method": "nsis-installer",
        "requires_elevation": true,
        "silent_args": ["/S"],
        "dir_flag_prefix": "/D=",
        "success_exit_codes": [0]
      }
    }
  ]
}
```

> **说明**：`strip_components: 1` 用于官方 zip 顶层自带一层版本号文件夹（如 `android-ndk-r23b/`）的情况，解压时自动去掉顶层目录直接落到 `extract_to` 下，保证 Unity Editor 开箱即识别。

### 5.2 类型 B：`portable`（自研免安装应用：支持单文件 EXE 与绿色压缩包）

`portable` 适用于所有**无安装过程、下载即可直接运行**的自研工具，按 `artifact.format` 自动区分两种处理方式：

#### 形态 B1：单文件直接可运行 EXE（`format: "raw-exe"`，最轻量）

无需压缩打包，直接把编译出的 `.exe` 放到 SMB/HTTP 目录即可分发；客户端下载校验 SHA256 后直接落盘为 `<InstallDir>\<entrypoint>`（即使服务端文件带版本号，落盘后也会规范为固定的 `entrypoint` 文件名，升级只替换该 `.exe`，保留同目录所有配置与日志）：

```json
{
  "schema_version": 1,
  "id": "shader-checker",
  "name": "Shader Checker",
  "kind": "portable",
  "default_subdir": "Tools/shader-checker",
  "allow_custom_dir": true,
  "entrypoint": "ShaderChecker.exe",
  "default_args": [],
  "create_desktop_shortcut": false,
  "create_start_menu_shortcut": true,
  "releases": [
    {
      "version": "0.8.0",
      "published_at": "2026-12-21T08:00:00Z",
      "release_notes": "新增 URP 变体数量检测",
      "artifact": {
        "url": "shader-checker-0.8.0.exe",
        "format": "raw-exe",
        "size": 8912896,
        "sha256": "6666666666666666666666666666666666666666666666666666666666666661"
      }
    }
  ]
}
```

#### 形态 B2：多文件绿色压缩包（`format: "zip"` / `"tar.zst"`）

适用于附带 DLL、配置模板或资源目录的绿色软件，升级时按 `keep_paths` 保留用户数据：

```json
{
  "schema_version": 1,
  "id": "asset-inspector",
  "name": "Asset Inspector",
  "kind": "portable",
  "default_subdir": "Tools/asset-inspector",
  "allow_custom_dir": true,
  "entrypoint": "AssetInspector.exe",
  "default_args": [],
  "env": {
    "ASSET_ENV": "production"
  },
  "keep_paths": [
    "config.json",
    "user-data/"
  ],
  "create_desktop_shortcut": false,
  "create_start_menu_shortcut": true,
  "releases": [
    {
      "version": "1.4.2",
      "published_at": "2026-12-20T08:00:00Z",
      "release_notes": "修复大模型贴图扫描内存泄漏",
      "artifact": {
        "url": "asset-inspector-1.4.2-win64.zip",
        "format": "zip",
        "size": 45210000,
        "uncompressed_size": 128000000,
        "sha256": "6666666666666666666666666666666666666666666666666666666666666666"
      },
      "strip_components": 0
    }
  ]
}
```

### 5.3 类型 C：`installer`（通用静默安装包 / 前置依赖）

```json
{
  "schema_version": 1,
  "id": "vs-build-tools-2022",
  "name": "Visual Studio 2022 Build Tools (C++)",
  "kind": "installer",
  "version": "17.12.0",
  "allow_custom_dir": false,
  "requires_elevation": true,
  "detect": {
    "type": "vswhere",
    "requires_component": "Microsoft.VisualStudio.Component.VC.Tools.x86.x64",
    "min_version": "17.0"
  },
  "install": {
    "artifact": {
      "url": "/prereqs/vs_BuildTools.exe",
      "format": "exe",
      "size": 4300000,
      "sha256": "7777777777777777777777777777777777777777777777777777777777777777"
    },
    "args": [
      "--quiet",
      "--wait",
      "--norestart",
      "--add", "Microsoft.VisualStudio.Workload.VCTools",
      "--includeRecommended"
    ],
    "success_exit_codes": [0, 3010]
  }
}
```

---

## 6. 客户端配置与本地状态

### 6.1 用户配置：`config.toml`

```toml
schema_version = 1

[paths]
# 便携模式下默认为 "<PortableRoot>/apps"；标准模式下可自由设置（如 "D:\\DrydockApps"）
default_install_root = "apps"

[downloads]
max_concurrent = 2

[update]
channel = "stable"
auto_check = true

[[sources]]
id = "office-smb"
name = "公司内网 SMB"
kind = "smb"
url = "\\\\10.0.0.10\\drydock-repo"
priority = 1

[[sources]]
id = "office-http"
name = "内网 HTTP 镜像"
kind = "http"
url = "https://apps.internal.local/drydock"
priority = 2
```

### 6.2 本地状态文件：`state.json`

支持**相对路径**（便携模式搬盘不失效）与**绝对路径**（单应用自选其他盘符）混合记录：

```json
{
  "schema_version": 1,
  "installed": {
    "unity-2022.3.50f1": {
      "kind": "unity-editor",
      "version": "2022.3.50f1",
      "install_dir": {
        "kind": "relative_to_root",
        "path": "apps/Unity/2022.3.50f1"
      },
      "entrypoint_rel": "Editor/Unity.exe",
      "installed_at": "2026-12-21T10:30:00Z",
      "source_id": "office-smb",
      "modules": {
        "android": {
          "method": "nsis-installer",
          "sha256": "2222222222222222222222222222222222222222222222222222222222222222",
          "installed_at": "2026-12-21T10:32:00Z"
        },
        "android-ndk": {
          "method": "archive",
          "sha256": "3333333333333333333333333333333333333333333333333333333333333333",
          "installed_at": "2026-12-21T10:34:00Z",
          "extract_to": "Editor/Data/PlaybackEngines/AndroidPlayer/NDK"
        },
        "windows-il2cpp": {
          "method": "nsis-installer",
          "sha256": "5555555555555555555555555555555555555555555555555555555555555555",
          "installed_at": "2026-12-21T10:36:00Z"
        }
      }
    },
    "asset-inspector": {
      "kind": "portable",
      "version": "1.4.2",
      "install_dir": {
        "kind": "absolute",
        "path": "F:\\MyTools\\asset-inspector"
      },
      "entrypoint_rel": "AssetInspector.exe",
      "installed_at": "2026-12-21T11:00:00Z",
      "source_id": "office-smb"
    }
  }
}
```

> **写入安全**：`state.json` 每次保存均执行「写 `state.json.tmp` → `sync_all()` → 原子 `rename` 覆盖 `state.json`」，防止中途异常退出导致状态损坏。
