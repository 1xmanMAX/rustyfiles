# Opens rustyfiles on a sample folder tree, with a settings folder of its own and PinDesk installed with sample data, and takes
# screenshots of what it shows. For the Screenshots workflow (a Windows runner: nothing here is meant for a real PC).
param([string]$Exe, [string]$Out)
# (PowerShell's names ignore case: nothing below may be called $exe, or it replaces this)
$rfExe = (Resolve-Path $Exe).Path

$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Windows.Forms, System.Drawing
Add-Type @"
using System;
using System.Runtime.InteropServices;
public static class W {
    [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr h, int cmd);
    [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
    [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
    [DllImport("user32.dll")] public static extern void mouse_event(uint f, uint dx, uint dy, uint d, UIntPtr e);
    [DllImport("user32.dll")] public static extern void keybd_event(byte vk, byte scan, uint f, UIntPtr e);
    [DllImport("user32.dll")] public static extern bool PostMessageW(IntPtr h, uint msg, IntPtr w, IntPtr l);
}
"@

New-Item -ItemType Directory -Force $Out | Out-Null
$Out = (Resolve-Path $Out).Path

# --- the sample tree ---------------------------------------------------------------------------------------------------------
$demo = 'C:\Demo'
$deep = Join-Path $demo 'Proyectos\Cliente A\2026\Diseno\Entregas'
New-Item -ItemType Directory -Force $deep | Out-Null
foreach ($d in 'Documentos', 'Fotos', 'Música', 'Descargas', 'Proyectos\Cliente B', 'Proyectos\Interno', 'Proyectos\Cliente A\2025', 'Proyectos\Cliente A\2026\Facturas') {
    New-Item -ItemType Directory -Force (Join-Path $demo $d) | Out-Null
}
foreach ($f in 'Notas.txt', 'Presupuesto.xlsx', 'Informe final.pdf', 'Logo.png', 'Contrato.docx') {
    Set-Content -Path (Join-Path $demo $f) -Value "muestra $f"
}
foreach ($f in 'Portada.png', 'Boceto 1.png', 'Boceto 2.png', 'Guía de estilo.pdf', 'Paleta.txt') {
    Set-Content -Path (Join-Path $deep $f) -Value "muestra $f"
}
foreach ($f in 'Brief.docx', 'Cronograma.xlsx') { Set-Content -Path (Join-Path (Split-Path $deep) $f) -Value "muestra $f" }

# --- rustyfiles' own settings folder, a few files tagged (default tag ids: 1 red, 2 orange, 4 green, 5 blue) -----------------
$config = Join-Path $env:RUNNER_TEMP 'rf-config'
New-Item -ItemType Directory -Force $config | Out-Null
$env:RUSTYFILES_CONFIG_DIR = $config
$env:RUSTYFILES_MULTI_INSTANCE = '1'
$tagged = @{
    'c:\demo\informe final.pdf' = @{ path = 'C:\Demo\Informe final.pdf'; tags = @(1) }
    'c:\demo\logo.png' = @{ path = 'C:\Demo\Logo.png'; tags = @(5, 4) }
    'c:\demo\proyectos' = @{ path = 'C:\Demo\Proyectos'; tags = @(2) }
}
$defs = @(@{id=1;name='Kırmızı';color=0xFF453A}, @{id=2;name='Turuncu';color=0xFF9F0A}, @{id=3;name='Sarı';color=0xFFD60A}, @{id=4;name='Yeşil';color=0x30D158}, @{id=5;name='Mavi';color=0x0A84FF}, @{id=6;name='Mor';color=0xBF5AF2}, @{id=7;name='Gri';color=0x8E8E93})
@{ defs = $defs; items = $tagged; next_id = 8 } | ConvertTo-Json -Depth 5 | Set-Content -Path (Join-Path $config 'tags.json') -Encoding utf8

# --- PinDesk: the public ZIP in its installed place, and sample data (chats, task lists, a sync group) --------------------------
$pdDir = Join-Path $env:LOCALAPPDATA 'Programs\PinDesk'
try {
    $zip = Join-Path $env:RUNNER_TEMP 'pindesk.zip'
    Invoke-WebRequest -Uri 'https://github.com/1xmanMAX/PINDESK-/releases/latest/download/PinDesk-Windows-x64.zip' -OutFile $zip
    $x = Join-Path $env:RUNNER_TEMP 'pindesk-x'
    Expand-Archive -Path $zip -DestinationPath $x -Force
    Write-Host "PinDesk zip: $((Get-Item $zip).Length) bytes"; Get-ChildItem $x -Recurse | ForEach-Object { Write-Host "  zip: $($_.FullName)" }
    $pdExe = Get-ChildItem $x -Recurse -File | Where-Object { $_.Name -ieq 'pindesk.exe' } | Select-Object -First 1
    New-Item -ItemType Directory -Force $pdDir | Out-Null
    Copy-Item (Join-Path $pdExe.DirectoryName '*') $pdDir -Recurse -Force
    Write-Host "PinDesk in $pdDir"; Get-ChildItem $pdDir | Select-Object -First 20 | ForEach-Object { Write-Host "  $($_.Name)" }
} catch { Write-Host "PinDesk download failed: $_" }
$pdRoot = if (Test-Path (Join-Path $pdDir 'pindesk.toml')) { $pdDir } else { Join-Path $env:APPDATA 'PinDesk' }
Write-Host "PinDesk data in $pdRoot"
$now = [DateTimeOffset]::UtcNow.ToUnixTimeMilliseconds()
$proj = Join-Path $pdRoot 'proyectos'
foreach ($id in 'p1', 'p2', 'g') { New-Item -ItemType Directory -Force (Join-Path $proj "$id\archivos") | Out-Null }
@{ proyectos = @(
    @{ id = 'p1'; nombre = 'Trabajo'; tocado = $now },
    @{ id = 'p2'; nombre = 'Casa'; tocado = $now - 60000 },
    @{ id = 'g'; nombre = 'Guardados'; guardados = $true; tocado = $now - 120000 }
) } | ConvertTo-Json -Depth 5 | Set-Content -Path (Join-Path $proj 'indice.json') -Encoding utf8
$l1 = @{ id = 'm1'; cuando = $now; clase = 'MINIAPP'; miniapp = 'tareas'; texto = "# Entrega cliente A`n- [ ] Revisar bocetos`n- [ ] Enviar la guía de estilo`n- [x] Llamar al cliente" } | ConvertTo-Json -Compress
$l2 = @{ id = 'm2'; cuando = $now - 5000; clase = 'MINIAPP'; miniapp = 'tareas'; texto = "# Compras`n- [ ] Leche`n- [ ] Pan integral" } | ConvertTo-Json -Compress
Set-Content -Path (Join-Path $proj 'p1\guardados.jsonl') -Value $l1 -Encoding utf8
Set-Content -Path (Join-Path $proj 'p2\guardados.jsonl') -Value $l2 -Encoding utf8
$sync = Join-Path $pdRoot 'sincro'
New-Item -ItemType Directory -Force $sync | Out-Null
@{ yo = @{ id = 'pc' }; codigo = 'ABC123'; miembros = @(@{ id = 'pc'; nombre = 'Este PC' }, @{ id = 'm1'; nombre = 'Móvil de Max' }, @{ id = 't1'; nombre = 'Tablet' }) } |
    ConvertTo-Json -Depth 5 | Set-Content -Path (Join-Path $sync 'identidad.json') -Encoding utf8
@{ cuando = $now; responden = @{ m1 = $true; t1 = $false } } | ConvertTo-Json -Depth 5 | Set-Content -Path (Join-Path $sync 'estado.json') -Encoding utf8

# --- helpers ------------------------------------------------------------------------------------------------------------------
$shell = New-Object -ComObject WScript.Shell
function Shot([string]$name) {
    Start-Sleep -Seconds 2
    $bb = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
    $bmp = New-Object System.Drawing.Bitmap $bb.Width, $bb.Height
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $g.CopyFromScreen($bb.Location, [System.Drawing.Point]::Empty, $bb.Size)
    $bmp.Save((Join-Path $Out "$name.png"), [System.Drawing.Imaging.ImageFormat]::Png)
    $g.Dispose(); $bmp.Dispose()
    Write-Host "shot $name"
}
function Front { [W]::SetForegroundWindow($script:hwnd) | Out-Null }
function Keys([string]$k, [int]$wait = 1) { Front; $shell.SendKeys($k); Start-Sleep -Seconds $wait }
function Click([int]$x, [int]$y, [switch]$Right) {
    [W]::SetCursorPos($x, $y) | Out-Null; Start-Sleep -Milliseconds 200
    if ($Right) { [W]::mouse_event(0x8, 0, 0, 0, [UIntPtr]::Zero); [W]::mouse_event(0x10, 0, 0, 0, [UIntPtr]::Zero) }
    else { [W]::mouse_event(0x2, 0, 0, 0, [UIntPtr]::Zero); [W]::mouse_event(0x4, 0, 0, 0, [UIntPtr]::Zero) }
    Start-Sleep -Milliseconds 600
}
function Step([string]$what, [scriptblock]$do) {
    try { & $do } catch { Write-Host "step '$what' failed: $_" }
}

# --- the program -------------------------------------------------------------------------------------------------------------
$p = Start-Process -FilePath $rfExe -ArgumentList $demo -PassThru
for ($i = 0; $i -lt 60 -and $p.MainWindowHandle -eq 0; $i++) { Start-Sleep -Milliseconds 500; $p.Refresh() }
if ($p.HasExited) { throw "rustyfiles exited with $($p.ExitCode)" }
$script:hwnd = $p.MainWindowHandle
Write-Host "rustyfiles pid $($p.Id) window $hwnd exited $($p.HasExited)"
Get-CimInstance Win32_Process | Where-Object { $_.Name -match 'rustyfiles|pindesk' } | ForEach-Object { Write-Host "  proc $($_.ProcessId) parent $($_.ParentProcessId) $($_.CommandLine)" }
Get-ChildItem $config | ForEach-Object { Write-Host "  config: $($_.Name)" }
[W]::ShowWindow($hwnd, 3) | Out-Null   # maximized
Front
Start-Sleep -Seconds 6
$b = [System.Windows.Forms.Screen]::PrimaryScreen.WorkingArea

Step 'folder' { Shot '01-carpeta-sin-columna-etiquetas' }

Step 'context menu' {
    Click 310 332 -Right
    Start-Sleep -Seconds 1
    Shot '02-menu-clic-derecho'
    Keys '{ESC}'
}

# a file dragged with the mouse to the right edge: the Shelf floats in over the list, takes it, and goes to a tab on the edge
Step 'shelf' {
    [W]::SetCursorPos(310, 362) | Out-Null; Start-Sleep -Milliseconds 300
    [W]::mouse_event(0x2, 0, 0, 0, [UIntPtr]::Zero); Start-Sleep -Milliseconds 300
    for ($i = 1; $i -le 30; $i++) { [W]::SetCursorPos([int](310 + ($b.Right - 12 - 310) * $i / 30), 362) | Out-Null; Start-Sleep -Milliseconds 40 }
    Start-Sleep -Milliseconds 800
    Shot '03-raf-aparece-al-borde'
    for ($i = 1; $i -le 10; $i++) { [W]::SetCursorPos($b.Right - 12 - $i * 10, 320) | Out-Null; Start-Sleep -Milliseconds 40 }
    [W]::mouse_event(0x4, 0, 0, 0, [UIntPtr]::Zero)
    Start-Sleep -Seconds 1
    Shot '04-raf-con-archivo'
    for ($i = 1; $i -le 10; $i++) { [W]::SetCursorPos(600 - $i * 20, 500) | Out-Null; Start-Sleep -Milliseconds 40 }
    Start-Sleep -Seconds 1
    Shot '05-raf-se-recoge-en-pestana'
}

# a file arriving in PinDesk (in a chat's received files) goes on the Shelf, marked PinDesk
Step 'received' {
    Set-Content -Path (Join-Path $proj 'p1\archivos\Foto del móvil.jpg') -Value 'jpg'
    Start-Sleep -Seconds 3
    Shot '06-pindesk-recibido-pestana'
    Click ($b.Right - 10) 400
    Start-Sleep -Seconds 1
    Shot '07-raf-abierto-con-pindesk'
    Click 982 166   # the Shelf's close button, so it does not cover the next pictures
}

# back and forward: the Browser Back key, then a WM_APPCOMMAND as a touchpad's swipe sends it
Step 'back/forward' {
    Keys '^l'
    Keys "$deep{ENTER}" 3
    Shot '08-carpeta-profunda'
    Front
    [W]::keybd_event(0xA6, 0, 0, [UIntPtr]::Zero); [W]::keybd_event(0xA6, 0, 2, [UIntPtr]::Zero)
    Start-Sleep -Seconds 2
    Shot '09-atras-tecla'
    [W]::PostMessageW($hwnd, 0x0319, $hwnd, [IntPtr](2 -shl 16)) | Out-Null
    Start-Sleep -Seconds 2
    Shot '10-adelante-gesto'
}

Step 'columns' {
    Keys '^+3' 3
    Shot '11-columnas'
}

# typing in the list: HyperSearch over every drive
Step 'search' {
    Click 600 300
    Keys 'boceto' 2
    # the runner's C: holds millions of files: the index takes a while, and the open search fills in once it is ready
    Start-Sleep -Seconds 40
    Shot '12-escribir-busca'
    Keys '{ESC}' 1
}

Step 'home' {
    Front
    Keys '%{HOME}' 4
    Shot '13-inicio-pindesk'
}

# the compact overlay: columns from the drives down
Step 'compact' {
    Keys '^+p' 2
    Keys 'compact' 2
    Keys '{ENTER}' 4
    Shot '14-compacta'
    Keys '{RIGHT}' 2
    Keys '{DOWN}{DOWN}' 2
    Keys '{RIGHT}' 2
    Shot '15-compacta-dentro'
}

Get-CimInstance Win32_Process | Where-Object { $_.Name -match 'rustyfiles|pindesk' } | ForEach-Object { Write-Host "  proc $($_.ProcessId) parent $($_.ParentProcessId) $($_.CommandLine)" }
Stop-Process -Id $p.Id -Force -ErrorAction SilentlyContinue
Get-ChildItem $config -Recurse | ForEach-Object { Write-Host "  config: $($_.FullName)" }
Copy-Item (Join-Path $config '*.log') $Out -ErrorAction SilentlyContinue
Copy-Item (Join-Path $env:APPDATA 'rustyfiles\*.log') $Out -ErrorAction SilentlyContinue
