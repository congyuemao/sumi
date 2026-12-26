<div align="center">

<img src="guide/images/jiangnan-dusk-painting.webp" alt="AI 在 sumi 中逐笔绘制黄昏的江南水乡：挂着红灯笼的白墙民居、石拱桥、乌篷船和垂柳" width="100%">

# sumi 墨

**一款操作方式与 SAI 2 相近的 Windows 绘画软件——AI 也能执笔作画。**

[![Release](https://img.shields.io/github/v/release/congyuemao/sumi?style=flat-square&color=c9463a)](https://github.com/congyuemao/sumi/releases)
[![Build](https://img.shields.io/github/actions/workflow/status/congyuemao/sumi/build.yml?style=flat-square&label=build)](https://github.com/congyuemao/sumi/actions/workflows/build.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-2f3436?style=flat-square)](LICENSE)
![Windows 10 | 11](https://img.shields.io/badge/Windows-10%20%7C%2011-5b6468?style=flat-square&logo=windows)
![Made with Rust](https://img.shields.io/badge/made%20with-Rust-9aa2a6?style=flat-square&logo=rust)
![MCP built in](https://img.shields.io/badge/MCP-built%20in-c9463a?style=flat-square)

[English](README.md) · **简体中文**

[下载](https://github.com/congyuemao/sumi/releases) · [使用说明](guide/usage.zh-CN.md) · [让 AI 作画](guide/mcp.zh-CN.md) · [更新记录](CHANGELOG.zh-CN.md)

</div>

> [!NOTE]
> 上面的动图是 **AI 通过 sumi 内置的 MCP 服务器，在 sumi 中逐笔作画**的过程。AI 先按一点透视布置场景，再像画手一样作画：在有色底上打草稿，大笔铺出天空和水面，再顺着形体一笔笔画出墙面、屋顶和倒影，然后是窗户、灯笼、乌篷船和垂柳，最后加上光影；每画完一部分都查看画面、改正问题。全程只用 sumi 自带的圆头笔刷，没有粘贴任何现成的图片，每一帧都由 sumi 自己导出。AI 编写的绘制脚本见 [`scripts/paint_jiangnan.py`](scripts/paint_jiangnan.py)，运行该脚本即可看到同一幅画逐步成形（[静态大图](guide/images/jiangnan-dusk.png)；更早、更简单的一幅：[水墨山水](guide/images/ink-landscape.png)）。

<img src="guide/images/sumi-window-zh.png" alt="打开着江南水乡画作的 sumi 窗口：左侧是导航器、图层面板、色轮、工具栏和笔刷设置，右侧是画布" width="100%">

## ✨ 为什么选择 sumi

<table>
<tr>
<td width="50%" valign="top">

### 🖌️ 上手即熟悉
熟悉 SAI 2 的操作方式，就能很快上手 sumi：面板、工具格子、笔刷设置、手抖修正、快捷键，都是熟悉的样子。sumi 可打开和保存 `.sai2` 文件，原有的作品可以继续画下去。

</td>
<td width="50%" valign="top">

### 🤖 AI 可以在其中作画
内置的 [MCP](https://modelcontextprotocol.io) 服务器提供 77 个工具，AI 助手可以新建画布、绘制笔画、管理图层、读写文件；既可以使用独立画布，也可以连接到正在使用的窗口，让你看着它一笔一笔地画。

</td>
</tr>
<tr>
<td valign="top">

### ⚡ 运行迅速
笔刷速度比早期版本提升 2–20 倍，图层合成按行条在全部 CPU 核心上并行进行；可选的 GPU 显示会自动比较 CPU 与 GPU 的速度并采用较快者。绘制结果逐像素保持不变。

</td>
<td valign="top">

### 🛟 不会丢失作品
绘制的每一步都会实时记录到磁盘。软件崩溃后，画作可连同撤销历史一并恢复；重新打开用 sumi 保存的 `.sai2` 文件时，仍可撤销之前的操作。

</td>
</tr>
<tr>
<td valign="top">

### 🌏 支持多种语言
简体中文、繁体中文（台湾）、英语、日语、韩语、俄语、乌克兰语、德语、法语、西班牙语、葡萄牙语（巴西）、印尼语和越南语，默认跟随系统语言，可随时切换。

</td>
<td valign="top">

### 🔒 轻量、私密
一个约 20 MB 的压缩包，无需安装，无需账号，不收集任何数据，全程不联网。设置和历史记录仅保存在用户目录下的两个文件夹中。

</td>
</tr>
</table>

## 🎨 主要功能

| | |
| --- | --- |
| **笔刷** | 铅笔、喷枪、笔、水彩笔、马克笔、橡皮擦、模糊、涂抹、二值笔、像素笔、散布、特效笔和鬃毛笔刷；笔压、混色、手抖修正、笔刷形状、纹理和纸张质感，并附带一套原创素材 |
| **图层** | 文件夹、剪贴蒙版、图层蒙版、锁定、32 种混合模式，以及纸张质感、水彩边界等图层效果 |
| **钢笔、形状和文字图层** | 可编辑的矢量线条和形状；直接在画布上输入文字，支持竖排 |
| **选区与变形** | 选择框、套索、魔棒、选区笔；移动、变形、自由变形、网格变形；尺子、对称尺、透视尺和透视网格 |
| **文件** | 读写 `.sai2`，打开 SAI Ver.1 的 `.sai`，导入和导出 PSD/PSB，导出 PNG、JPEG、BMP、TGA，内置文件查看器 |
| **视图** | 同一画作的多个视图、还原模式下的子窗口、可分离和隐藏的面板、可自定义的快捷键 |
| **AI** | 独立画布或连接窗口两种模式，同一窗口最多可连接 4 个 AI 客户端，各客户端的撤销互不干扰 |

## 🚀 快速开始

1. 在 [Releases](https://github.com/congyuemao/sumi/releases) 页面下载 `sumi-<版本>-windows-x64.zip`。
2. 解压到任意位置，双击 `sumi.exe` 即可使用，无需安装。
3. 如果电脑上装有 SAI，首次启动时 sumi 会询问是否导入其工具和素材（仅读取，不作修改）。

sumi 需要 64 位的 Windows 10 或 11。更多内容见[使用说明](guide/usage.zh-CN.md)。

## 🤖 让 AI 作画

在支持 MCP 的客户端（Claude Desktop、Claude Code、Codex 等）中添加 `sumi-mcp.exe`：

```json
{
  "mcpServers": {
    "sumi": {
      "command": "C:\\path\\to\\sumi-mcp.exe",
      "args": ["--attach"]
    }
  }
}
```

使用 `--attach` 并在窗口中勾选 **其他 → 允许 AI 连接** 后，AI 会在你当前打开的画作上作画，你可以实时观看；它的每一次修改都是一个撤销步骤，可以保留，也可以撤回。不加该参数时，AI 使用自己的独立画布。全部工具见 [MCP 使用说明](guide/mcp.zh-CN.md)。

sumi 也登记在 [Glama 的 MCP 服务器目录](https://glama.ai/mcp/servers/congyuemao/sumi)中。

[![sumi 在 Glama 上的 MCP 服务器评分](https://glama.ai/mcp/servers/congyuemao/sumi/badges/score.svg)](https://glama.ai/mcp/servers/congyuemao/sumi)

## 🛠️ 从源码构建

需要 [Rust](https://www.rust-lang.org/) 1.88 或更新版本。

```powershell
cargo build --release -p sumi-app -p sumi-mcp
cargo test --workspace
```

`target/release/sumi.exe` 是窗口程序，`sumi-mcp.exe` 是 MCP 服务器；`scripts/package.ps1` 用于生成发布包。

| crate | 用途 |
| --- | --- |
| `sumi-core` | 不含界面的绘画核心：图块、图层树、笔刷、选区、变形、钢笔/形状/文字、合成、可撤销的命令 |
| `sumi-format` | `.sai2`、SAI Ver.1、PSD/PSB 及图像文件的读写；崩溃恢复所用的快照和日志 |
| `sumi-gpu` | GPU 合成与显示（wgpu） |
| `sumi-mcp` | MCP 服务器 |
| `sumi-app` | 窗口程序（egui） |
| `sumi-bench` | 性能基准 |

## 💛 站在 GrazySAI 的肩膀上

**没有 [GrazySAI](https://github.com/grazyping/GrazySAI)，就没有 sumi。** 在此向它的作者 [grazyping](https://github.com/grazyping) 致以最诚挚的谢意。

GrazySAI 是一款免费、开源的绘画软件，手感与笔刷引擎以 PaintTool SAI 2 为蓝本，是一项了不起的工作。许多项目做到“看起来差不多”便止步，GrazySAI 却细致地观察真实程序的表现，逐项测量，用平实的语言记录下来，并一次又一次地用实际结果核对自己的实现。它能绘画、能做动画、能处理 3D，可在 Windows、Linux 和 FreeBSD 上运行，支持十种界面语言，并以 MIT 许可证将这一切无偿分享。

正是这份慷慨，让 sumi 得以诞生。sumi 中相当多的部分直接源自 GrazySAI 的代码和文档：

- 🖌️ **笔刷引擎**：笔触的生成方式、颜料与画布的混色、手抖修正、工具预设；
- 🗂️ **图层树**：文件夹、剪贴、蒙版及其合成方式，包括 GPU 的混合着色器；
- 💾 **`.sai2` 的读写**、PSD 支持、文件缩略图和文件查看器；
- ✂️ **选区、变形、网格变形和重采样**，以及保证其正确性的测试；
- 🌏 **sumi 的多语言体系**：翻译文件的设计和各语言的译文本身。为向这份工作致敬，sumi 提供与 GrazySAI 相同的十种语言，另加繁体中文、印尼语和越南语。

每个源自 GrazySAI 的文件都在开头注明了出处，[THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md) 列出了全部文件及 GrazySAI 的许可证。

**谢谢你，grazyping。** 如果你喜欢 sumi，请也去给 GrazySAI 点一颗 ⭐——它比我们更值得。

## 🙏 同样感谢

- [egui / eframe](https://github.com/emilk/egui)：绘制每一个面板、按钮和对话框的即时模式界面库。
- [wgpu](https://github.com/gfx-rs/wgpu)：窗口显示，以及 sumi 可选的 GPU 显示背后的图形接口。
- [rmcp](https://github.com/modelcontextprotocol/rust-sdk) 与 [Tokio](https://tokio.rs)：MCP 服务器及其运行时。
- [serde](https://serde.rs)、[schemars](https://github.com/GREsau/schemars)、[ab_glyph](https://github.com/alexheretic/ab-glyph) 与 [ttf-parser](https://github.com/harfbuzz/ttf-parser)、[png](https://github.com/image-rs/image-png)、[zune-jpeg](https://github.com/etemesi254/zune-image)、[flate2](https://github.com/rust-lang/flate2-rs)、[rfd](https://github.com/PolyMeilex/rfd)、[arboard](https://github.com/1Password/arboard)，以及 `Cargo.lock` 中的其他每一个库。完整列表和各自的许可证见发布包中的 `THIRD-PARTY-LICENSES.txt`，也可在 **其他 → 关于 sumi** 中查看。
- [sai2-parser](https://github.com/mishiki/sai2-parser) 与 [SAI2 格式规范](https://github.com/photopea/SAI2-specification)：感谢它们记录了 `.sai2` 文件的结构。

## 🤝 参与贡献

欢迎报告问题和修正译文。较大的改动请先开 issue 讨论。详见 [CONTRIBUTING.zh-CN.md](CONTRIBUTING.zh-CN.md)。

## 🔏 代码签名政策

免费代码签名由 [SignPath.io](https://about.signpath.io/) 提供，证书由 [SignPath Foundation](https://signpath.org/) 颁发（Free code signing provided by SignPath.io, certificate by SignPath Foundation）。

- 提交者与审核者：[Congyue Mao](https://github.com/congyuemao)
- 批准者：[Congyue Mao](https://github.com/congyuemao)

发布包由本仓库的 [GitHub Actions 工作流](.github/workflows/build.yml)根据打了标签的源码构建，每一次签名请求都经人工批准。签名从 1.0.0 之后的版本开始，前提是 SignPath Foundation 接受本项目；1.0.0 本身未签名。

隐私：除非用户或安装、操作本程序的人明确要求，本程序不会向其他联网系统传输任何信息。

## 📜 许可证

本项目采用 MIT 许可证，见 [LICENSE](LICENSE)。移植自 GrazySAI 的代码保留其原有的 MIT 声明，见 [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md)。

sumi 是独立的开源项目，与 SYSTEMAX Software Development 及 PaintTool SAI 无任何关联；PaintTool SAI 是 SYSTEMAX Software Development 的产品。
