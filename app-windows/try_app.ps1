<#
.SYNOPSIS
Opens the packaged app on this computer with a pretend heavy.exe, photographs every screen and presses its buttons:
  app-windows/try_app.ps1 -App <unpacked folder> -Pretend <heavy.exe> -Out <folder for pictures>
With -Real instead of -Pretend it sets up the real command from that folder, in a home folder of its own, and runs a job.
Made for GitHub's computers: it changes the theme and other display settings of whoever runs it.
#>
param([Parameter(Mandatory)][string]$App, [string]$Pretend, [switch]$Real, [Parameter(Mandatory)][string]$Out)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes, System.Drawing, System.Windows.Forms
Add-Type -TypeDefinition @'
using System; using System.Runtime.InteropServices; using System.Text;
public static class Win {
    [StructLayout(LayoutKind.Sequential)] public struct Box { public int Left, Top, Right, Bottom; }
    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)] struct Contrast { public int Size, Flags; public string Scheme; }
    delegate bool Each(IntPtr w, IntPtr x);
    [DllImport("user32")] static extern bool EnumWindows(Each f, IntPtr x);
    [DllImport("user32")] static extern uint GetWindowThreadProcessId(IntPtr w, out uint p);
    [DllImport("user32", CharSet = CharSet.Unicode)] static extern int GetClassName(IntPtr w, StringBuilder s, int n);
    [DllImport("user32")] public static extern bool IsWindowVisible(IntPtr w);
    [DllImport("user32")] public static extern bool GetWindowRect(IntPtr w, out Box b);
    [DllImport("user32")] public static extern bool SetWindowPos(IntPtr w, IntPtr after, int x, int y, int cx, int cy, uint f);
    [DllImport("user32")] public static extern bool PrintWindow(IntPtr w, IntPtr dc, uint f);
    [DllImport("user32")] public static extern bool SetProcessDpiAwarenessContext(IntPtr c);
    [DllImport("user32", CharSet = CharSet.Unicode)] public static extern IntPtr FindWindow(string c, string t);
    [DllImport("user32", CharSet = CharSet.Unicode)] public static extern bool PostMessage(IntPtr w, uint m, IntPtr a, IntPtr b);
    [DllImport("user32", CharSet = CharSet.Unicode)] static extern IntPtr SendMessageTimeout(IntPtr w, uint m, IntPtr a, string b, uint f, uint t, out IntPtr r);
    [DllImport("user32", CharSet = CharSet.Unicode)] static extern bool SystemParametersInfo(uint a, int n, ref Contrast c, uint f);
    public static IntPtr Of(int process, string kind) {
        IntPtr found = IntPtr.Zero;
        EnumWindows((w, x) => { uint p; GetWindowThreadProcessId(w, out p); var s = new StringBuilder(200); GetClassName(w, s, 200);
            if (p == process && s.ToString() == kind) { found = w; return false; } return true; }, IntPtr.Zero);
        return found;
    }
    public static void Tell(string what) { IntPtr r; SendMessageTimeout((IntPtr)0xFFFF, 0x1A, IntPtr.Zero, what, 2, 2000, out r); }
    public static void SetContrast(bool on) { var c = new Contrast { Flags = on ? 1 : 0, Scheme = null }; c.Size = Marshal.SizeOf(c); SystemParametersInfo(0x43, c.Size, ref c, 3); }
}
'@
[void][Win]::SetProcessDpiAwarenessContext([IntPtr]-4)
$ui = [Windows.Automation.AutomationElement]; $scope = [Windows.Automation.TreeScope]
New-Item -ItemType Directory -Force $Out | Out-Null
$Out = (Resolve-Path $Out).Path
$App = (Resolve-Path $App).Path
$realHome = $env:USERPROFILE
$work = Join-Path ([IO.Path]::GetTempPath()) "heavy-try-$PID"
$env:USERPROFILE = "$work\home"   # the app looks for the command here
$env:HEAVY_PRETEND = "$work\asked"
New-Item -ItemType Directory -Force "$work\home\.local\bin", $env:HEAVY_PRETEND | Out-Null
$script:problems = @()
$script:process = $null
function Check([bool]$ok, [string]$what) { if ($ok) { "ok      $what" } else { "FAILED  $what"; $script:problems += $what } }
function Until([scriptblock]$test, [double]$seconds = 15) {
    $end = (Get-Date).AddSeconds($seconds)
    do { if (& $test) { return $true }; Start-Sleep -Milliseconds 200 } while ((Get-Date) -lt $end)
    return $false
}
function Asked([string]$line) { Until { (Test-Path "$env:HEAVY_PRETEND\asked.txt") -and (Get-Content "$env:HEAVY_PRETEND\asked.txt") -contains $line } }
function Install([bool]$yes) { $to = "$work\home\.local\bin\heavy.exe"; if ($yes) { Copy-Item $Pretend $to } else { Remove-Item $to -ErrorAction Ignore } }
function Open-App([string]$screen = 'overview', [string]$mood = '') {
    $env:HEAVY_APP_SCREEN = $screen; $env:HEAVY_PRETEND_MOOD = $mood
    $script:process = Start-Process "$App\heavy-app.exe" -PassThru
    if (-not (Until { $script:process.HasExited -or ($script:window = [Win]::Of($script:process.Id, 'WinUIDesktopWin32WindowClass')) -ne 0 } 60) -or $script:process.HasExited) { throw "The app didn't open (exit code $($script:process.ExitCode))" }
    [void](Until { [Win]::IsWindowVisible($script:window) })
    [void](Until { Find 'Report a problem' })
    Start-Sleep 3
}
function Close-App { if ($script:process -and -not $script:process.HasExited) { $script:process.Kill(); $script:process.WaitForExit() } }
function Size([int]$width, [int]$height) { [void][Win]::SetWindowPos($script:window, [IntPtr]::Zero, 0, 0, $width, $height, 0x14); Start-Sleep 1 }
function Photo([string]$name) {
    $box = [Win+Box]::new()
    [void][Win]::GetWindowRect($script:window, [ref]$box)
    $picture = [Drawing.Bitmap]::new($box.Right - $box.Left, $box.Bottom - $box.Top)
    $g = [Drawing.Graphics]::FromImage($picture)
    $dc = $g.GetHdc(); [void][Win]::PrintWindow($script:window, $dc, 2); $g.ReleaseHdc($dc); $g.Dispose()
    $picture.Save("$Out\$name.png"); $picture.Dispose()
}
# Whether the window's own background, beside the first screen's name, has the brightness of the theme.
function Suits([string]$name, [string]$theme) {
    $picture = [Drawing.Bitmap]::new("$Out\$name.png")
    $light = $picture.GetPixel(200, [int]($picture.Height / 2)).GetBrightness(); $picture.Dispose()
    Check (($light -gt 0.5) -eq ($theme -eq 'light')) "'$name' has a $theme background"
}
function Desktop([string]$name) {
    $all = [Windows.Forms.SystemInformation]::VirtualScreen
    $picture = [Drawing.Bitmap]::new($all.Width, $all.Height)
    $g = [Drawing.Graphics]::FromImage($picture); $g.CopyFromScreen($all.Left, $all.Top, 0, 0, $picture.Size); $g.Dispose()
    $picture.Save("$Out\$name.png"); $picture.Dispose()
}
function All([string]$name) { @($ui::FromHandle($script:window).FindAll($scope::Descendants, [Windows.Automation.PropertyCondition]::new($ui::NameProperty, $name))) }
function Find([string]$name, [string]$help = '') { All $name | Where-Object { -not $help -or $_.Current.HelpText -eq $help } | Select-Object -First 1 }
function Press([string]$name, [string]$help = '') {
    if (-not (Until { $script:found = Find $name $help; $script:found })) { throw "Couldn't find '$name' $help" }
    # A name can be on a button and on the text inside it.
    foreach ($e in @(All $name | Where-Object { -not $help -or $_.Current.HelpText -eq $help })) {
        foreach ($kind in [Windows.Automation.InvokePattern], [Windows.Automation.TogglePattern], [Windows.Automation.SelectionItemPattern], [Windows.Automation.ExpandCollapsePattern]) {
            $pattern = $null
            if ($e.TryGetCurrentPattern($kind::Pattern, [ref]$pattern)) {
                switch ($kind.Name) { InvokePattern { $pattern.Invoke() } TogglePattern { $pattern.Toggle() } SelectionItemPattern { $pattern.Select() } default { $pattern.Expand() } }
                Start-Sleep -Milliseconds 900
                return
            }
        }
    }
    throw "'$name' can't be pressed"
}
function Is-On { # what the switch shows
    foreach ($e in All 'Heavy') {
        $pattern = $null
        if ($e.TryGetCurrentPattern([Windows.Automation.TogglePattern]::Pattern, [ref]$pattern)) { return $pattern.Current.ToggleState -eq 'On' }
    }
    throw "Couldn't find the switch"
}
function Names([string]$screen) {
    $focusable = [Windows.Automation.PropertyCondition]::new($ui::IsKeyboardFocusableProperty, $true)
    $bare = @($ui::FromHandle($script:window).FindAll($scope::Descendants, $focusable) | Where-Object { -not $_.Current.Name } | ForEach-Object { "$($_.Current.ControlType.ProgrammaticName) $($_.Current.AutomationId)" })
    Check ($bare.Count -eq 0) "Everything on '$screen' that takes the keyboard has a name$(if ($bare) { ': ' + ($bare -join '; ') })"
}
function Theme([string]$theme) {
    $light = [int]($theme -eq 'light'); $key = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize'
    if (-not (Test-Path $key)) { New-Item $key -Force | Out-Null }
    foreach ($n in 'AppsUseLightTheme', 'SystemUsesLightTheme') { Set-ItemProperty $key $n $light -Type DWord }
    [Win]::Tell('ImmersiveColorSet'); Start-Sleep 2
}
function Shows([string]$part) { # some text on the screen has this in it
    Until { @($ui::FromHandle($script:window).FindAll($scope::Descendants, [Windows.Automation.Condition]::TrueCondition) | Where-Object { $_.Current.Name -like "*$part*" }).Count -gt 0 } 20
}
function Try-Real {
    $heavy = "$work\home\.local\bin\heavy.exe"
    New-Item -ItemType Directory -Force "$work\home\.claude" | Out-Null
    Remove-Item Env:HEAVY_PRETEND
    Open-App; Photo 'real-setup'
    Press 'Set up Heavy'
    Check (Until { (Find 'Memory pressure') } 30) 'The real command is set up'
    Check ((& $heavy --version) -eq (& "$App\heavy.exe" --version)) 'and it is the one that came with the app'
    Check (Select-String 'resource manager' "$work\home\.claude\CLAUDE.md" -Quiet) 'Claude Code has the instructions'
    Check (Select-String 'heavy.exe' "$work\home\.claude\settings.json" -Quiet) 'and the check'
    Start-Sleep 6; Photo 'real-overview'
    $job = Start-Process $heavy 'run --mem 0.5G --name real-job -- ping -n 300 127.0.0.1' -PassThru -WindowStyle Hidden
    [void]$job.Handle # or its exit code is lost
    Press 'Jobs'
    Check (Shows 'real-job') 'A running job is shown'
    $next = Start-Process $heavy 'run --mem 0.5G --exclusive --name next-job -- ping -n 1 127.0.0.1' -PassThru -WindowStyle Hidden
    [void]$next.Handle
    Check (Shows 'next-job') 'and one that waits for it'
    Check (-not $next.HasExited) 'which has not run yet'
    Photo 'real-jobs'
    Press 'Stop…'; Press 'Stop the job'
    Check ($job.WaitForExit(30000) -and $job.ExitCode -eq 130) "Stopping ends the real job (exit code $($job.ExitCode))"
    Check ($next.WaitForExit(60000) -and $next.ExitCode -eq 0) "and then the waiting one runs (exit code $($next.ExitCode))"
    Press 'Everything else'; Start-Sleep 1; Photo 'real-other'
    Press 'History'; Start-Sleep 1; Photo 'real-history'
    Press 'Settings'; Photo 'real-settings'
    Close-App
    foreach ($p in $job, $next) { if (-not $p.HasExited) { $p.Kill() } }
}

