<div align="center">

<img src="docs/images/logo_128.png" width="92" height="92" alt="闪搜 FlashFind Logo" />

# 闪搜 · FlashFind

**纯 Rust 原生极速本地文件搜索（Windows）+ 纯离线时间倒序极速找文件（Android）**  
为追求极致低内存、零广告、绝对不联网的效率党而生，全面超越 Listary 的跨端离线文件搜索引擎

[![Release](https://img.shields.io/github/v/release/liuccc6/FlashFind?color=2563eb&label=%E6%9C%80%E6%96%B0%E7%89%88%E6%9C%AC)](https://github.com/liuccc6/FlashFind/releases)
[![Downloads](https://img.shields.io/github/downloads/liuccc6/FlashFind/total?color=10b981&label=%E4%B8%8B%E8%BD%BD%E9%87%8F)](https://github.com/liuccc6/FlashFind/releases)
[![Stars](https://img.shields.io/github/stars/liuccc6/FlashFind?color=fbbf24&label=Star)](https://github.com/liuccc6/FlashFind/stargazers)
[![License: MIT](https://img.shields.io/badge/License-MIT-38bdf8.svg)](LICENSE)
[![Windows](https://img.shields.io/badge/Windows-10%20%2F%2011%20x64-0078D6.svg)](https://github.com/liuccc6/FlashFind/releases)
[![Android](https://img.shields.io/badge/Android-8.0%2B%20%E9%9B%B6%E8%81%94%E7%BD%91-3DDC84.svg)](https://github.com/liuccc6/FlashFind/releases)

**[⬇️ 立即下载 Windows / Android 安装包](https://github.com/liuccc6/FlashFind/releases)** · **[✨ 为什么超越 Listary](#-为什么选择闪搜-flashfind)** · **[🖼️ 实机界面预览](#-实机界面预览)** · **[💬 联系作者与赞赏](#-联系作者与赞赏支持)**

</div>

---

## 💡 为什么选择闪搜 FlashFind？

受够了桌面搜索软件动辄占用上百 MB 内存、高级功能要买 Pro 会员、后台静默联网？以及在安卓手机里刚从微信/浏览器保存完一个文件，翻十层文件夹都找不到的痛点？

**闪搜 FlashFind** 从底层重新设计了 **Windows 原生 Rust 引擎** 与 **Android 纯离线原生 App**：

| 对比维度 | ⚡ 闪搜 FlashFind（Windows Rust） | Listary 6 | Everything | 手机自带文件管理 |
| :--- | :---: | :---: | :---: | :---: |
| **常驻内存占用** | **极低（隐藏常驻仅 ~2~15 MB，20B/文件紧凑索引）** | 80~200+ MB | 极低 | 一般 |
| **单文件体积** | **~2.8 MB 单 exe（零 WebView/Electron，内置正则引擎）** | ~60+ MB | ~2 MB | 系统内置 |
| **联网与隐私** | **双端 100% 纯离线零联网（APK 彻底无 INTERNET 权限）** | 需联网授权/更新 | 本地离线 | 常含广告/云推送 |
| **刚保存文件置顶** | **双端打开默认按修改时间倒序，刚存文件第 1 秒直出** | 空白框无内容 | 需手动改排序 | 层级深难翻找 |
| **中文拼音与首字母** | **全拼 + 首字母 + 多音字 + 驼峰缩写全免费** | 部分支持 | 需额外插件 | 支持较弱 |
| **Quick Switch 对话框直达** | **全免费支持打开/保存对话框底部吸附 + `Ctrl+G` 跳转** | 招牌功能（部分需 Pro） | ❌ 不支持 | — |
| **搜索历史前缀联想** | **离线记忆历史，输 `123` 自动联想 `123456` 一键填入** | 仅简单历史 | 基础下拉 | 较简陋 |
| **收费与广告** | **MIT 永久免费开源 · 零广告** | Freemium（Pro 收费） | 免费闭源 | 部分有广告 |

---

## 🚀 快速下载（开箱即用）

前往 [**GitHub Releases 页面**](https://github.com/liuccc6/FlashFind/releases) 直接下载成品：

| 平台 | 文件名 | 特点说明 |
| :--- | :--- | :--- |
| **🪟 Windows 10/11 x64** | `FlashFind.exe` | **2.84 MB 纯原生绿色单文件**，支持暗/亮主题热切换、一键「开机自启」、完整高级语法搜索与可选免 UAC 本地 NTFS 后台服务 |
| **📱 Android 8.0+** | `FlashFind-Android-release.apk` | **1.77 MB 签名安装包**，仅申请本地存储权限，彻底无联网权限，打开即按保存时间倒序找文件，支持浅/暗主题与高级语法 |

---

## 🖼️ 实机界面预览

<table>
  <tr>
    <td align="center" width="50%">
      <img src="docs/images/win_main.png" alt="闪搜暗色主界面与历史联想" />
      <br /><sub><b>暗色主界面 · 拼音高亮 · 搜索历史前缀联想 · 一键打开设置</b></sub>
    </td>
    <td align="center" width="50%">
      <img src="docs/images/win_light.png" alt="闪搜亮色简约主题" />
      <br /><sub><b>亮色主题 · 设置内一键暗色 / 亮色 / 跟随系统实时热切换</b></sub>
    </td>
  </tr>
  <tr>
    <td align="center" colspan="2">
      <img src="docs/images/win_settings.png" width="76%" alt="闪搜设置与高级搜索语法教学" />
      <br /><sub><b>⚙ 设置中心 · 外观主题热切换 · 开机自启开关 · 内置高级搜索语法交互教学（点击示例直接试用）</b></sub>
    </td>
  </tr>
</table>

---

## 📖 高级搜索语法速查（参考 Everything / Listary，可在设置中随时开关）

| 语法能力 | 示例 | 说明 |
| :--- | :--- | :--- |
| **与 / 或逻辑** | `2026 发票` / `pdf \| docx` | 空格表示同时包含（AND），`\|` 或 `OR` 表示匹配任一条件 |
| **精确短语** | `"工作 总结"` | 双引号内按字面连续精确匹配，含空格词不被拆开 |
| **通配符 `*` `?`** | `2026*.pdf` / `doc_202?.txt` | `*` 匹配任意多字符，`?` 匹配任意单个字符 |
| **正则表达式** | `regex:^2026.*\.(pdf\|docx)$` | `regex:` 或 `re:` 完整正则匹配（Listary Pro 级能力全免费） |
| **扩展名 / 分类** | `ext:pdf;docx` / `doc:` / `img:` / `folder:` | 快捷过滤文档、图片、视频、音频、压缩包、代码、应用与目录 |
| **修改时间 `dm:`** | `dm:today` / `dm:7d` / `dm:2026-12` / `dm:>2026-12-01` | 按今天、昨天、近 N 天或具体年月日期范围筛选 |
| **大小区间 `size:`** | `size:>10mb` / `size:<500kb` / `size:1mb..50mb` / `size:empty` | 精准查找超大文件、空文件或指定体积区间 |
| **路径 / 精确 / 排除** | `path:desktop !tmp` / `exact:README.md` | `path:` 限定目录，`exact:` 精准匹配全名，`!` 排除干扰项 |

---

## ✨ 核心功能一览

### 🪟 Windows 端（纯 Rust · Win32 + Direct2D + DirectWrite）
- **极致内存架构**：采用连续 `StringArena` 字节池 + 严格 **20 字节定长 `FileEntry`**，零单文件堆分配，按需反推完整路径；独立后台异步搜索线程 + 零堆分配 Rayon Top-K 归约，打字永不卡顿，隐藏窗口自动收缩工作集内存。
- **混合双模高速索引**：
  - **免 UAC 本地 NTFS 服务模式（推荐）**：托盘一键注册轻量本机服务（仅走本地命名管道，零网络端口），基于官方 `FSCTL_ENUM_USN_DATA` + `FSCTL_READ_USN_JOURNAL` 毫秒实时追踪全盘变动，主界面普通权限运行可正常向微信/浏览器复制粘贴与拖拽；
  - **绿色免安装便携模式**：双击直跑，首阶段秒扫各盘根目录与桌面/下载/文档，配合 `ReadDirectoryChangesW` 实时感知新保存文件，6 小时内快照秒加载。
- **Listary 招牌效率体验全面复刻与超越**：
  - 双击 `Ctrl`（防 `Ctrl+C/V` 误触）或 `Alt+Space` 随时呼出；
  - **Quick Switch**：自动吸附系统打开/保存文件对话框，按 `Ctrl+G` 或点击目录一键跳转（自动保留“另存为”中已输入的文件名）；
  - **资源管理器 / 桌面即打即搜**；
  - **离线搜索历史联想**：自动保存搜索记录，例如搜过 `123456`，下次输入 `123` 立刻提示 `123456 [Tab]`，点击或按 `Tab` 一键填入；
  - **右侧分屏快速预览（`Alt+P`）**：Windows 内置 WIC 图片预览 + 文本/代码预览 + 文件夹内容概览；
  - **动作菜单（`→` / `Tab` / 右键）**：打开、定位选中、`Ctrl+C` 真文件复制（直接粘贴发微信）、复制路径、打开终端、移入回收站、属性与 `config.toml` 自定义命令；
  - **内建本地计算器**：直接输入 `(128+64)*3.5`、`sqrt(144)`、`0xff+1` 回车复制结果；
  - **开机静默自启动 & 暗色/亮色主题热切换**：点击右上角 **`⚙ 设置`** 一键切换 `跟随系统 / 暗色 / 亮色`、开关开机自启与高级搜索语法（内置交互教学点击示例即试）。

### 📱 Android 端（纯 Kotlin + Jetpack Compose · 彻底零联网）
- **系统级隐私保证**：`AndroidManifest.xml` 中**只申请存储权限**（`MANAGE_EXTERNAL_STORAGE` 及旧版兼容读写权限），显式通过 `tools:node="remove"` 剥离 `INTERNET` / `ACCESS_NETWORK_STATE` / `ACCESS_WIFI_STATE` / `POST_NOTIFICATIONS`，**无任何网络库依赖**，可在手机“应用详情 → 权限管理”亲自核验。
- **打开即见刚保存的文件**：
  - 默认全局按 **修改时间倒序** 分组展示（`今天 · 刚保存`、`昨天`、`近 7 天`、`更早`）；
  - `MediaStore` 毫秒首屏 + 全盘协程同步 + `ContentObserver` 与返回前台毫秒级复扫高频目录（微信/QQ/下载/截图/相机/文档）；
  - 默认自动过滤 `.thumbnails` / `.tmp` / 缓存垃圾，并直观标注 **`微信` / `QQ` / `截图` / `下载` / `相机` / `文档`** 彩色来源徽章。
- **纯离线全汉字拼音搜索 + 搜索历史联想**：内嵌 67 KB 二进制拼音表（覆盖 20,992 常用汉字 + 6,263 多音字），支持全拼、首字母与历史前缀点击填充。
- **实用文件操作闭环**：顶部快筛胶囊（全部/今天/文档/图片/视频/音频/压缩包/APK/下载）、本地零网络 `LruCache` 缩略图、点击系统打开、长按/菜单支持分享给微信/QQ、内置双指缩放图片预览与文本阅读、查看所在目录、复制路径、重命名与二次确认删除。

---

## 🛠️ 从源码构建

### Windows 端（Rust 1.85+，`x86_64-pc-windows-msvc`）
```powershell
cd windows
cargo test --workspace
cargo build --release --workspace
# 产物：windows\target\release\FlashFind.exe
```

### Android 端（JDK 17 + Android SDK 35）
```powershell
cd android
gradle testDebugUnitTest
gradle assembleRelease
# 产物：android\app\build\outputs\apk\release\app-release.apk
```

---

## 💬 联系作者与赞赏支持

闪搜 FlashFind 由作者利用业余时间持续打磨，遵循 **MIT 协议永久免费开源**，无广告、无账号绑定、彻底不联网。

如果这款工具帮你找文件更顺手、帮电脑省下宝贵内存，欢迎给仓库点一颗 **⭐ Star**，也欢迎扫码交流反馈或请作者喝杯咖啡 ☕：

<div align="center">
<table>
  <tr>
    <td align="center" width="50%" style="padding:16px">
      <img src="docs/images/wechat_contact.jpg" width="220" alt="微信联系作者" />
      <br /><br />
      <b>💬 微信联系作者</b><br />
      <sub>Bug 反馈 · 新功能建议 · 本地效率工具交流</sub>
    </td>
    <td align="center" width="50%" style="padding:16px">
      <img src="docs/images/wechat_reward.jpg" width="220" alt="川的赞赏码" />
      <br /><br />
      <b>☕ 请作者喝杯咖啡（川 的赞赏码）</b><br />
      <sub>您的每一份鼓励都是持续更新的动力</sub>
    </td>
  </tr>
</table>
</div>

---

## 📄 开源协议

本项目基于 [MIT License](LICENSE) 开源。

---

<sub><b>相关关键词 / Search Keywords</b>：Listary 替代 · Everything 替代 · Rust Windows 文件搜索 · 低内存文件搜索工具 · Quick Switch · 中文拼音文件搜索 · 安卓离线文件搜索 · 安卓最近保存文件 · 零联网文件管理器 · Fast Offline File Search Windows Android</sub>

