# look.ps1 <steps file> <folder>: does what a file of steps says in the sandbox's app, in its
# real window on Windows, with the real mouse and keys, and leaves pictures in the folder.
#
# For GitHub's Windows (.github/workflows/windows-look.yml), which is thrown away afterwards.
# Not for your own PC: it takes the mouse, changes the screen's size, and may install YAPP.
# The steps are in docs/testing-on-screen.md, "On Windows, without a PC".
param(
    [Parameter(Mandatory)][string]$Steps,
    [Parameter(Mandatory)][string]$Folder
)
$ErrorActionPreference = "Stop"
if (-not $env:GITHUB_ACTIONS) { throw "this takes over the mouse and the screen: only for GitHub's machines" }

$repository = (Resolve-Path "$PSScriptRoot/../..").Path
# Not the bash of Windows' own Linux, which comes first in the path.
$bash = "$env:ProgramFiles\Git\bin\bash.exe"
Add-Type -AssemblyName System.Drawing, UIAutomationClient, UIAutomationTypes
Add-Type -Path "$PSScriptRoot/Hands.cs"
New-Item -ItemType Directory -Force $Folder | Out-Null

# How long something may take to come, and how long the app has after each step.
$patience = [TimeSpan]::FromSeconds(20)
$settle = 500

# What went wrong without stopping the look, and the part of the steps it's at.
$script:wrong = @()
$script:part = $null

# The window the steps go to: its title, or nothing for YAPP's own.
$script:title = $null

function Wait-For([scriptblock]$find, [string]$else) {
    $clock = [Diagnostics.Stopwatch]::StartNew()
    while ($true) {
        $found = & $find
        if ($found) { return $found }
        if ($clock.Elapsed -gt $patience) { throw $else }
        Start-Sleep -Milliseconds 250
    }
}

# Every window on the screen that belongs to the app, the newest app first.
function App-Windows {
    $apps = @(Get-Process yapp-gpui, YAPP -ErrorAction SilentlyContinue | Sort-Object StartTime -Descending)
    foreach ($app in $apps) { [Hands]::Windows() | Where-Object { $_.Process -eq $app.Id } }
}

function Find-Window {
    if ($script:title) {
        [Hands]::Windows() | Where-Object { $_.Title -like "*$script:title*" } | Select-Object -First 1
    } else {
        App-Windows | Where-Object { $_.Title -eq "YAPP" -and $_.Class -ne "ConsoleWindowClass" } | Select-Object -First 1
    }
}

function The-Window {
    $name = if ($script:title) { "with '$script:title' in its title" } else { "of YAPP" }
    Wait-For { Find-Window } "no window $name"
}

function In-Front {
    $window = The-Window
    if (-not [Hands]::Front($window.Handle)) { throw "'$($window.Title)' doesn't come to the front" }
    $window
}

# The window gets what's typed, unless a menu or a dialog of its own has the keys, or it's away.
function Give-Keys {
    $window = Find-Window
    if ($window -and [Hands]::WhoHasKeys() -ne $window.Process) { In-Front | Out-Null }
}

# What a screen reader finds in these windows, with where it is on the screen.
function Read-Names($windows) {
    $ask = [Windows.Automation.CacheRequest]::new()
    $element = [Windows.Automation.AutomationElement]
    foreach ($property in $element::NameProperty, $element::ControlTypeProperty, $element::BoundingRectangleProperty,
        $element::IsOffscreenProperty, $element::HasKeyboardFocusProperty, $element::ClassNameProperty) { $ask.Add($property) }
    foreach ($window in $windows) {
        try {
            $scope = $ask.Activate()
            $found = $element::FromHandle($window.Handle).FindAll("Subtree", [Windows.Automation.Automation]::ControlViewCondition)
        } catch [Windows.Automation.ElementNotAvailableException] {
            continue # It closed meanwhile.
        } finally { $scope.Dispose() }
        foreach ($one in $found) {
            if ($one.Cached.Name) { $one.Cached }
        }
    }
}

# The window, and what belongs to it: a menu, a dialog. While YAPP's window is away, the menu of
# its icon alone.
function Look-Around {
    if (-not $script:title -and -not (Find-Window)) {
        $all = @(App-Windows)
        return $all | Where-Object { $_.Process -eq $all[0].Process }
    }
    $window = The-Window
    @($window) + @([Hands]::Windows() | Where-Object { $_.Process -eq $window.Process -and $_.Handle -ne $window.Handle })
}

