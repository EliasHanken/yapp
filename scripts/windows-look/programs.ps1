# The steps about the programs that YAPP starts, and what they leave behind. Part of look.ps1.

# What YAPP and a bot of bot/ start, by the names Windows has for them.
$startedNames = '^(yapp-panel|python[\d.]*|pythonw|py|ping|taskkill)(\.exe)?$'
# Those of the machine's own that were there before.
$before = @(Get-Process | Where-Object ProcessName -Match $startedNames | ForEach-Object Id)
# How long they have to be gone once YAPP stops them.
$leave = [TimeSpan]::FromSeconds(5)

# `~` is the home folder of whoever this is.
function Full-Path([string]$path) { $path -replace '^~', $env:USERPROFILE }

function Started { @(Get-Process | Where-Object { $_.ProcessName -match $startedNames -and $_.Id -notin $before }) }

# YAPP and all it started, each with what started it and with what.
function Show-Programs {
    $all = @(Get-CimInstance Win32_Process)
    $ours = @($all | Where-Object {
            ($_.Name -match $startedNames -and $_.ProcessId -notin $before) -or $_.Name -in "yapp-gpui.exe", "YAPP.exe" })
    $hosts = @($all | Where-Object { $_.Name -eq "conhost.exe" -and $_.ParentProcessId -in $ours.ProcessId })
    if (-not $ours) { "    none of YAPP's" | Out-Host }
    foreach ($one in @($ours) + $hosts | Sort-Object CreationDate) {
        $parent = $all | Where-Object ProcessId -EQ $one.ParentProcessId | Select-Object -First 1
        $by = if ($parent) { $parent.Name } else { "gone" }
        $job = try { [Hands]::Jobs((Get-Process -Id $one.ProcessId)) } catch { "gone meanwhile" }
        "    $($one.ProcessId) $($one.Name), started by $($one.ParentProcessId) ($by), ${job}: $($one.CommandLine)" | Out-Host
    }
}

# Nothing that YAPP started is left in time. What is left is said, and ended for the next steps.
function Wait-Gone {
    $clock = [Diagnostics.Stopwatch]::StartNew()
    while (($left = @(Started)) -and $clock.Elapsed -lt $leave) { Start-Sleep -Milliseconds 50 }
    if ($left) {
        Say-Wrong "${script:part}: still there after $($leave.TotalSeconds) s: $(($left | ForEach-Object { "$($_.ProcessName) $($_.Id)" }) -join ', ')"
        Show-Programs
        $left | Stop-Process -Force -ErrorAction SilentlyContinue
    } else {
        "    all gone after $([int]$clock.ElapsedMilliseconds) ms" | Out-Host
        Show-Programs
    }
}

function End-App {
    $apps = @(Get-Process yapp-gpui, YAPP -ErrorAction SilentlyContinue)
    $apps | Stop-Process -Force
    $apps | ForEach-Object { $_.WaitForExit() }
}

# Opens the app as somebody who was never here before, but for what the server knows.
function Open-Fresh([string]$who) {
    End-App
    Started | Stop-Process -Force -ErrorAction SilentlyContinue
    Remove-Item -Recurse -Force "target/sandbox/$who", "target/sandbox/$who.signed-in" -ErrorAction SilentlyContinue
    Open-App app $who
}

# A debug build has a console, which what it starts would write to. People's YAPP has none, and
# then Windows opens one for each program that isn't told otherwise.
function Drop-Console {
    End-App
    $file = "$repository\target\debug\yapp-gpui.exe"
    $bytes = [IO.File]::ReadAllBytes($file)
    $at = [BitConverter]::ToInt32($bytes, 0x3C) + 0x5C # the subsystem, in the program's header
    if ($bytes[$at] -notin 2, 3) { throw "that's not a program's header" }
    $bytes[$at] = 2
    [IO.File]::WriteAllBytes($file, $bytes)
}

# Quits YAPP by the menu of its icon by the clock, by its window's X once YAPP doesn't stay there,
# or with what the last step pressed. The look fails if it crashes on the way.
function Quit-App([string]$by) {
    $app = Get-Process yapp-gpui, YAPP -ErrorAction SilentlyContinue | Sort-Object StartTime -Descending | Select-Object -First 1
    if (-not $app) { throw "no YAPP to quit" }
    $app.Handle | Out-Null # without it there's no exit code later
    switch ($by) {
        "clock" { Click-Clock "right"; Start-Sleep -Milliseconds $settle; Click-Named { Look-Around } "Quit YAPP" }
        "window" { $at = [Hands]::InTitleBar((In-Front).Handle, 2); [Hands]::Click($at.X, $at.Y, "left", 1) }
        default { throw "quit clock or window" }
    }
    $clock = [Diagnostics.Stopwatch]::StartNew()
    if (-not $app.WaitForExit([int]$patience.TotalMilliseconds)) { throw "YAPP doesn't quit" }
    $code = "0x{0:X8}" -f $app.ExitCode
    "    ended with $code after $([int]$clock.ElapsedMilliseconds) ms" | Out-Host
    if ($app.ExitCode) { Say-Wrong "${script:part}: YAPP crashed as it quit, with $code" }
    $app
}

