# sumi for Linux, preview

[简体中文](linux.zh-CN.md)

> [!WARNING]
> This is a preview. It has only been tested automatically on GitHub's virtual machines, **never on a real Linux computer, tablet or graphics card**. Try it with drawings you can afford to lose, and save often.

## Running it

You need 64-bit (x86_64) Linux with glibc 2.35 or newer: Ubuntu 22.04, Debian 12, Fedora 36 or later, for example.

- **AppImage**: make the file executable, then double-click it. Or in a terminal:

  ```
  chmod +x sumi-*-linux-x86_64.AppImage
  ./sumi-*-linux-x86_64.AppImage
  ```

- **tar.gz**: unpack it and run `sumi`. The archive also holds `sumi-mcp` for AI clients.

Chinese, Japanese and Korean text needs a font that has it. Noto Sans CJK is a good one:

| System | Command |
|---|---|
| Ubuntu, Debian | `sudo apt install fonts-noto-cjk` |
| Fedora | `sudo dnf install google-noto-sans-cjk-fonts` |
| Arch | `sudo pacman -S noto-fonts-cjk` |

If no window appears, start sumi from a terminal and read what it says. The usual cause is a missing `libxkbcommon-x11` (package `libxkbcommon-x11-0` on Ubuntu and Debian).

## Tablets

sumi reads pen pressure from the X server's XInput 2. There is nothing to set up: if other painting programs get pressure under X11, sumi should too. On a Wayland desktop sumi runs through XWayland by itself.

"Tablet: XInput 2" in the status bar means one was found. Some tablets are only found once the pen has come near them.

## Known limits

- AI clients cannot connect to the running window. `sumi-mcp` works in standalone mode.
- Pen tilt and rotation are not read.
- Canvas windows floated out of the main window get no pressure.
- Every start opens a new window; double-clicking a file does not open it in the one you have.
- The status bar shows no memory or disk usage.

## Where files are

| What | Where |
|---|---|
| Settings | `~/.config/sumi` |
| Assets, crash recovery, crash logs | `~/.local/share/sumi` |

`XDG_CONFIG_HOME` and `XDG_DATA_HOME` are respected.

## Feedback

Please report at [Issues](https://github.com/congyuemao/sumi/issues) with your distribution, desktop (X11 or Wayland), graphics card and tablet model. Reports that it works are welcome too.
