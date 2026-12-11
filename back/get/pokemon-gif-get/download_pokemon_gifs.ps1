# 检查并安装依赖（使用阿里云镜像）
$package = "requests"
try {
    python -c "import requests" 2>&1 | Out-Null
    if ($LASTEXITCODE -ne 0) { throw "未安装" }
    Write-Host "requests 已安装"
} catch {
    Write-Host "正在安装 requests ..."
    python -m pip install requests --index-url https://mirrors.aliyun.com/pypi/simple/
}

# 运行下载脚本
python download_pokemon_gifs.py

Write-Host "按任意键退出..."
[void][System.Console]::ReadKey($true)
