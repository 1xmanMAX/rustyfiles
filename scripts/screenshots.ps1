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
foreach ($d in 'Documentos', 'Fotos', 'Música', 'Descargas', 'Clientes antiguos', 'Proyectos\Cliente B', 'Proyectos\Interno', 'Proyectos\Cliente A\2025', 'Proyectos\Cliente A\2026\Facturas') {
    New-Item -ItemType Directory -Force (Join-Path $demo $d) | Out-Null
}
foreach ($f in 'Notas.txt', 'Presupuesto.xlsx', 'Informe final.pdf', 'Logo.png', 'Contrato.docx') {
    Set-Content -Path (Join-Path $demo $f) -Value "muestra $f"
}
foreach ($f in 'Portada.png', 'Boceto 1.png', 'Boceto 2.png', 'Guía de estilo.pdf', 'Paleta.txt', 'boceto.ico', 'boceto-cache.tmp', '~$Boceto.docx') {
    Set-Content -Path (Join-Path $deep $f) -Value "muestra $f"
}
Set-Content -Path (Join-Path $deep 'Paleta.txt') -Value "Colores del cliente A`nAzul corporativo #0A84FF`nRojo de alerta #FF453A`nGris de fondo #F2F2F2`nAzul claro para enlaces #64B5F6"
Set-Content -Path (Join-Path $demo 'Lista de clientes.xlsx') -Value 'muestra'
# files named "CB" of every kind: the documents come in a section of their own, .h / .pod / .tgz are left out
New-Item -ItemType Directory -Force (Join-Path $deep 'CB fotos') | Out-Null
foreach ($f in 'CB presupuesto.xlsx', 'CB logo.png', 'cb.h', 'cb.pod', 'cb.tgz') { Set-Content -Path (Join-Path $deep $f) -Value "muestra $f" }
# what is in "CB fotos" (walked into with → in the search), and other folders named Downloads (the pinned one should come first)
foreach ($f in 'Sesion 1.jpg', 'Sesion 2.jpg', 'Notas.txt') { Set-Content -Path (Join-Path (Join-Path $deep 'CB fotos') $f) -Value "muestra $f" }
New-Item -ItemType Directory -Force (Join-Path (Join-Path $deep 'CB fotos') 'Elegidas') | Out-Null
foreach ($d in 'Copia\Downloads', 'Viejo\Downloads') { New-Item -ItemType Directory -Force (Join-Path $demo $d) | Out-Null }
# a real two-page PDF with text, written by hand (offsets counted), to search inside
function Write-Pdf([string]$path, [string[]]$pages) {
    $objs = New-Object System.Collections.Generic.List[string]
    $n = $pages.Count
    $kids = (0..($n - 1) | ForEach-Object { "$(3 + 2 * $_) 0 R" }) -join ' '
    $objs.Add('<< /Type /Catalog /Pages 2 0 R >>')
    $objs.Add("<< /Type /Pages /Kids [$kids] /Count $n >>")
    $fontId = 3 + 2 * $n
    for ($i = 0; $i -lt $n; $i++) {
        $lines = $pages[$i] -split "`n"
        $body = "BT /F1 14 Tf 72 760 Td 18 TL"
        foreach ($l in $lines) { $body += " ($l) Tj T*" }
        $body += " ET"
        $objs.Add("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 $fontId 0 R >> >> /Contents $(4 + 2 * $i) 0 R >>")
        $objs.Add("<< /Length $($body.Length) >>`nstream`n$body`nendstream")
    }
    $objs.Add('<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>')
    $enc = [System.Text.Encoding]::GetEncoding(1252)
    $out = "%PDF-1.4`n"
    $offsets = @()
    for ($i = 0; $i -lt $objs.Count; $i++) {
        $offsets += $enc.GetByteCount($out)
        $out += "$($i + 1) 0 obj`n$($objs[$i])`nendobj`n"
    }
    $xref = $enc.GetByteCount($out)
    $out += "xref`n0 $($objs.Count + 1)`n0000000000 65535 f `n"
    foreach ($o in $offsets) { $out += ('{0:D10} 00000 n {1}' -f $o, "`n") }
    $out += "trailer`n<< /Size $($objs.Count + 1) /Root 1 0 R >>`nstartxref`n$xref`n%%EOF`n"
    [System.IO.File]::WriteAllBytes($path, $enc.GetBytes($out))
}
Write-Pdf (Join-Path $deep 'Informe CB.pdf') @(
    "Informe mensual CB`nPreparado por el estudio para el cliente A.`nLos planos se revisaron con calma esta semana.",
    "Resumen de entregas`nEl equipo de Max entrego los planos el martes por la tarde.`nLa siguiente revision la firma Max Antony en enero."
)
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
# more lists, so Home shows one card per list side by side: a long one ("+N more"), a finished one, one in the saved messages
$l3 = @{ id = 'm3'; cuando = $now - 2000; clase = 'MINIAPP'; miniapp = 'tareas'; texto = "# Web nueva`n" + ((1..11 | ForEach-Object { "- [ ] Página $_" }) -join "`n") } | ConvertTo-Json -Compress
$l4 = @{ id = 'm4'; cuando = $now - 9000; clase = 'MINIAPP'; miniapp = 'tareas'; texto = "# Limpieza`n- [x] Cocina`n- [x] Baño" } | ConvertTo-Json -Compress
$l5 = @{ id = 'm5'; cuando = $now - 7000; clase = 'MINIAPP'; miniapp = 'tareas'; texto = "# Ideas`n- [ ] App de recetas`n- [ ] Curso de Rust`n- [x] Comprar dominio" } | ConvertTo-Json -Compress
Set-Content -Path (Join-Path $proj 'p1\guardados.jsonl') -Value @($l1, $l3) -Encoding utf8
Set-Content -Path (Join-Path $proj 'p2\guardados.jsonl') -Value @($l2, $l4) -Encoding utf8
Set-Content -Path (Join-Path $proj 'g\guardados.jsonl') -Value $l5 -Encoding utf8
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
# keys to whatever window has the foreground (HyperSearch's own: bringing the main window forward would close it)
function Press([string]$k, [int]$wait = 1) { $shell.SendKeys($k); Start-Sleep -Seconds $wait }
function Keys([string]$k, [int]$wait = 1) { Front; $shell.SendKeys($k); Start-Sleep -Seconds $wait }
function Click([int]$x, [int]$y, [switch]$Right) {
    [W]::SetCursorPos($x, $y) | Out-Null; Start-Sleep -Milliseconds 200
    if ($Right) { [W]::mouse_event(0x8, 0, 0, 0, [UIntPtr]::Zero); [W]::mouse_event(0x10, 0, 0, 0, [UIntPtr]::Zero) }
    else { [W]::mouse_event(0x2, 0, 0, 0, [UIntPtr]::Zero); [W]::mouse_event(0x4, 0, 0, 0, [UIntPtr]::Zero) }
    Start-Sleep -Milliseconds 600
}
# keys held together (virtual-key codes), as SendKeys cannot send the Windows key: down in order, up in reverse
function Combo([byte[]]$vks, [int]$wait = 2) {
    foreach ($v in $vks) { [W]::keybd_event($v, 0, 0, [UIntPtr]::Zero) }
    [array]::Reverse($vks)
    foreach ($v in $vks) { [W]::keybd_event($v, 0, 2, [UIntPtr]::Zero) }
    Start-Sleep -Seconds $wait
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
# Shift+Enter brings an app from another virtual desktop to this one: Notepad open on the first desktop, a second desktop
# (Win+Ctrl+D), HyperSearch there (Alt+Space), "notep", Shift+Enter: Notepad should come up here
Step 'bring-here' {
    $np = Start-Process notepad -PassThru
    Start-Sleep -Seconds 3
    Combo @(0x5B, 0x11, 0x44) 4
    Shot '16a-escritorio-2'
    # (the search as its shortcut opens it: its own process, as the runner's Alt+Space does not reach it)
    Start-Process -FilePath $rfExe -ArgumentList '--quick-search' | Out-Null
    Start-Sleep -Seconds 4
    Press 'notep' 3
    Shot '16b-buscar-notepad'
    Press '+{ENTER}' 4
    Shot '16c-notepad-traido-aqui'
    Combo @(0x5B, 0x11, 0x25) 3
    Shot '16d-escritorio-1'
}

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

# typing in a folder: HyperSearch under that folder first, Tab for the whole PC, Ctrl+F inside a file, commands, PinDesk
Step 'search' {
    Keys '^l'
    Keys "$deep{ENTER}" 3
    Click 900 600
    Press 'b' 2
    Press 'oceto' 3
    Shot '12-buscar-en-esta-carpeta'
    Press '{TAB}' 5
    Shot '12b-buscar-en-todo-el-equipo'
    Press '{TAB}' 1
    Press '^a' 1
    Press 'paleta' 3
    Press '^f' 1
    Press 'azul' 3
    Shot '12c-buscar-dentro-del-archivo'
    Press '{BACKSPACE 4}' 1
    Press '{BACKSPACE}' 2
    Press '{TAB}' 1
    Press '^a' 1
    Press 'apagar' 3
    Shot '12d-comandos'
    # (the first Enter only asks: the second would shut the runner down, and is never sent)
    Press '{ENTER}' 1
    Shot '12e-comando-pide-confirmar'
    Press '^a' 1
    Press 'p ' 4
    Shot '12f-pindesk'
    Press 't comprar leche' 4
    Shot '12g-pindesk-tarea'
    Press '{ESC}' 1
}

# "cb": folders, documents and the other files apart; no .h, .pod, .tgz. Then inside the PDF: each place with its page and the
# words around it
Step 'inside-pdf' {
    Keys '^l'
    Keys "$deep{ENTER}" 3
    # (the details list, and a click below its rows: in columns a click there would enter the folder "CB fotos")
    Keys '^+1' 2
    Click 900 670
    Press 'c' 2
    Press 'b' 3
    Shot '12k-cb-por-tipos'
    Press '^a' 1
    Press '.pdf inform' 3
    Shot '12n-solo-pdf'
    Press '^a' 1
    Press 'g hola so' 5
    Shot '12m-google-sugerencias'
    Press '^a' 1
    Press 'y musica relaj' 5
    Shot '12o-youtube-sugerencias'
    Press '^a' 1
    Press 'informe cb' 3
    Press '^f' 1
    Press 'max' 4
    Shot '12l-dentro-del-pdf-con-pagina'
    Press '{ESC}' 1
}

# walking folders in the search: → into "CB fotos", ← back out to the search; then "downl" on the whole PC: the pinned Downloads first
Step 'browse' {
    Keys '^l'
    Keys "$deep{ENTER}" 3
    Keys '^+1' 2
    Click 900 670
    Press 'c' 2
    Press 'b fot' 3
    Shot '17a-carpeta-en-busqueda'
    Press '{RIGHT}' 3
    Shot '17b-dentro-con-flecha-derecha'
    Press '{LEFT}' 3
    Shot '17c-fuera-con-flecha-izquierda'
    Press '^a' 1
    Press 'downl' 2
    Press '{TAB}' 4
    Shot '17d-descargas-ancladas-primero'
    Press '{ESC}' 1
}

# folders apart from files, and Enter on a result takes the tab to it, selected
Step 'search pick' {
    Keys '^l'
    Keys "$demo{ENTER}" 3
    # (back to the details list: in the columns a click in the selected folder's column goes into it)
    Keys '^+1' 2
    Click 900 650
    Press 'c' 2
    Press 'liente' 3
    Shot '12h-carpetas-y-archivos'
    Press '^a' 1
    Press 'notep' 3
    Shot '12j-apps-desde-carpeta'
    Press '{ESC}' 1
    Keys '^l'
    Keys "$deep{ENTER}" 3
    Click 900 600
    Press 'b' 2
    Press 'oceto 2' 3
    Press '{ENTER}' 3
    Shot '12i-enter-va-al-archivo-seleccionado'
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