function Find-Named($windows, [string]$name) {
    $all = @(Read-Names $windows | Where-Object {
            -not $_.IsOffscreen -and -not $_.BoundingRectangle.IsEmpty -and $_.BoundingRectangle.Width -gt 0 })
    $found = @($all | Where-Object Name -EQ $name)
    if (-not $found) { $found = @($all | Where-Object { $_.Name.StartsWith($name) }) }
    # What can be pressed, before a part of the page or a text that only says the same.
    $order = @{ "ControlType.Button" = 0; "ControlType.Group" = 2; "ControlType.Text" = 3 }
    $found | Sort-Object { $order[$_.ControlType.ProgrammaticName] ?? 1 } -Stable | Select-Object -First 1
}

# Clicks what's called that, once the mouse gets to it: a notification may lie over it for some
# seconds. `$where` says which windows, each time it's asked: a menu may still be opening.
function Click-Named([scriptblock]$where, [string]$name, [string]$button = "left", [string]$else = "nothing on the screen is called '$name'") {
    $clock = [Diagnostics.Stopwatch]::StartNew()
    while ($clock.Elapsed -lt $patience) {
        $windows = @(& $where)
        $found = Find-Named $windows $name
        if ($found) {
            $at = $found.BoundingRectangle
            $x, $y = [int]($at.X + $at.Width / 2), [int]($at.Y + $at.Height / 2)
            if ([Hands]::At($x, $y) -in $windows.Handle) {
                [Hands]::Click($x, $y, $button, 1)
                return
            }
            $else = "something lies over '$name'"
        }
        Start-Sleep -Milliseconds 250
    }
    throw $else
}

function Save-Picture([string]$file, $at) {
    if ($file -notmatch '^[\w-]+\.png$') { throw "a picture is called like menu.png" }
    $picture = [Drawing.Bitmap]::new($at.Width, $at.Height)
    $drawing = [Drawing.Graphics]::FromImage($picture)
    $drawing.CopyFromScreen($at.X, $at.Y, 0, 0, $picture.Size)
    $drawing.Dispose()
    $picture.Save((Join-Path (Resolve-Path $Folder) $file), [Drawing.Imaging.ImageFormat]::Png)
    $picture.Dispose()
}

# A point inside the window, from the top left of what's under its title bar.
function On-Screen([string]$x, [string]$y) {
    $inside = [Hands]::Inside((In-Front).Handle)
    if ([int]$x -ge $inside.Width -or [int]$y -ge $inside.Height) { throw "$x $y is outside the window" }
    ($inside.X + [int]$x), ($inside.Y + [int]$y)
}

# Says that something is wrong. The look goes on, and fails at its end.
function Say-Wrong([string]$what) {
    $script:wrong += $what
    "::error::$what" | Out-Host
}

function Sandbox {
    & $bash scripts/sandbox.sh @args | Out-Host
    if ($LASTEXITCODE) { throw "sandbox.sh $($args[0]) failed" }
}

# Opens the app as somebody, and leaves the question for recovery codes behind it. It isn't
# asked every time.
function Open-App([string]$how, [string]$who) {
    Sandbox $how $who
    $script:title = $null
    In-Front | Out-Null
    $clock = [Diagnostics.Stopwatch]::StartNew()
    $asks = Wait-For {
        if (Find-Named (The-Window) "Later") { "yes" }
        elseif ($clock.Elapsed.TotalSeconds -gt 8 -and (Find-Named (The-Window) "Message #")) { "no" }
    } "the app doesn't come to its chat"
    if ($asks -eq "no") { return }
    Click-Named { The-Window } "Later"
    Wait-For { -not (Find-Named (The-Window) "Later") } "the app stays at its recovery codes" | Out-Null
}

