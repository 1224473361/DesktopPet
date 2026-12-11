# GitHub 目录按后缀下载

从 GitHub **tree** 或 **blob** 链接递归下载指定后缀的文件，支持断点续传与国内 raw 镜像。

## 依赖

```bash
pip install requests
```

（与仓库根目录其它脚本一致，仅需 `requests`。）

## 用法

```bash
cd back/get/github-tree-download

# Ultra Sun / Ultra Moon 全部 GIF
python github_tree_download.py ^
  --url "https://github.com/PokeAPI/sprites/tree/master/sprites/pokemon/versions/generation-vii/ultra-sun-ultra-moon" ^
  --ext gif ^
  --output-dir downloads/ultra-sun-ultra-moon

# 先看会下哪些文件
python github_tree_download.py --url "..." --ext gif --dry-run

# 多种后缀
python github_tree_download.py --url "..." --ext gif,png --ext webp
```

### 常用参数

| 参数 | 说明 |
|------|------|
| `--url` | GitHub tree/blob 完整 URL（必填） |
| `--ext` | 后缀，可多次指定或逗号分隔 |
| `--output-dir` | 保存目录，默认 `downloads` |
| `--workers` | 并发数，默认 3 |
| `--delay` | 请求间隔（秒），默认 0.4 |
| `--mirror` | `auto`（先 ghproxy 再直连）/ `ghproxy` / `raw` |
| `--dry-run` | 只列举，不下载 |
| `--state-file` | 断点 JSON，默认 `<output-dir>/.download_state.json` |

环境变量 `GITHUB_TOKEN` 或 `GH_TOKEN` 可提高 GitHub API 调用限额（列举目录时用）。

若 `api.github.com` 或 raw 直连失败（SSL/网络），可加：

```bash
python github_tree_download.py ... --api-via-ghproxy --no-verify-ssl
```

或设置环境变量 `GITHUB_API_VIA_GHPROXY=1`、`GITHUB_DOWNLOAD_INSECURE=1`。

## 说明

- 列举文件使用 [Git Trees API](https://docs.github.com/en/rest/git/trees)（`recursive=1`），一次请求拿到整棵子树下的 blob 路径。
- 下载地址为 `raw.githubusercontent.com`，与 GitHub 页面上的 Raw 一致。
- 本地已存在且非空的文件会跳过（可用 `--no-skip-existing-files` 关闭）。
