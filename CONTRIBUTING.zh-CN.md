# 参与 sumi

[English](CONTRIBUTING.md)

sumi 由一人利用业余时间维护。

## 报告问题

请提交 issue，并写明：

- sumi 的版本（其他 → 关于 sumi）和 Windows 版本；
- 重现问题的具体步骤；
- 期望的结果和实际的结果；
- 若程序曾经崩溃，请附上崩溃日志（`%LOCALAPPDATA%\sumi\logs\` 中最新的文件，下次启动时状态栏也会显示其位置）。附上前可先打开查看内容。

与特定文件有关的问题，最好附上该文件；如不便公开，请说明文件的大致情况（尺寸、图层数、使用的图层类型）。

## 翻译

界面文字位于 `crates/sumi-app/src/i18n/lang/<语言>.txt`，每行格式为 `中文原文 = 译文`。改进译文可直接提交 pull request。译文须保留原文中 `{name}` 之类的占位符和菜单的 `&` 快捷字母。

## 代码

小问题的修正可直接提交 pull request。较大的改动（新功能、改变现有行为、新增依赖）请先提交 issue 讨论，以免徒劳。

提交前请确认以下命令均通过：

```
cargo fmt --all
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

- 改变绘制结果或文件内容的修改请附带测试。
- 不接受从 PaintTool SAI 或其他闭源软件中提取的代码、图片、素材或文字。
- 提交的代码按本仓库的 MIT 许可发布。