# The icon by the clock. Windows keeps a new one behind the arrow beside it.
function Click-Clock([string]$button) {
    $bar = { [Hands]::Windows() | Where-Object { $_.Class -in "Shell_TrayWnd", "TopLevelWindowForOverflowXamlIsland" } }
    if (-not (Find-Named (& $bar) "YAPP")) {
        Click-Named $bar "Show Hidden Icons"
        Start-Sleep -Milliseconds $settle
    }
    # One that was ended by force leaves its icon there until the mouse comes by.
    foreach ($icon in @(Read-Names (& $bar) | Where-Object { $_.Name.StartsWith("YAPP") -and -not $_.BoundingRectangle.IsEmpty })) {
        $at = $icon.BoundingRectangle
        [Hands]::Move([int]($at.X + $at.Width / 2), [int]($at.Y + $at.Height / 2))
        Start-Sleep -Milliseconds $settle
    }
    Click-Named $bar "YAPP" $button "YAPP has no icon by the clock"
}

# A new Windows here has Do not disturb on, and shows no notification. Its button has the keys
# when the notifications open.
function Let-Notify {
    [Hands]::Keys("win-n")
    Start-Sleep -Milliseconds 2000
    $button = [Windows.Automation.AutomationElement]::FocusedElement
    $toggle = $null
    if ($button.TryGetCurrentPattern([Windows.Automation.TogglePattern]::Pattern, [ref]$toggle) -and $toggle.Current.ToggleState -eq "On") {
        $toggle.Toggle()
        "'$($button.Current.Name)' was on"
        Start-Sleep -Milliseconds 500
    } else {
        "::warning::no Do not disturb to turn off ('$($button.Current.Name)'): notifications may not show"
    }
    [Hands]::Keys("escape")
    Start-Sleep -Milliseconds 1000
}

# The installer people get, made from the programs that are here.
function Open-Setup {
    $version = (Select-String '^version = "(.*)"$' apps/desktop-gpui/Cargo.toml | Select-Object -First 1).Matches.Groups[1].Value
    $programs = "$repository\target\debug"
    & "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe" /Qp "/DAppVersion=$version" "/DSourceExe=$programs\yapp-gpui.exe" `
        "/DTermExe=$programs\yapp-term.exe" "/DGameExe=$programs\yapp-game.exe" "/DPanelExe=$programs\yapp-panel.exe" `
        "/O$repository\target\setup" packaging\windows\yapp.iss | Out-Host
    if ($LASTEXITCODE) { throw "the installer couldn't be made" }
    Start-Process "$repository\target\setup\YAPP-$version-windows-x86_64-setup.exe"
}

function Set-Dark([bool]$dark) {
    foreach ($name in "AppsUseLightTheme", "SystemUsesLightTheme") {
        Set-ItemProperty HKCU:\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize $name ([int](-not $dark)) -Type DWord
    }
    [Hands]::ColorsChanged()
}

. "$PSScriptRoot/programs.ps1"

