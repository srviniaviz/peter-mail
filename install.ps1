# Instala o Peter Mail para o usuário atual (sem precisar de administrador).
#   powershell -ExecutionPolicy Bypass -File install.ps1            -> instala
#   powershell -ExecutionPolicy Bypass -File install.ps1 -Uninstall -> remove
param([switch]$Uninstall, [switch]$NoDesktop)
$ErrorActionPreference = 'Stop'

$dest     = Join-Path $env:LOCALAPPDATA 'Programs\PeterMail'
$exe      = Join-Path $dest 'peter-mail.exe'
$menu     = Join-Path ([Environment]::GetFolderPath('Programs')) 'Peter Mail.lnk'
$desktop  = Join-Path ([Environment]::GetFolderPath('Desktop')) 'Peter Mail.lnk'

if ($Uninstall) {
    Get-Process peter-mail -ErrorAction SilentlyContinue | Stop-Process
    Remove-Item $menu, $desktop -ErrorAction SilentlyContinue
    Remove-Item $dest -Recurse -ErrorAction SilentlyContinue
    Remove-ItemProperty 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run' -Name PeterMail -ErrorAction SilentlyContinue
    Write-Host 'Peter Mail removido. Suas contas e o cache continuam em %APPDATA%\PeterMail (apague a pasta se quiser).'
    return
}

$src = Join-Path $PSScriptRoot 'target\release\peter-mail.exe'
if (-not (Test-Path $src)) { $src = Join-Path $PSScriptRoot 'peter-mail.exe' }
if (-not (Test-Path $src)) { throw "peter-mail.exe não encontrado. Rode 'cargo build --release' antes." }

Get-Process peter-mail -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $exe } | Stop-Process
New-Item -ItemType Directory -Force $dest | Out-Null
Copy-Item $src $exe -Force

$shell = New-Object -ComObject WScript.Shell
$links = @($menu)
if (-not $NoDesktop) { $links += $desktop }
foreach ($l in $links) {
    $s = $shell.CreateShortcut($l)
    $s.TargetPath = $exe
    $s.WorkingDirectory = $dest
    $s.IconLocation = "$exe,0"
    $s.Description = 'Peter Mail'
    $s.Save()
}
Write-Host "Peter Mail instalado em $dest (atalho no menu Iniciar$(if (-not $NoDesktop) {' e na área de trabalho'}))."