try {
    if (-not $Real -and -not $Pretend) { throw 'Give it -Pretend <heavy.exe> or -Real' }
    try { Set-DisplayResolution -Width 1600 -Height 1000 -Force } catch { 'The screen keeps its size' }
    "$([Environment]::OSVersion.VersionString), $([Windows.Forms.SystemInformation]::VirtualScreen.Size), $([Runtime.InteropServices.RuntimeInformation]::OSArchitecture)"
    Remove-Item "$env:LOCALAPPDATA\heavy-app" -Recurse -ErrorAction Ignore
    if ($Real) { Try-Real } else {
    $screens = [ordered]@{ overview = 'Overview'; ai = 'AI work'; other = 'Everything else'; jobs = 'Jobs'; history = 'History'; report = 'Report a problem'; settings = 'Settings' }
    Install $true
    Theme 'light'
    Open-App
    Check ((Get-Content "$env:HEAVY_PRETEND\asked.txt") -join ',' -eq 'on --app-opened') 'Opening the app changes nothing by itself'
    foreach ($theme in 'light', 'dark') {
        if ($theme -eq 'dark') { Theme 'dark' } # while it is open
        foreach ($s in $screens.GetEnumerator()) { Press $s.Value; Start-Sleep 1; Photo "$theme-$($s.Key)"; Suits "$theme-$($s.Key)" $theme; if ($theme -eq 'light') { Names $s.Value } }
    }
    Desktop 'dark-desktop'
    Theme 'light'
    Close-App
    # It crashed once inside Windows' own drawing code around a change of theme, and never since.
    foreach ($try in 1..3) {
        Open-App 'settings'
        foreach ($i in 1..8) { if (-not $script:process.HasExited) { Theme ('light', 'dark')[$i % 2] } }
        Check (-not $script:process.HasExited) "Survives changes of theme (try $try)"
        Close-App
    }

    # The narrow window.
    foreach ($s in 'overview', 'jobs', 'history', 'settings') { Close-App; Open-App $s; Size 400 720; Photo "narrow-$s" }
    Close-App

    # The user's own decisions.
    Open-App 'jobs'
    Press 'Run anyway…' 'cargo build  #43'; Photo 'light-run-anyway'; Press 'Run anyway'
    Check (Asked 'approve 43') 'Run anyway reaches the command'
    Press 'Move to front' 'gradle assembleRelease  #44'
    Check (Asked 'bump 44') 'Move to front reaches the command'
    Press 'Stop…' 'msbuild shop.sln  #41'; Photo 'light-stop'; Press 'Keep it'
    Press 'Cancel…' 'train.py  #45'; Press 'Cancel the job'
    Check (Asked 'cancel 45 --user-said-so') 'Cancel reaches the command'
    Check (-not (Select-String -Path "$env:HEAVY_PRETEND\asked.txt" -Pattern '^cancel 41' -Quiet)) 'Keep it leaves the job alone'
    Press 'Keep for me'
    Check (Asked 'sim keep Pixel_9') 'Keep for me reaches the command'
    Photo 'light-jobs-after'
    Press 'AI work'; [void](All 'x'); $open = $ui::FromHandle($script:window).FindAll($scope::Descendants, [Windows.Automation.PropertyCondition]::new($ui::IsExpandCollapsePatternAvailableProperty, $true))
    $first = @($open | Where-Object { $_.Current.Name -like 'Fix checkout totals*' })[0]
    Check ($null -ne $first) 'A session can be opened'
    if ($first) { $first.GetCurrentPattern([Windows.Automation.ExpandCollapsePattern]::Pattern).Expand(); Start-Sleep 1; Photo 'light-ai-open' }
    Press 'Report a problem'; Press 'Make report'; [void](Until { Find 'Make it again' }); Photo 'light-report-made'
    Check ($null -ne (Find 'Make it again')) 'A report is made'
    Press 'Settings'; Press 'Codex'
    Check (Asked 'agents on codex --user-said-so') 'An agent can be added'
    Press 'Heavy'
    Check (Asked 'off --user-said-so') 'The switch turns Heavy off'
    Press 'Overview'; Start-Sleep 6; Photo 'light-off'
    Press 'Heavy'
    Check (Asked 'on') 'The switch turns Heavy on'

    # Closing leaves the cat; starting it again shows the same window.
    [void][Win]::PostMessage($script:window, 0x10, [IntPtr]::Zero, [IntPtr]::Zero)
    Check (Until { -not [Win]::IsWindowVisible($script:window) }) 'Closing hides the window'
    Start-Sleep 2; Desktop 'light-closed'
    Check (-not $script:process.HasExited) 'The app keeps running after that'
    $memory = Get-Process -Id $script:process.Id; "        It uses {0:N0} MB ({1:N0} MB private) after all this" -f ($memory.WorkingSet64 / 1MB), ($memory.PrivateMemorySize64 / 1MB)
    $second = Start-Process "$App\heavy-app.exe" -PassThru
    Check ($second.WaitForExit(15000)) 'A second one ends at once'
    Check (Until { [Win]::IsWindowVisible($script:window) }) 'and shows the window of the first'

    # The cat's menu, and quitting.
    $cat = [Win]::FindWindow('HeavyAppTray', 'Heavy')
    Check ($cat -ne 0) 'There is a cat beside the clock'
    $at = [Windows.Forms.SystemInformation]::VirtualScreen
    [void][Win]::PostMessage($cat, 0x8001, [IntPtr](($at.Width - 300) + (($at.Height - 60) -shl 16)), [IntPtr]0x7B)
    Start-Sleep 2; Desktop 'light-menu'
    $menu = [Win]::Of($script:process.Id, '#32768')
    Check ($menu -ne 0 -and [Win]::IsWindowVisible($menu)) 'Its menu opens'
    if ($menu -ne 0) {
        foreach ($key in 0x26, 0x0D) { [void][Win]::PostMessage($cat, 0x100, [IntPtr]$key, [IntPtr]1); Start-Sleep -Milliseconds 500 } # up to the last line, Enter
        [void](Until { Find 'Turn it off' }); Start-Sleep 1; Photo 'light-quit'
        Press 'Turn it off'
        Check ($script:process.WaitForExit(15000)) 'Quitting ends the app'
        Check (Asked 'off --until-app-opens --user-said-so') 'and turns Heavy off until it opens again'
    }
    Close-App
    Open-App; Check (Until { Is-On }) 'Opening the app turns Heavy on again'
    Press 'Heavy'; Check (Until { -not (Is-On) }) 'Heavy is off by the switch'; Close-App
    Open-App; Start-Sleep 3; Check (-not (Is-On)) 'and stays off when the app opens again'
    Press 'Heavy'; Check (Until { Is-On }) 'until the switch turns it on'; Close-App

    # No jobs, no history, a broken command, and the first start.
    foreach ($s in 'overview', 'jobs', 'history') { Open-App $s 'empty'; Photo "light-empty-$s"; Close-App }
    Open-App 'overview' 'calm'; Photo 'light-calm'; Close-App
    Open-App 'overview' 'broken'; Photo 'light-problem'; Close-App
    Install $false
    Open-App; Photo 'light-setup'
    Press 'Codex'; Press 'Set up Heavy'
    Check (Asked 'install --agents claude --user-said-so') 'Set up installs the command with the ticked agents'
    Check (Until { Find 'Memory pressure' }) 'and then shows the first screen'
    Close-App
    Install $false; Theme 'dark'; Open-App; Photo 'dark-setup'; Close-App; Install $true; Theme 'light'

    # Larger text, and high contrast.
    Set-ItemProperty 'HKCU:\Software\Microsoft\Accessibility' TextScaleFactor 175 -Type DWord -ErrorAction Ignore
    if (-not (Test-Path 'HKCU:\Software\Microsoft\Accessibility')) { New-Item 'HKCU:\Software\Microsoft\Accessibility' | Out-Null; Set-ItemProperty 'HKCU:\Software\Microsoft\Accessibility' TextScaleFactor 175 -Type DWord }
    foreach ($s in 'overview', 'jobs') { Open-App $s; Photo "large-text-$s"; Close-App }
    Set-ItemProperty 'HKCU:\Software\Microsoft\Accessibility' TextScaleFactor 100 -Type DWord
    [Win]::SetContrast($true); Start-Sleep 3
    foreach ($s in 'overview', 'jobs') { Open-App $s; Photo "contrast-$s"; Close-App }
    [Win]::SetContrast($false)
    }
}
catch {
    "FAILED  $_`n$($_.ScriptStackTrace)"
    $script:problems += "$_"
    try { Desktop 'when-it-failed'; if ($script:window) { Photo 'window-when-it-failed' } } catch { "$_" }
    Get-WinEvent -FilterHashtable @{ LogName = 'Application'; ProviderName = '.NET Runtime', 'Application Error'; StartTime = (Get-Date).AddMinutes(-15) } -ErrorAction Ignore | Select-Object -First 4 | ForEach-Object { $_.Message }
}
finally {
    Close-App
    $env:USERPROFILE = $realHome
    Remove-Item $work -Recurse -Force -ErrorAction Ignore
}
if ($script:problems) { "`n$($script:problems.Count) went wrong"; exit 1 }
"`nEverything worked"