function New-Bot([string]$folder) {
    New-Item -ItemType Directory -Force $folder | Out-Null
    Copy-Item "$PSScriptRoot/bot/*" $folder
}

# Windows' own dialog, by its keys alone.
function Choose-Folder([string]$folder) {
    $dialog = { App-Windows | Where-Object Class -EQ "#32770" | Select-Object -First 1 }
    $open = Wait-For $dialog "no dialog of Windows'"
    if (-not [Hands]::Front($open.Handle)) { throw "the dialog doesn't come to the front" }
    [Hands]::Type($folder)
    Start-Sleep -Milliseconds 1000
    $field = [Windows.Automation.AutomationElement]::FocusedElement.Current
    "    typed in '$($field.Name)' of '$($open.Title)'" | Out-Host
    # The first Enter goes into the folder, the next one chooses it.
    foreach ($time in 1..5) {
        [Hands]::Keys("enter")
        Start-Sleep -Milliseconds 1500
        if (-not (& $dialog)) { return }
    }
    throw "the dialog stays open"
}

$consoles = '^\S+ (ConsoleWindowClass|CASCADIA_HOSTING_WINDOW_CLASS|PseudoConsoleWindow)'

# Looks for windows that come and go. It first opens a console itself, to know that it sees one.
function Watch-Consoles {
    [Hands]::Watch()
    Start-Sleep -Milliseconds 200
    Start-Process cmd.exe -ArgumentList "/c exit" -Wait
    Start-Sleep -Milliseconds 500
    $own = @([Hands]::Came() -match $consoles)
    if (-not $own) { throw "a console that opened wasn't seen, so none would be" }
    "    sees them: $($own[0])" | Out-Host
    [Hands]::Watch()
}

function Say-Consoles {
    $came = [Hands]::Came()
    "    $([Hands]::Watched()); windows that came: $($came.Count)" | Out-Host
    $came | ForEach-Object { "    $_" } | Out-Host
    $black = @($came -match $consoles)
    if ($black) { Say-Wrong "${script:part}: a console flashed up: $($black -join '; ')" }
}

# What a computer has of Python, for the YAPP that's opened next: `none`, only the `store`'s
# python3, which opens the Store, or its own `back`. `installed` puts it back for what Windows
# starts from now on, while the YAPP that's open keeps the path it has.
function Set-Python([string]$which) {
    $script:path ??= $env:PATH
    $script:kept ??= @{}
    $launcher, $aside = "$env:windir\py.exe", "$env:windir\py.exe.aside"
    if ($which -in "back", "installed") {
        foreach ($whose in $script:kept.Keys) { [Environment]::SetEnvironmentVariable("Path", $script:kept[$whose], $whose) }
        $all = "Machine", "User" | ForEach-Object { [Environment]::GetEnvironmentVariable("Path", $_) -split ';' }
        "    Windows' path has Python in: $(($all | Where-Object { $_ -match 'python|WindowsApps' }) -join ', ')" | Out-Host
        if ($which -eq "back") {
            $env:PATH = $script:path
            if (Test-Path $aside) { Move-Item $aside $launcher }
        }
        return
    }
    if ($which -notin "none", "store") { throw "python none, store, installed or back" }
    if (Test-Path $launcher) { Move-Item $launcher $aside }
    $has = { param($folder) @("python", "python3", "py").Where({ Test-Path -LiteralPath (Join-Path $folder "$_.exe") }) }
    $without = { param($path) ("$path" -split ';' | Where-Object { $_ -and -not (& $has $_) }) -join ';' }
    foreach ($whose in "User", "Machine") {
        if (-not $script:kept.ContainsKey($whose)) { $script:kept[$whose] = [Environment]::GetEnvironmentVariable("Path", $whose) }
        [Environment]::SetEnvironmentVariable("Path", (& $without $script:kept[$whose]), $whose)
    }
    $env:PATH = & $without $script:path
    if ($which -eq "store") {
        $store = "$env:LOCALAPPDATA\Microsoft\WindowsApps"
        if (-not (Test-Path "$store\python3.exe")) {
            # This Windows has none, so it's one that does the same.
            $store = "$repository\target\store"
            New-Item -ItemType Directory -Force $store | Out-Null
            $source = 'class Stub { static int Main() { System.Console.Error.WriteLine("Python was not found; run without arguments to install from the Microsoft Store."); return 9009; } }'
            Set-Content "$store\stub.cs" $source
            & "$env:windir\Microsoft.NET\Framework64\v4.0.30319\csc.exe" /nologo "/out:$store\python3.exe" "$store\stub.cs" | Out-Host
            if ($LASTEXITCODE) { throw "no python3 like the Store's" }
        }
        $env:PATH += ";$store"
        "    python3 is $store\python3.exe" | Out-Host
    }
    $found = @(Get-Command python, python3, py -CommandType Application -ErrorAction SilentlyContinue)
    "    in the path: $(if ($found) { $found.Source -join ', ' } else { 'no Python' })" | Out-Host
}
