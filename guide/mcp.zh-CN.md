# 让 AI 在 sumi 中作画（MCP）

[English](mcp.md)

`sumi-mcp.exe` 是一个通过标准输入输出运行的 MCP 服务器。支持 MCP 的 AI 客户端（Claude Desktop、Claude Code、Codex 等）连接后，即可新建画布、绘制笔画、管理图层、读写文件，并查看绘制结果。

它有两种运行模式：

- **独立模式**（不带参数）：服务器自行持有一张画布（启动时为 1024×1024 白底），无需打开窗口。
- **附着模式**（`--attach`）：连接到正在运行的 sumi 窗口，在窗口的当前文档上绘制，绘制过程逐笔可见。

## 配置

请将下面的路径替换为 `sumi-mcp.exe` 的实际位置。使用附着模式时加上 `"args": ["--attach"]`。

Claude Desktop 的 `claude_desktop_config.json`，或 Claude Code 项目里的 `.mcp.json`：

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

Codex 的 `~/.codex/config.toml`：

```toml
[mcp_servers.sumi]
command = 'C:\path\to\sumi-mcp.exe'
args = ["--attach"]
```

也可以不加 `--attach`，而是将环境变量 `SUMI_MCP_ATTACH` 设为 `true` 或 `1`（安装包的选项就是这样做的）。设为其他值或不设置时，服务器以独立模式启动。

## 附着模式

在窗口中勾选 **其他 → 允许 AI 连接（MCP）**。该选项默认关闭；关闭时不监听任何连接，并断开已连接的客户端。没有窗口在监听时，`--attach` 会报错退出，不会改用独立画布。

- 连接通过 Windows 命名管道建立，仅允许当前用户在本机访问，不使用网络端口。同一账户下的任何程序均可连接，工具拥有该账户的文件读写权限，并非沙箱。
- 每个用户同一时间只能有一个窗口开启连接；一个窗口最多同时连接 4 个客户端，第 5 个会报错退出。
- 多个客户端的调用依次排队执行。每个客户端的撤销、重做和检查点恢复均止于用户本人及其他仍在连接的客户端的步骤之前；客户端断开后，其留下的步骤可由他人撤销。
- AI 作画期间窗口锁定编辑，但仍可缩放、平移。点击状态栏的“停止”或按 Esc 会保留已完成的步骤；点击“继续”后才接受新的调用。AI 的每批操作在撤销历史里单独成步，`Ctrl+Alt+Z` / `Ctrl+Alt+Y` 整批撤销 / 重做。
- `new_document`、`open_file` 和检查点恢复会打开新标签，不改动原文档。
- 附着时另有三个窗口工具（`window_state`、`set_window_colors`、`set_window_swatches`），调色盘和参考图与窗口共用，见下表。

## 独立模式的崩溃恢复

