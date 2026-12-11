# 桌面宠物（Rust 单文件版）

透明无边框置顶的桌面宠物。**一个 `DesktopPet.exe` 就是全部**——内置 1 段待机 + 1 段点击动画兜底，其余动画由你自己选文件夹目录，程序会记住你的选择。运行时纯 Rust 解码 WebM 透明动画，不需要 ffmpeg、不需要资源文件夹。

## 设计目标

**原样展示**：播放器不缩放、不拉伸任何动画。窗口尺寸始终等于素材自身的像素尺寸——`45×49` 的精灵就按 `45×49` 显示，`384×384` 的动画就按 `384×384` 显示；切换动画时窗口自动改变大小，但位置保持不变。程序只负责透明合成与按原始帧率播放，不做画布适配或居中缩放。

## 特性

- **单文件、零外部依赖**：exe 约 **1.3 MB**，双击即用，可发给任何人。
- **原样尺寸**：每段动画按自身像素尺寸展示，不缩放、不拉伸；窗口随动画尺寸变化，位置不变。
- **自选动画目录**：右键 →「动画目录设置」，添加任意多个存放 `.webm` 的文件夹（轮播 / 点击分开）；选择会保存在 exe 同级的 `pet_config.json`，下次启动自动加载。
- **纯 Rust 运行时解码**：WebM 的 VP9 透明动画（alpha 存在 BlockAdditions 里）由内置解码器实时解出，无需外挂 ffmpeg，透明背景正确；按 WebM 原始时间戳播放（例如 33fps 动画不会被降成 12fps），并缓存最近解码的 8 段动画。
- **洗牌式随机轮播**：每 5 秒随机切换一段待机动画，一轮内不重复，播完重新洗牌。
- **交互**：拖拽移动、单击播放点击动画（播完自动回到待机）、右键菜单（隐藏 / 动画目录设置 / 退出）、系统托盘图标。

## 运行

直接双击 `DesktopPet.exe`（`target/release/DesktopPet.exe`）。首次运行没有任何配置时，播放内置的兜底动画。

设置动画目录：

1. 在宠物上**右键** →「动画目录设置…」
2. 在「轮播动画目录」或「点击动画目录」卡片里，点「+ 浏览添加…」选择文件夹（可反复点，添加多个目录；每项右侧的 `×` 可移除单个目录，「清空」可一键清除；目录较多时可在卡片内滚动鼠标滚轮查看）
3. 点「保存设置」（右上 `×`、`取消` 或 `Esc` 放弃更改）

程序会把每个目录里的 `*.webm` 加入轮播/点击池，并把目录列表写入 `pet_config.json`。

### pet_config.json 示例（exe 同级，自动生成）

```json
{
  "idle_dirs": [
    "D:/pets/idle",
    "E:/animations/待机"
  ],
  "click_dirs": [
    "D:/pets/click"
  ],
  "disable_builtin": false
}
```

| 字段 | 说明 |
| --- | --- |
| `idle_dirs` | 轮播动画目录列表，每个目录下的 `*.webm` 参与随机轮播 |
| `click_dirs` | 点击动画目录列表，点击宠物时随机取一个播放 |
| `disable_builtin` | `true` 时不使用内置的 1+1 兜底动画（默认 `false`） |

> 只扫描每个目录的**第一层**（不递归子目录）。把要用的 `.webm` 直接放进所选目录即可。

## 打包 / 构建命令

在 PowerShell 里执行：

```powershell
cd D:\workspace\py\desk-top-pet

# 正式构建（Release，产出单文件 exe）
cargo build --release

# 成品：target\release\DesktopPet.exe （约 1.3MB，单文件，可直接分发）
```

清理后重新完整构建：

```powershell
cargo clean
cargo build --release
```

## 从源码构建：更换内置动画 / 图标

默认的 `src/assets.bin`（内置 1 待机 + 1 点击）和 `src/icon.dib` 已提交，常规 `cargo build --release` 无需 Python。仅在想换掉内置兜底动画或图标时才需要下列步骤（需要本机有 ffmpeg / Python）：

