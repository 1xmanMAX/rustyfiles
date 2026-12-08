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
Shot '01-carpeta'

# the column view, deep in the tree: every folder from the drive is a column, the newest three fill the window
Keys '^l'
Keys "$deep{ENTER}" 3
Keys '^+3' 3
Shot '02-columnas'
Keys '{DOWN}'
Shot '03-columnas-seleccion'

# the Shelf, with the selected file put on it
Keys '^+s' 2
Shot '04-raf'

# Home
Keys '%{HOME}' 4
Shot '05-inicio'

# the compact overlay, from the command palette
Keys '^+p' 2
Keys 'Kompakt' 2
Keys '{ENTER}' 4
Shot '06-compacta'

Stop-Process -Id $p.Id -Force -ErrorAction SilentlyContinue
Copy-Item (Join-Path $config '*.log') $Out -ErrorAction SilentlyContinue
