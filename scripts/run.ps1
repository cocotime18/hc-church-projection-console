# P0-4：启动主控（= 运行 HC投影控制台）
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
Set-Location $root
if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
    Write-Host '[run] 未找到 cargo，请先完成 P0-1'
    exit 2
}
cargo run -p hc-supervisor -- @args