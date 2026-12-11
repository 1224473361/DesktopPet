# GIF → WebM 批量转换

将项目根目录 `resource/` 下全部 GIF 转为 VP9 透明 WebM，输出到 `resource-webm/`，**目录结构不变**（仅后缀改为 `.webm`）。

## 依赖

- Python 3.10+
- [ffmpeg](https://ffmpeg.org/)（含 `libvpx-vp9`，Windows 可用 gyan.dev 构建）

## 用法

```powershell
cd back/get/gif-to-webm
python convert_gifs_to_webm.py
```

可选参数：

- `--src` 源目录（默认 `../../resource`）
- `--dst` 输出目录（默认 `../../resource-webm`）
- `--force` 覆盖已有 WebM

转换完成后，在程序「设置」里把轮播/点击文件夹指向 `resource-webm/idle` 与 `resource-webm/click` 即可（开发环境若存在 `resource-webm/idle` 也会自动优先于 `resource`）。

编码参数参考 [dsh-pet-indesktop](https://github.com/MerZlin/dsh-pet-indesktop) 的 WebM 素材思路：`yuva420p` + VP9，体积通常明显小于 GIF。