独立模式的每一步均写入磁盘上的日志（`%LOCALAPPDATA%\sumi\history\mcp\`）。进程崩溃或被强制结束后，若 `document_info.recoverable` 大于零，可调用 `recover_session` 列出这些画布，再传入 `session_id` 继续绘制，撤销历史也一并恢复。

## 工具

| 工具 | 作用 |
| --- | --- |
| `new_document` | 新建空白画布并返回首个图层 ID；替换当前画布，不可撤销。`.sai2` 保留图层编号，修复非法或重复编号时在 `warnings` 中列明 |
| `document_info` | 读取画布尺寸、纸色、图层树、选区范围和撤销/重做状态 |
| `add_layer` | 在指定位置新建普通像素图层 |
| `add_folder` | 新建普通或穿透文件夹 |
| `add_symmetry_ruler` | 新建并激活对称尺图层，可指定中心、角度（0 为竖直轴）、分割数和轴对称 |
| `set_symmetry_ruler` | 修改指定对称尺的参数和像素对齐方式 |
| `add_perspective_ruler` | 新建并激活一、二或三点透视尺图层，可指定控制点、轴检测和消失点锁 |
| `set_perspective_ruler` | 修改透视尺的控制点、姿态、轴检测或消失点锁 |
| `add_perspective_grid` | 新建二点或三点透视网格，可指定底角、分割数和吸附模式 |
| `set_perspective_grid` | 修改透视网格的底角、分割数、吸附模式或整体平移 |
| `delete_layer` | 删除图层或文件夹及其内容 |
| `set_layer` | 修改名称、不透明度、可见性、混合、剪贴、锁定和选取来源等属性 |
| `duplicate_layer` | 复制图层或整个文件夹到原位置上方 |
| `merge_layers` | 向下合并、向下转写、合并可见图层或拼合图像 |
| `bucket_fill` | 按颜色或透明包围区域填充，支持闭合缝隙、扩展和取样来源 |
| `place_image` | 将文件或 base64 PNG 置入指定位置的新图层 |
| `pick_color` | 读取画布显示颜色或指定图层像素的颜色 |
| `move_layer` | 调整图层顺序，或移入/移出文件夹；可用 `to: "top"/"bottom"`、`above`、`below` 指定位置 |
| `group_layers` | 把同级图层按原顺序放进新文件夹 |
| `ungroup` | 解散文件夹，保留其中的图层 |
| `merge_folder` | 将文件夹内可见内容合成为一个像素图层 |
| `layer_mask` | 添加、删除、应用、反转、启用或禁用图层蒙版 |
| `get_layer_mask` | 读取蒙版灰度 PNG（白色显示、黑色隐藏）和启用状态 |
| `draw_stroke` | 用指定笔刷和压感点列画一笔。默认使用活动对称尺，显式传入 `symmetry` 可为这一笔指定独立对称 |
| `fill_layer` | 用颜色填满图层或当前选区，也可填蒙版 |
| `adjust_hue_saturation` | 调整像素图层的色相、饱和度和明度 |
| `adjust_brightness_contrast` | 调整像素图层的亮度、对比度和颜色强度 |
| `gaussian_blur` | 对像素图层应用高斯模糊 |
| `luminance_to_opacity` | 将亮度转换到不透明度，使白底变透明、暗线保留 |
| `list_assets` | 列出本机素材、分组成员及搜索目录。`shape` 为渗化，`brush_shape` 为图像笔形 |
| `create_asset_from_layer` | 从指定图层或其选区生成素材，返回名称和 BMP 路径 |
| `set_layer_effect` | 设置水彩边界、颜色二值化或移除图层效果 |
| `add_text` | 在指定位置新建可编辑文字图层 |
| `set_text` | 修改文字、字体、字号、颜色、粗斜体、竖排或位置 |
| `list_fonts` | 列出文字图层可用的系统字体 |
| `get_text` | 读取文字图层的位置、文本段、字体属性、矩阵和范围 |
| `add_pen_layer` | 新建用于可编辑线条的钢笔图层 |
| `add_shape_layer` | 新建用于填充矢量图形的形状图层 |
| `add_figure` | 在形状图层添加矩形、椭圆或三角形 |
| `pen_stroke` | 将带压感的笔画点列拟合成钢笔路径，支持普通/Ver.1/贝塞尔方式 |
| `pen_path` | 按节点创建钢笔曲线或折线，可指定笔压、尖角和贝塞尔控制柄 |
| `get_pen_paths` | 按叠放顺序读取钢笔或形状图层的路径、节点和范围 |
| `edit_pen_paths` | 删除、跨层取样擦除、移动、修改样式或替换节点；`action=pressure` 编辑独立笔压，`action=geometry` 复制、连接或变形路径及编辑方向柄 |
| `rasterize_layer` | 将钢笔、形状或文字图层转换为普通像素图层 |
| `set_paper` | 设置或移除图层纸张质感，可指定应用到钢笔线 |
| `outline` | 沿图层不透明区域边缘添加内侧、居中或外侧描边 |
| `gradient` | 在像素图层绘制线性渐变，可渐变到透明、反向或用 S 曲线 |
| `clear_layer` | 清除图层或选中部分；对蒙版则恢复显示 |
| `select` | 创建矩形、多边形、魔棒、图层不透明度或全画布选区 |
| `modify_selection` | 取消、反选、扩大、缩小或羽化当前选区 |
| `get_selection` | 读取选区范围，可附灰度选区 PNG |
| `move_pixels` | 按整像素移动图层；像素图层有选区时只移动选中部分 |
| `transform_layer` | 缩放、旋转、平移或按矩阵变换图层 |
| `warp_layer` | 将像素区域映射到四个角，进行自由变形或透视变形 |
| `grid_warp_layer` | 通过移动网格节点弯曲像素图像 |
| `flip_rotate_layer` | 水平/垂直翻转图层或旋转 90° |
| `change_canvas` | 翻转、旋转、改尺寸、重采样或按选区裁剪（`trim`）；`set_print` 修改 DPI 和显示单位，保留像素与选区。`resize` / `resample` 可传 `unit`（`pixels`、`inch`、`cm`、`mm`）及 `dpi` |
| `apply_commands` | 批量执行 `Command`；默认整批是一步撤销（`undo: "each"` 改为每条一步），出错即停，可选保留已完成部分或整批回滚（`on_error: "rollback"`），报告耗时 |
| `undo` | 撤销上一步修改，`steps` 一次撤销多步 |
| `redo` | 重做刚撤销的修改，`steps` 一次重做多步 |
| `scratch_paint` | 在调色盘（独立的小画布，不计入文档和撤销记录）上试笔、混色，返回整张调色盘的图 |
| `scratch_pick` | 从调色盘上取色；附着时与 `scratch_paint` 共用窗口便签薄的当前页，以原图像素为坐标，两者均返回 `pad: [宽, 高]` |
| `window_state` | 仅附着模式。读取前景色、背景色、当前工具及所有工具的组、格、编号和完整笔刷参数，列出当前色板、参考图和便签薄尺寸 |
| `set_window_colors` | 仅附着模式。用 `foreground`、`background` 设置窗口颜色，格式为 `#rrggbb` |
| `set_window_swatches` | 仅附着模式。用 `cells: [{index, color}]` 更新当前色板，`color: null` 清空，越界则整批拒绝 |
| `preview_brush` | 在独立卡片上并排试用 1–3 支笔。`background` 设纸色（默认白），`brushes[].color` 设每支笔的颜色。`bands` 接受 2–8 个从左到右排列的颜色，在四排笔迹的同一图层先铺色带，水彩可从中取色。颜色均为 `"#rrggbb"`。省略色带时只在第三排铺蓝、金两色 |
| `list_brush_presets` | 列出内置笔刷预设（铺色、厚涂、柔和混色、点彩、细线、薄罩染）和自己保存的预设，都带完整参数 |
| `save_brush_preset` | 为调好的笔刷命名并保存（保存在文件中，重启后仍保留），省略 brush 即删除 |
| `preview_paper` | 将一种纸张纹理按若干档强度并排以 1:1 显示，便于选择 `set_paper` 的强度 |
| `checkpoint` | 进程内检查点，可命名、列出、恢复、删除。画面有改动时每 5 分钟自动存一个（auto-1、auto-2…，保留 12 个）。能通过撤销记录恢复时使用撤销记录，否则以副本替换文档。进程退出后这些检查点随之消失。 |
| `recover_session` | 独立服务器的磁盘崩溃恢复。无参数列出异常结束的画布，含时间、尺寸、图层、日志步数和预览。传入列表里的 `session_id` 会替换当前画布，可在原会话基础上继续绘画、撤销或重做。替换操作不可撤销。 |
| `set_reference` | 设置 PNG / JPEG 参考图，供对照和取色。附着时 `path` 同时打开参考图窗口，`window` 可采用已有窗口的图 |
| `compare_view` | 同一画布区域、同一倍率对照画与参考图：并排、半透明叠加或只看参考图 |
| `get_canvas` | 返回画布 PNG，可缩放、查看局部、叠加坐标网格（如 `grid: 100` 表示每 100 个画布像素，上沿标 x、左沿标 y，返回实际间距）；`layers` 只看指定图层（不改变图层显示状态） |
| `open_file` | 打开 `.sai2` / `.psd` / `.psb`，替换当前画布，不可撤销 |
| `save_file` | 按扩展名保存 `.sai2` 或导出 `.psd` / `.psb`。仅 `.sai2` 可选 `verify: true`，写盘后读回比较；默认关闭 |
| `export_png` | 将拼合画布按原分辨率导出为 PNG |
| `export_bmp` | 导出 BMP，保留打印分辨率。透明画布默认 32 位，其余默认 24 位，可用 `alpha` 指定位深 |
| `export_tga` | 导出未压缩 TGA，位深与 `alpha` 参数同 BMP |
| `export_jpeg` | 将拼合画布导出为 JPEG，质量 1–100（默认 90），色度抽样 4:4:4（默认）或 4:2:0 |

