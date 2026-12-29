# Run with Windows PowerShell 5.1 after building target/native-bundle.
# All input messages are scoped to the test HWND. No clipboard or real account.
param(
    [string]$BundlePath = (Join-Path (Split-Path $PSScriptRoot -Parent) 'target/native-bundle'),
    [ValidateRange(0, 30)][int]$ResizeCycles = 0
)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
$bundle = (Resolve-Path -LiteralPath $BundlePath).Path
if (Get-Process -Name 'ChaoBot','chaobot-native' -ErrorAction SilentlyContinue) { throw 'ChaoBot is running' }
$out = Join-Path $root 'target/parity/scrollbars'
$data = Join-Path $out ([Guid]::NewGuid().ToString('N'))
if (Get-NetTCPConnection -LocalPort 8787 -State Listen -ErrorAction SilentlyContinue) { throw '8787 is busy' }
New-Item -ItemType Directory -Path "$data/dsh-bot" -Force | Out-Null
$env:DSH_HOME = $data
$env:TEMP = $data
$env:TMP = $data
. "$PSScriptRoot/win32-window-helper.ps1" edits 0
Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class ScrollTestDesktop {
    [DllImport("user32.dll")] public static extern IntPtr GetShellWindow();
    [DllImport("user32.dll", CharSet = CharSet.Unicode)]
    public static extern IntPtr FindWindow(string className, string windowName);
}
'@
$tray = [ScrollTestDesktop]::FindWindow('Shell_TrayWnd', $null)
Write-Output "Test session $((Get-Process -Id $PID).SessionId) shell=$([ScrollTestDesktop]::GetShellWindow()) tray=$tray"

function Write-FixtureJson($File, $Value) {
    [IO.File]::WriteAllText("$data/$File", ($Value | ConvertTo-Json -Depth 12 -Compress))
}
Write-FixtureJson 'dsh-bot/app-config.json' @{ mcp = @{ port = 8787; token = 'local-scroll-test' } }
Write-FixtureJson 'config.json' @{
    isConfigured = $true
    model = @{ provider = 'openai-compatible'; baseUrl = 'http://127.0.0.1:1'; modelName = 'fixture'; apiKey = '' }
    wecom = @{ enabled = $false; corpId = ''; agentId = ''; botId = ''; secret = ''; allowedUserId = '' }
    tools = @{ defaultWorker = 'dsh'; defaultRepoRoot = $data; claudeBin = 'claude'; codexBin = 'codex'; dshBin = 'dsh'; dshPort = 39180 }
    safety = @{ requireHighRiskApproval = $true; isolateWorktreesByDefault = $true; stallTimeoutSecs = 180; turnTimeoutSecs = 1800; maxConcurrentTasks = 3; highRiskActions = @('git_push') }
}
$stamp = '2026-12-28T09:30:00.000Z'
$tasks = foreach ($i in 1..30) {
    @{
        id = "t-$i"; title = "Scroll test $i"; worker = 'dsh'; projectName = 'Test'
        repoRoot = $data; workingDir = $data; status = 'completed'; nativeSessionId = "native-$i"
        createdAt = $stamp; updatedAt = $stamp; lastPrompt = 'fixture'; lastOutputPreview = 'ready'
        diffSummary = '120 lines'; diffPatch = ((1..120 | ForEach-Object { "+line $_" }) -join "`n")
        terminalTail = @(1..120 | ForEach-Object { "terminal line $_" })
        archived = $false; unread = $false; needsReview = $false; outputFiles = @()
    }
}
$messages = foreach ($i in 1..32) {
    @{ id = "m-$i"; sessionId = 'chaobot'; role = 'assistant'; createdAt = $stamp; content = "Message $i" }
}
Write-FixtureJson 'state.json' @{
    taskCounter = 30; tasks = $tasks; messages = @{ chaobot = $messages }
    activities = @(); routines = @(); daemonLogs = @(); approvals = @{}
}
[IO.File]::WriteAllText("$data/state.lock", '')
[IO.File]::WriteAllText("$data/native-theme.txt", 'warm-light')