```powershell
# 1) 换内置动画：编辑 tools\build_assets.py 里的 IDLE_FILES / CLICK_FILES，然后
python tools\build_assets.py          # 重新生成 src\assets.bin

# 2) 换图标：替换 resource-webm\favicon.ico，然后
python tools\build_icon.py            # 重新生成 src\icon.dib

# 3) 重新构建
cargo build --release
```

- `build_assets.py`：用 ffmpeg 把选中的 WebM 预解码成 282×320@12fps 的 RGBA 帧，逐帧 zlib 压缩成 `assets.bin`；exe 里只保留这几段作为兜底。
- 其余海量动画走「自选目录 + 运行时解码」路径，不需要也不应该塞进 exe。
- exe 文件图标由 `build.rs` 调用 Windows SDK 的 `rc.exe` 从 `resources.rc` 嵌入；窗口与托盘图标由 `src/icon.rs` 运行时从 `src/icon.dib` 创建。

## 技术说明

- **运行时解码**（`src/webm.rs`）：自写 EBML 解析器把 WebM 每个 BlockGroup 拆成主色帧 + alpha 帧，用纯 Rust 的 `rusty_vp9` 分别解码（YUV420 与灰度），再合成 RGBA；合成结果直接采用 VP9 解码帧的原始宽高，不再做任何缩放；同时读取 `TimecodeScale` / Cluster / Block 时间戳，保留原始帧间隔播放；后台线程解码并缓存最近 8 段，主线程只在帧切换时重绘，切换不卡 UI。
- **透明渲染**（`src/render.rs`）：32bpp DIBSection + `UpdateLayeredWindow`，写入前按 `AC_SRC_ALPHA` 做预乘 alpha；切段时按动画原始尺寸重建 DIB 并调整窗口大小。
- **内置资源**（`src/assets.rs`）：`assets.bin` 里的兜底动画逐帧 zlib 压缩，`miniz_oxide` 解压。
- **配置**（`src/config.rs`）：手写极简 JSON 读写，避免 serde 增大体积。
- **设置窗口**（`src/settings.rs` + `src/gfx.rs` + `src/theme.rs`）：参考 `cursor-use-stat` 的全自绘卡片式界面——圆角无标题栏窗口、渐变背景、GDI+ 抗锯齿圆角、hover 反馈、DPI 自适应；目录用列表卡片管理（添加/移除/清空、滚轮滚动），文件夹选择走 `SHBrowseForFolder`。
- Release 配置：`opt-level="z"` + LTO + `codegen-units=1` + `panic=abort` + strip + 静态 CRT；工具链 `rustc 1.99.1` / `x86_64-pc-windows-msvc`。

## 目录结构

```
src/
  main.rs       入口、消息循环、交互、动画调度
  webm.rs       WebM EBML 解析 + VP9 alpha 运行时解码 + RGBA 合成
  assets.rs     内置兜底动画（assets.bin）解析
  render.rs     透明分层窗口渲染
  config.rs     pet_config.json 读写 + 目录扫描
  settings.rs   动画目录设置对话框（全自绘卡片界面）
  gfx.rs        GDI+ 抗锯齿圆角绘制
  theme.rs      界面配色
  tray.rs       系统托盘
  icon.rs       窗口/托盘图标
  assets.bin    内置兜底动画数据
  icon.dib      内置图标位图
tools/
  build_assets.py  生成 assets.bin（换内置动画时用）
  build_icon.py    生成 icon.dib（换图标时用）
  probe_alpha.py   开发期 POC：验证 WebM alpha 结构
```

## 说明

- 原始素材目录 `resource-webm/`（约 112 MB）、`back/`、`resource/`、`resource - 副本/` 仅为开发素材，不参与分发；用户通过目录设置指向自己的 WebM 文件夹。
- 动画统一按 282×320 显示（内置与运行时解码都会缩放到该尺寸），窗口大小固定。