`save_file` 的 `verification` 按图层编号核对数量、名称、层级顺序、属性及画布内像素，包括隐藏层和蒙版。`layers[].pixels` 是各层原始像素，文件夹的子层分别列出。`composite` 是含背景和效果的合成画面。两者均给出 `native_15`（预乘 RGBA，0–32768）及 `display_8`（与 PNG 相同的直通 RGBA，0–255）的最大通道差、差异像素数和范围 `[x0,y0,x1,y1]`（右、下边界不含）。`mismatched_layers` 列出任何被检出差异的图层编号，包括只差 1 级的层。`within_1_native_level` 表示元数据一致且各层、蒙版和合成的原生通道差均 ≤ 1。单层原生舍入可在叠层合成时累积。显示值通常相同，去预乘或跨过舍入边界时以实测值为准。核对期间保留当前文档和撤销历史。写盘成功但回读失败时，回复保留保存路径，原因见 `verification.error`。

坐标以画布左上角为原点，单位是像素。`draw_stroke`、`apply_commands`、`set_layer`、`fill_layer`、`bucket_fill`、`gradient`、`pen_stroke`、`pen_path`、`undo`、`redo` 可加 `preview`（`"auto"` 改动区域加周围、`"full"` 全图或 `[x0, y0, x1, y1]`），在同一回复中附上结果图，无需再调用 `get_canvas`。`apply_commands` 的 `dry_run: true` 仅试运行：返回结果（可附预览图）后将文档恢复原状；每批有编号 `batch`，改动类工具的回复都带 `changed_area`（改动范围）。参数单位：笔刷里的比例参数是 0–1（界面上的百分比除以 100），`set_paper` 的强度和各处的缩放是百分比，超出范围时，错误信息会说明单位。`draw_stroke`、`fill_layer`、`clear_layer` 可用 `target: "mask"` 操作蒙版；`draw_stroke` 还可用 `target: "selection"` 绘制/擦除选区。像素绘制和滤镜遵守选区和相应的图层锁；选区笔忽略图层锁。模糊、涂抹不能用于蒙版，散布在蒙版或选区上绘制时退化为圆点。

`document_info` 的图层列表按深度优先展开，同级从下到上，含 `id`、`parent`、`index`、`depth` 和图层类型等信息。省略 `brush` 或传入 `{}` 会使用 1 px 黑色铅笔。指定 `tool` 后，省略的笔刷参数从该工具的预设取得。基本组光栅笔刷的大小、浓度、硬度和压感开关与窗口的出厂设置相同。散布笔刷可用 `scatter.shape` 指定散布图案（`list_assets` 列出可用的图案）。除自带素材外，还会读取窗口设置中指定的素材文件夹，也可通过 `SUMI_SAI_ASSETS` 环境变量另行指定一个。