function Send-PointerMessage([int]$Id, [double]$X, [double]$Y, [int]$Buttons) {
    $px = [int][math]::Round($X * $scale)
    $py = [int][math]::Round($Y * $scale)
    $packed = [IntPtr](($py -shl 16) -bor $px)
    if ($win.HasExited -or ![Win32Smoke]::PostMessage($hwnd, $Id, [IntPtr]$Buttons, $packed)) { throw 'Test window unavailable' }
}
function Send-WindowWheel([int]$X, [int]$Y, [int]$Notches) {
    $origin = [Win32Smoke]::ClientOrigin($hwnd).Split(' ')
    $px = [int]$origin[0] + [int]($X * $scale)
    $py = [int]$origin[1] + [int]($Y * $scale)
    $packed = [IntPtr](($py -shl 16) -bor ($px -band 0xffff))
    $delta = [IntPtr](($Notches * 120) -shl 16)
    if ($win.HasExited -or ![Win32Smoke]::PostMessage($hwnd, 0x20a, $delta, $packed)) { throw 'Wheel failed' }
    Start-Sleep -Milliseconds 350
}
function Invoke-WindowClick($X, $Y) {
    Send-PointerMessage 0x200 $X $Y 0
    Send-PointerMessage 0x201 $X $Y 1
    Start-Sleep -Milliseconds 75
    Send-PointerMessage 0x202 $X $Y 0
    Start-Sleep -Milliseconds 450
}
function Invoke-WindowDrag($X, $Y, $ToX, $ToY) {
    Send-PointerMessage 0x200 $X $Y 0
    Send-PointerMessage 0x201 $X $Y 1
    Start-Sleep -Milliseconds 80
    foreach ($i in 1..12) {
        Send-PointerMessage 0x200 ($X + ($ToX - $X) * $i / 12) ($Y + ($ToY - $Y) * $i / 12) 1
        Start-Sleep -Milliseconds 32
    }
    Send-PointerMessage 0x202 $ToX $ToY 0
    Start-Sleep -Milliseconds 350
}
function Get-TestEditor {
    $edits = [Win32Smoke]::VisibleEditsForPid($win.Id)
    if ($edits.Count -ne 1) { throw "Expected one editor, found $($edits.Count)" }
    [IntPtr][long]($edits[0].Split(' ')[0])
}
function Save-TestFrame($Name) {
    if ($win.HasExited) { throw 'Test window exited' }
    [Win32Smoke]::CaptureClient($hwnd, "$out/$Name.png")
}
# Find the top of the longest vertical run at the expected thumb position.
# Ignore single-pixel dividers. Accept both the idle and hover colours.
function Get-ThumbTop($Name, $X, $Y1, $Y2) {
    $frame = [Drawing.Bitmap]::new("$out/$Name.png")
    try {
        $run = 0
        $longest = 0
        $top = -1
        for ($y = [int]($Y1 * $scale); $y -lt $Y2 * $scale; $y++) {
            $color = $frame.GetPixel([int]($X * $scale), $y).ToArgb() -band 0xffffff
            if ($color -in 0xd5d5cb, 0x898b82) {
                $run++
                if ($run -gt $longest) { $longest = $run; $top = $y - $run + 1 }
            } else { $run = 0 }
        }
        Write-Host "$Name @ $X -> y=$top length=$longest"
        if ($longest -lt 18 * $scale) { throw "No thumb in $Name at $X" }
        return $top / $scale
    } finally { $frame.Dispose() }
}
function Get-MaskChar($Edit) {
    [Win32Smoke]::SendMessage($Edit, 0xD2, [IntPtr]::Zero, [string]'').ToInt64()
}
function Test-Check($Name, $Ok) {
    if (!$Ok) { throw "FAIL $Name" }
    Write-Output "PASS $Name"
}
$exe = Join-Path $bundle 'ChaoBot.exe'
$native = Join-Path $bundle 'chaobot-native.exe'
$profileArgs = '--data-dir "' + $data + '"'
$backend = Start-Process -FilePath $exe -ArgumentList "--background $profileArgs" -WindowStyle Hidden -PassThru -RedirectStandardError "$data/resident.log"
$win = $null
try {
    $ready = $false
    for ($i = 0; $i -lt 40 -and !$backend.HasExited; $i++) {
        try {
            $ready = (Invoke-WebRequest -UseBasicParsing 'http://127.0.0.1:8787/api/health' -TimeoutSec 1).StatusCode -eq 200
        } catch { Start-Sleep -Milliseconds 250 }
        if ($ready) { break }
    }
    if (!$ready -or $backend.HasExited) { throw "Backend failed: $data" }
    $win = Start-Process -FilePath $native -ArgumentList $profileArgs -PassThru -RedirectStandardError "$data/window.log"
    for ($i = 0; $i -lt 60 -and !$win.HasExited; $i++) {
        $win.Refresh()
        $hwnd = $win.MainWindowHandle
        if ($hwnd -ne [IntPtr]::Zero) { break }
        Start-Sleep -Milliseconds 200
    }
    if ($win.HasExited -or !$hwnd) { throw "Window failed: $data" }
    $scale = [Win32Smoke]::GetDpiForWindow($hwnd) / 96.0
    [Win32Smoke]::SetLogicalSize($hwnd, 980, 640)
    [void][Win32Smoke]::SetForegroundWindow($hwnd)
    Start-Sleep -Milliseconds 1400
    $composer = Get-TestEditor
    if ($ResizeCycles) {
        [void][Win32Smoke]::SendMessage($composer, 0xC, [IntPtr]::Zero, 'resize-draft')
        $samples = foreach ($round in 1..$ResizeCycles) {
            foreach ($width in 1320, 700, 980) {
                $height = @{1320 = 840; 700 = 600; 980 = 640}[$width]
                [void][Win32Smoke]::SetLogicalSize($hwnd, $width, $height)
                Start-Sleep -Milliseconds 350
                if ([Win32Smoke]::ClientWidth($hwnd) -ne [math]::Round($width * $scale) -or
                    [Win32Smoke]::ClientHeight($hwnd) -ne [math]::Round($height * $scale)) {
                    throw "Incorrect client size at $width x $height"
                }
                $win.Refresh()
                [PSCustomObject]@{ cycle = $round; width = $width; height = $height; scale = $scale
                    privateMiB = [math]::Round($win.PrivateMemorySize64 / 1MB, 3) }
            }
        }
        $samples | Export-Csv -NoTypeInformation -Path "$out/resize.csv"
        $samples | Group-Object width | ForEach-Object {
            $stats = $_.Group | Measure-Object -Property privateMiB -Minimum -Maximum
            Write-Host "$($_.Name) px private MiB $($stats.Minimum) - $($stats.Maximum)"
        }
        $draft = New-Object Text.StringBuilder 100
        [void][Win32Smoke]::SendMessage((Get-TestEditor), 0xD, [IntPtr]100, $draft)
        Test-Check "resize x$ResizeCycles and preserve draft" ($draft.ToString() -eq 'resize-draft')
        [void][Win32Smoke]::SendMessage($composer, 0xC, [IntPtr]::Zero, [string]'')
        Start-Sleep -Milliseconds 400
    }
    Save-TestFrame 'chat'
    Invoke-WindowClick 207 492
    Save-TestFrame 'sidebar-end'
    Invoke-WindowDrag 207 483 120 108
    Save-TestFrame 'sidebar-back'
    Invoke-WindowClick 964 120
    Save-TestFrame 'chat-up'
    Invoke-WindowDrag 964 110 902 530
    Save-TestFrame 'chat-end'
    Invoke-WindowClick 820 27
    Save-TestFrame 'palette'
    $palette = Get-TestEditor
    Test-Check 'open palette' ($composer -ne $palette)
    [Win32Smoke]::PostKey($palette, 38)
    Start-Sleep -Milliseconds 400
    Save-TestFrame 'palette-up'
    [Win32Smoke]::PostKey($palette, 40)
    Start-Sleep -Milliseconds 400
    Save-TestFrame 'palette-down'
    [Win32Smoke]::PostKey($palette, 27)
    Start-Sleep -Milliseconds 400
    Test-Check 'Esc returns to composer' ((Get-TestEditor) -eq $composer)
    Invoke-WindowClick 50 610
    Save-TestFrame 'model'
    Invoke-WindowClick 300 476
    Save-TestFrame 'key'
    $key = Get-TestEditor
    $initialMask = Get-MaskChar $key
    [void][Win32Smoke]::SendMessage($key, 0xC, [IntPtr]::Zero, 'local-test-value')
    Start-Sleep -Milliseconds 150
    Save-TestFrame 'masked'
    Invoke-WindowClick 805 476
    Save-TestFrame 'revealed'
    $shownMask = Get-MaskChar $key
    $value = New-Object Text.StringBuilder 100
    [void][Win32Smoke]::SendMessage((Get-TestEditor), 0xD, [IntPtr]100, $value)
    Test-Check 'reveal keeps field contents' ($value.ToString() -eq 'local-test-value')
    Invoke-WindowClick 805 476
    Save-TestFrame 'hidden'
    $hiddenMask = Get-MaskChar $key
    Write-Output "Mask characters $initialMask -> $shownMask -> $hiddenMask"
    Invoke-WindowClick 570 140
    Save-TestFrame 'tools'
    Invoke-WindowClick 844 502
    Save-TestFrame 'tools-end'
    Invoke-WindowDrag 846 500 750 185
    Save-TestFrame 'tools-back'
    Invoke-WindowClick 810 70
    Invoke-WindowClick 99 200
    Invoke-WindowClick 784 80
    Save-TestFrame 'diff'
    Invoke-WindowClick 934 440
    Save-TestFrame 'diff-jump'
    Invoke-WindowDrag 934 440 810 210
    Save-TestFrame 'diff-back'
    Invoke-WindowClick 839 80
    Save-TestFrame 'terminal'
    Send-WindowWheel 934 318 -6
    Save-TestFrame 'terminal-wheel'
    Send-WindowWheel 500 350 -80
    Save-TestFrame 'terminal-limit'
    Send-WindowWheel 500 350 -4
    Save-TestFrame 'terminal-outer'
    $a = Get-ThumbTop 'diff' 934 245 517
    $b = Get-ThumbTop 'diff-jump' 934 245 517
    $c = Get-ThumbTop 'diff-back' 934 245 517
    Test-Check 'diff click and drag' ($b -gt $a + 100 -and [math]::Abs($a-$c) -lt 2)
    $a = Get-ThumbTop 'terminal' 934 245 517
    $b = Get-ThumbTop 'terminal-wheel' 934 245 517
    Test-Check 'wheel over terminal rail' ($b -gt $a + 10)
    $a = Get-ThumbTop 'terminal' 953 161 517
    $b = Get-ThumbTop 'terminal-wheel' 953 161 517
    Test-Check 'inner scroll leaves outer viewport still' ([math]::Abs($a-$b) -lt 2)
    $limit = Get-ThumbTop 'terminal-limit' 953 161 517
    $outer = Get-ThumbTop 'terminal-outer' 953 161 517
    Test-Check 'handoff at bottom of terminal' ([math]::Abs($a-$limit) -lt 2 -and $outer -gt $limit + 10)
    Test-Check 'toggle password masking in place' ($initialMask -ne 0 -and $shownMask -eq 0 -and $hiddenMask -eq $initialMask)
    $a = Get-ThumbTop 'tools' 846 176 544
    $b = Get-ThumbTop 'tools-end' 846 176 544
    $c = Get-ThumbTop 'tools-back' 846 176 544
    Test-Check 'scroll settings and drag back off track' ($b -gt $a + 50 -and [math]::Abs($a-$c) -lt 2)
    $a = Get-ThumbTop 'palette' 766 110 520
    $b = Get-ThumbTop 'palette-up' 766 110 520
    $c = Get-ThumbTop 'palette-down' 766 110 520
    Test-Check 'arrow keys scroll to last and first command' ($b -gt $a + 150 -and [math]::Abs($a-$c) -lt 2)
    $a = Get-ThumbTop 'chat' 208 98 540
    $b = Get-ThumbTop 'sidebar-end' 208 98 540
    $c = Get-ThumbTop 'sidebar-back' 208 98 540
    Test-Check 'sidebar click and drag' ($b -gt $a + 100 -and [math]::Abs($a-$c) -lt 2)
    $a = Get-ThumbTop 'chat' 965 88 530
    $b = Get-ThumbTop 'chat-up' 965 88 530
    $c = Get-ThumbTop 'chat-end' 965 88 530
    Test-Check 'transcript click and drag' ($b -lt $a - 50 -and $c -gt $b + 50)
} finally {
    if ($win -and !$win.HasExited) {
        Write-Output "Closing GPUI"
        [void][Win32Smoke]::PostMessage($hwnd, 0x10, [IntPtr]::Zero, [IntPtr]::Zero)
        if (!$win.WaitForExit(6000)) { $win.Kill() }
    }
    if (!$backend.HasExited) {
        Write-Output "Closing test backend"
        $quit = Start-Process -FilePath $exe -ArgumentList "--quit $profileArgs" -WindowStyle Hidden -PassThru -RedirectStandardError "$data/quit.log"
        if (!$quit.WaitForExit(8000)) { $quit.Kill() }
        if (!$backend.WaitForExit(6000)) { $backend.Kill() }
    }
    Write-Output "Test profile $data"
}
