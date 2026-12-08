# Opens rustyfiles on a sample folder tree, with a settings folder of its own, and takes screenshots of what it shows: the
# folder list, the column view deep in the tree, the Shelf, the compact overlay and Home. For the Screenshots workflow.
param([string]$Exe, [string]$Out)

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
}
"@

New-Item -ItemType Directory -Force $Out | Out-Null
$Out = (Resolve-Path $Out).Path

# the sample tree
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

$config = Join-Path $env:RUNNER_TEMP 'rf-config'
New-Item -ItemType Directory -Force $config | Out-Null
$env:RUSTYFILES_CONFIG_DIR = $config
# the Tags column on, and a few files tagged (ids of the default tags: 1 red, 2 orange, 4 green, 5 blue)
Set-Content -Path (Join-Path $config 'settings.toml') -Value "[columns]`ntags = true"
$tagged = @{
    'c:\demo\informe final.pdf' = @{ path = 'C:\Demo\Informe final.pdf'; tags = @(1) }
    'c:\demo\logo.png' = @{ path = 'C:\Demo\Logo.png'; tags = @(5, 4) }
    'c:\demo\proyectos' = @{ path = 'C:\Demo\Proyectos'; tags = @(2) }
}
$defs = @(@{id=1;name='Kırmızı';color=0xFF453A}, @{id=2;name='Turuncu';color=0xFF9F0A}, @{id=3;name='Sarı';color=0xFFD60A}, @{id=4;name='Yeşil';color=0x30D158}, @{id=5;name='Mavi';color=0x0A84FF}, @{id=6;name='Mor';color=0xBF5AF2}, @{id=7;name='Gri';color=0x8E8E93})
@{ defs = $defs; items = $tagged; next_id = 8 } | ConvertTo-Json -Depth 5 | Set-Content -Path (Join-Path $config 'tags.json') -Encoding utf8
$env:RUSTYFILES_MULTI_INSTANCE = '1'

$shell = New-Object -ComObject WScript.Shell
function Shot([string]$name) {
    Start-Sleep -Seconds 2
    $b = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
    $bmp = New-Object System.Drawing.Bitmap $b.Width, $b.Height
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $g.CopyFromScreen($b.Location, [System.Drawing.Point]::Empty, $b.Size)
    $bmp.Save((Join-Path $Out "$name.png"), [System.Drawing.Imaging.ImageFormat]::Png)
    $g.Dispose(); $bmp.Dispose()
    Write-Host "shot $name"
}
function Keys([string]$k, [int]$wait = 1) {
    [W]::SetForegroundWindow($script:hwnd) | Out-Null
    $shell.SendKeys($k)
    Start-Sleep -Seconds $wait
}

$p = Start-Process -FilePath (Resolve-Path $Exe).Path -ArgumentList $demo -PassThru
for ($i = 0; $i -lt 60 -and $p.MainWindowHandle -eq 0; $i++) { Start-Sleep -Milliseconds 500; $p.Refresh() }
if ($p.HasExited) { throw "rustyfiles exited with $($p.ExitCode)" }
$script:hwnd = $p.MainWindowHandle
[W]::ShowWindow($hwnd, 3) | Out-Null   # maximized
[W]::SetForegroundWindow($hwnd) | Out-Null
Start-Sleep -Seconds 6
Shot '01-carpeta-etiquetas'

# a file dragged with the mouse to the window's right edge: the Shelf opens by itself, and takes it when let go there
function Drag([int]$x0, [int]$y0, [int]$x1, [int]$y1) {
    [W]::SetCursorPos($x0, $y0) | Out-Null; Start-Sleep -Milliseconds 300
    [W]::mouse_event(0x2, 0, 0, 0, [UIntPtr]::Zero); Start-Sleep -Milliseconds 300
    for ($i = 1; $i -le 30; $i++) {
        [W]::SetCursorPos([int]($x0 + ($x1 - $x0) * $i / 30), [int]($y0 + ($y1 - $y0) * $i / 30)) | Out-Null
        Start-Sleep -Milliseconds 40
    }
}
$b = [System.Windows.Forms.Screen]::PrimaryScreen.WorkingArea
Drag 310 332 ($b.Right - 12) 332
Start-Sleep -Milliseconds 800
Shot '02-raf-se-abre'
for ($i = 1; $i -le 10; $i++) { [W]::SetCursorPos($b.Right - 12 - $i * 10, 300) | Out-Null; Start-Sleep -Milliseconds 40 }
[W]::mouse_event(0x4, 0, 0, 0, [UIntPtr]::Zero)
Start-Sleep -Seconds 1
Shot '03-raf-con-archivo'
[W]::SetCursorPos(600, 650) | Out-Null

# the column view, deep in the tree: every folder from the drive is a column, the newest three fill the window
Keys '^l'
Keys "$deep{ENTER}" 3
Keys '^+3' 3
Shot '04-columnas'
Keys '{DOWN}'
Shot '05-columnas-seleccion'

# the Shelf, with the selected file put on it
Keys '^+s' 2
Shot '06-raf'

# Home
Keys '%{HOME}' 4
Shot '07-inicio'

# the compact overlay, from the command palette
Keys '^+p' 2
Keys 'compact' 2
Keys '{ENTER}' 4
Shot '08-compacta'

Stop-Process -Id $p.Id -Force -ErrorAction SilentlyContinue
Copy-Item (Join-Path $config '*.log') $Out -ErrorAction SilentlyContinue