function Do-Step([string]$step) {
    $word, $rest = $step -split '\s+', 2
    $words = @("$rest" -split '\s+' | Where-Object { $_ })
    switch -CaseSensitive ($word) {
        "size" {
            if ($rest -notmatch '^(\d+)x(\d+)$') { throw "size 1200x800" }
            [Hands]::Resize((In-Front).Handle, [int]$Matches[1], [int]$Matches[2])
        }
        "light" { Set-Dark $false }
        "dark" { Set-Dark $true }
        "open" {
            In-Front | Out-Null
            [Hands]::Keys("ctrl-k"); Start-Sleep -Milliseconds $settle
            [Hands]::Type($rest.TrimStart("#")); Start-Sleep -Milliseconds $settle
            [Hands]::Keys("enter")
        }
        { $_ -in "click", "double-click", "right-click" } {
            $x, $y = On-Screen @words
            [Hands]::Click($x, $y, $(if ($word -eq "right-click") { "right" } else { "left" }), $(if ($word -eq "double-click") { 2 } else { 1 }))
        }
        "move" { $x, $y = On-Screen @words; [Hands]::Move($x, $y) }
        "hold" { $x, $y = On-Screen @words; [Hands]::Move($x, $y); [Hands]::Button("left", $true) }
        "let-go" { [Hands]::Button("left", $false) }
        "scroll" { $x, $y = On-Screen $words[0] $words[1]; [Hands]::Move($x, $y); [Hands]::Wheel([int]$words[2]) }
        "key" { Give-Keys; foreach ($key in $words) { [Hands]::Keys($key); Start-Sleep -Milliseconds 80 } }
        "type" { Give-Keys; [Hands]::Type($rest) }
        "press" {
            # Not brought to the front: that would close an open menu.
            Click-Named { Look-Around } $rest
        }
        "until" { Wait-For { Read-Names (Look-Around) | Where-Object { $_.Name.Contains($rest) } | Select-Object -First 1 } "'$rest' didn't come" | Out-Null }
        "wait" { Start-Sleep -Milliseconds ([int]$rest) }
        "names" {
            # The app says what it has once it's asked for the first time.
            Read-Names (Look-Around) | Out-Null; Start-Sleep -Milliseconds $settle
            Read-Names (Look-Around) | ForEach-Object {
                $keys = if ($_.HasKeyboardFocus) { "  <- has the keys" }
                $away = if ($_.IsOffscreen) { "  (not in view)" }
                "    $($_.ControlType.ProgrammaticName -replace '^ControlType\.'): $($_.Name)$keys$away"
            } | Out-Host
        }
        "windows" { [Hands]::Windows() | ForEach-Object { "    '$($_.Title)' ($($_.Class)), process $($_.Process)" } | Out-Host }
        "picture" { Save-Picture $rest ([Hands]::Outside((The-Window).Handle)) }
        "screen" { Save-Picture $rest ([Hands]::Screen()) }
        "window" { $script:title = $rest; In-Front | Out-Null }
        { $_ -in "minimize", "maximize", "close" } {
            $at = [Hands]::InTitleBar((In-Front).Handle, ("minimize", "maximize", "close").IndexOf($word))
            [Hands]::Click($at.X, $at.Y, "left", 1)
        }
        "clock" { Click-Clock $(if ($rest -eq "menu") { "right" } else { "left" }) }
        "app" { Open-App app $rest }
        "say" {
            $who, $where, $what = $rest -split '\s+', 3
            Sandbox say $who $where.TrimStart("#") $what
        }
        "setup" { Open-Setup }
        "fresh" { Open-Fresh $rest }
        "kill" { End-App }
        "quit" { Quit-App $rest | Out-Null }
        "like-a-release" { Drop-Console }
        "bot" { New-Bot (Full-Path $rest) }
        "folder" { Choose-Folder (Full-Path $rest) }
        "programs" { Show-Programs }
        "gone" { Wait-Gone }
        "watch" { Watch-Consoles }
        "seen" { Say-Consoles }
        "in-a-job" { [Hands]::IntoJob() }
        "python" { Set-Python $rest }
        default { throw "there's no step '$word' here" }
    }
}

Set-Location $repository
[Hands]::SeeRealPixels()
"screen: $([Hands]::ScreenSize(1920, 1080))"
Get-CimInstance Win32_VideoController | ForEach-Object { "graphics: $($_.Name)" }
"system: $((Get-CimInstance Win32_OperatingSystem).Caption) $([Environment]::OSVersion.Version)"
# The runner's own windows lie in front.
(New-Object -ComObject Shell.Application).MinimizeAll()
[Hands]::Windows() | Where-Object Title -EQ "System Properties" | ForEach-Object { [Hands]::Close($_.Handle) }
Let-Notify
Open-App up alice

$number = 0
$skips = $false
foreach ($line in Get-Content $Steps) {
    $number++
    $step = $line.Trim()
    if (-not $step -or $step.StartsWith("#")) { continue }
    if ($step -cmatch '^part (.+)$') {
        $script:part, $skips = $Matches[1], $false
        "::endgroup::"
        "::group::$script:part"
        continue
    }
    if ($skips) { continue }
    "$number  $step"
    try {
        Do-Step $step
        Start-Sleep -Milliseconds $settle
    } catch {
        # Without parts it's all one, and stops here.
        $file = if ($script:part) { "stopped-$number.png" } else { "stopped.png" }
        Save-Picture $file ([Hands]::Screen())
        Say-Wrong "line ${number}: $step - $($_.Exception.Message) ($file shows how it was then)"
        if (-not $script:part) { break }
        $skips = $true
    }
}
"::endgroup::"
if ($script:wrong) {
    "wrong:"
    $script:wrong | ForEach-Object { "    $_" }
    exit 1
}
