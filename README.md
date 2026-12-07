<div align="center">

# HoverTranslate

基于 Rust 的 Windows 绿色单文件悬停翻译工具。
鼠标在单词上稍停片刻，气泡里直接出现释义、音标与真人发音；选区、截图、整段文本同样一键翻译。

![Platform](https://img.shields.io/badge/platform-Windows%2010%2F11%20x64-blue)
![Language](https://img.shields.io/badge/language-Rust-orange)
![License](https://img.shields.io/badge/license-MIT-green)

</div>

## 特性

- **单个 EXE，免安装**：无安装程序、不写注册表（除可选的开机启动快捷方式）、静态链接运行库
- **跨程序取词**：浏览器、记事本、Office、播放器字幕、图片查看器都能用，不依赖浏览器扩展
- **四种取词方式**：悬停取词、点选翻译（启动后默认开启）、选区翻译、截图翻译（本地 OCR）
- **本地识别**：截图与 OCR 全部在本机完成，屏幕图像不会上传
- **按需联网**：只有缓存未命中时，才把识别出的文字发送给你配置的翻译服务
- **隐私模式**：一键停止写入任何缓存，发音音频播完即删
- **排除名单**：密码管理器等应用里自动不取词
- **快捷键全部可自定义**，冲突自动提示
- **可彻底删除**：所有数据都在 EXE 同级的 `Data` 目录，删掉文件夹即卸载干净

技术实现：纯 Win32/WinRT（`windows` crate），GDI 自绘界面，WinHTTP 网络层（仅 HTTPS），
MCI 播放音频 + SAPI 语音兜底，DPAPI 加密 API Key——没有第三方网络/音频/UI 库，
也没有 WebView、Electron 或任何浏览器内核。

## 快速开始

1. 从 [Releases](../../releases) 下载 `HoverTranslate.exe`（或按下面的方法自行构建），
   放到一个**可写**的文件夹（例如 `D:\Tools\HoverTranslate\`）。
2. 双击运行。程序不显示主窗口，只在系统托盘常驻，并弹出「启动成功」提示。
3. 启动后默认处于**点选翻译模式**：把鼠标移到任意单词上稍停约 0.3 秒，气泡即出现；
   按 `Esc` 或再点一次托盘菜单「翻译光标下的词」可退出点选模式（恢复悬停自动翻译）。
4. 默认使用 **MyMemory** 免费公共接口，无需 Key 即可试用；长期使用建议在设置中换成
   DeepL 或 OpenAI 兼容接口。

> 详细的功能说明、设置项参考、常见问题见 **[docs/使用指南.md](docs/使用指南.md)**。

## 从源码构建

需要 Windows 10/11 x64 与 Rust 1.70+（MSVC 或 MinGW 工具链均可）：

```bat
git clone https://github.com/aaaaawwweeeeee/HoverTranslate.git
cd HoverTranslate
cargo build --release
```

或直接运行 `build.bat`（编译并把产物复制到 `dist\`）。

- 产物：`target\release\HoverTranslate.exe`（约 1 MB，静态链接 CRT，目标机器无需运行库）。
- 仅依赖 5 个 crate：`windows`、`serde`、`serde_json`、`sha2`、`zeroize`；
  `vendor\proc-macro2` 是打过补丁的本地副本（构建脚本对「探测目录清理失败」不再致命）。
- MSVC 工具链需要 Windows SDK 中的 `rc.exe`，MinGW 需要 `windres`；
  找不到资源编译器时只跳过图标/清单嵌入，不影响编译。

## 文档

| 文档 | 内容 |
| --- | --- |
| [docs/使用指南.md](docs/使用指南.md) | 安装、四种取词模式、快捷键、托盘菜单、设置项参考、翻译服务配置、隐私说明、故障排查、FAQ |

## 许可

[MIT](LICENSE)
