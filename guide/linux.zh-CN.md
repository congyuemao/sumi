# sumi Linux 试用版

[English](linux.md)

> [!WARNING]
> 这是试用版。它只在 GitHub 的虚拟机上自动测试过，**没有在真实的 Linux 电脑、数位板和显卡上验证过**。请先用不重要的画试用，并经常保存。

## 运行

需要 64 位（x86_64）的 Linux，glibc 2.35 或更高版本，例如 Ubuntu 22.04、Debian 12、Fedora 36 及以后的版本。

- **AppImage**：给文件加上可执行权限，再双击运行。或在终端中执行：

  ```
  chmod +x sumi-*-linux-x86_64.AppImage
  ./sumi-*-linux-x86_64.AppImage
  ```

- **tar.gz**：解压后运行其中的 `sumi`。压缩包里还有供 AI 客户端使用的 `sumi-mcp`。

系统需要中文字体才能正常显示中文界面，推荐 Noto Sans CJK：

| 系统 | 命令 |
|---|---|
| Ubuntu、Debian | `sudo apt install fonts-noto-cjk` |
| Fedora | `sudo dnf install google-noto-sans-cjk-fonts` |
| Arch | `sudo pacman -S noto-fonts-cjk` |

若启动后没有窗口，请在终端中运行并查看提示。最常见的原因是缺少 `libxkbcommon-x11`（Ubuntu、Debian 的软件包名为 `libxkbcommon-x11-0`）。

## 数位板

sumi 通过 X 服务器的 XInput 2 读取笔压，不需要设置。只要驱动能让其他绘画软件在 X11 下使用笔压，sumi 就应当能读到。在 Wayland 桌面中，sumi 会自动通过 XWayland 运行。

状态栏显示“数位板：XInput 2”表示已检测到。有些数位板要等笔第一次靠近板面后才会被检测到。

## 目前的限制

- AI 不能连接正在运行的窗口。`sumi-mcp` 的独立模式可以使用。
- 不读取笔的倾斜和旋转。
- 分离出去的浮动画布窗口没有笔压。
- 每次启动都会打开新的窗口，双击文件不会在已打开的窗口中显示。
- 状态栏不显示内存和磁盘占用。

## 文件位置

| 内容 | 位置 |
|---|---|
| 设置 | `~/.config/sumi` |
| 素材、崩溃恢复记录、崩溃日志 | `~/.local/share/sumi` |

设置了 `XDG_CONFIG_HOME` 或 `XDG_DATA_HOME` 时，以它们为准。

## 反馈

请到 [Issues](https://github.com/congyuemao/sumi/issues) 反馈，并写明发行版、桌面环境（X11 还是 Wayland）、显卡和数位板型号。能用也请告诉我们。
