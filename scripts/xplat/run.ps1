# Founder-run evidence on Windows (plan Task 16). macOS/Linux: scripts/xplat/run.sh.
#
#   $env:MACHINE = "win-local"; powershell -ExecutionPolicy Bypass -File scripts\xplat\run.ps1
#   $env:SKIP_BENCH = "1"   # build and test only
#
# Steps: prerequisites -> libwebrtc (scripts/libwebrtc.sh, in Git Bash) -> cargo test ->
# release builds of both desktop apps -> fixture -> yapp-bench (launch, scroll, switch)
# for both apps. Everything lands in
# docs\benchmarks\raw\<machine>\ plus a zipped log. Nothing is uploaded anywhere.
# Windows has no reliable cache drop, so only warm launches are reported (README).
$ErrorActionPreference = "Continue"
Set-Location (Join-Path $PSScriptRoot "..\..")

$Machine = if ($env:MACHINE) { $env:MACHINE } else { "win-local" }
$Stamp = Get-Date -Format "yyyy-MM-dd-HHmmss"
$Out = "docs\benchmarks\raw\$Machine"
New-Item -ItemType Directory -Force -Path $Out, "benchmarks\out" | Out-Null
$Log = Join-Path $Out "xplat-$Stamp.log"
$Summary = Join-Path $Out "xplat-$Stamp.json"
$Fixture = Join-Path (Get-Location) "benchmarks\out\fixture-v1.sqlite3"
$Steps = [ordered]@{}

Start-Transcript -Path $Log | Out-Null

function Step($name) { Write-Host ""; Write-Host "==> $name" }
function Record($key, $value) { $Steps[$key] = $value; Write-Host "--- ${key}: $value" }
function Have($cmd) { [bool](Get-Command $cmd -ErrorAction SilentlyContinue) }
# `Native <program> <args>`: runs a native program through the pipeline, because in
# Windows PowerShell 5.1 the transcript doesn't record one that writes straight to the
# console. The 2>&1 sits on the program itself: on a script block, 5.1 logs every stderr
# line twice, with an error record. No named parameters here or in Run, so arguments
# like -p pass through untouched; a bare -- doesn't (PowerShell drops it when calling a
# function), so quote it: '--'. The rest is always an array: a lone argument would be a
# string, and splatting a string passes it one character at a time.
# A stderr line arrives as an error record whose TargetObject is the line (printed as is,
# an empty one shows as the exception's type name). Other error records are PowerShell's
# own, such as a program that isn't there: they print their message.
# $LASTEXITCODE is the program's; it starts at -1, so a program that never ran is a FAIL
# rather than the previous program's code.
function Native {
    $exe = $args[0]
    $rest = @($args | Select-Object -Skip 1)
    $global:LASTEXITCODE = -1
    & $exe @rest 2>&1 | ForEach-Object {
        if ($_ -isnot [System.Management.Automation.ErrorRecord]) { "$_" }
        elseif ($_.Exception -is [System.Management.Automation.RemoteException]) { "$($_.TargetObject)" }
        else { "$_" }
    } | Out-Host
}
function Run { # <key> <program> <args>
    $key = $args[0]
    $rest = @($args | Select-Object -Skip 1)
    Native @rest
    if ($LASTEXITCODE -eq 0) { Record $key "pass" } else { Record $key "FAIL" }
}
# Every exit goes through here, so even a run that stops early leaves a summary and a
# scrubbed log in the folder that gets committed or sent.
function Finish($code) {
    Step "summary"
    $commit = (git rev-parse HEAD) 2>$null
    git diff --quiet 2>$null
    if ($LASTEXITCODE -ne 0) { $commit = "$commit (dirty)" }
    [ordered]@{ schema = 1; machine = $Machine; os = "Windows"; stamp = $Stamp; commit = $commit; steps = $Steps } |
        ConvertTo-Json -Depth 4 | Set-Content -Encoding utf8 $Summary
    Get-Content $Summary
    Stop-Transcript | Out-Null
    # The log is meant to be committed: drop the checkout's path, the profile path, the
    # user name and the machine name (the transcript header records the last three; cargo
    # prints the first two). Paths come as C:\x, C:/x, /c/x (Git Bash) and C:\\x (Rust's
    # {:?}); the checkout first, as it may sit under the profile. Paths match in any case,
    # as Windows paths do; names only as written, so a host named like the machine id
    # (win-<name>) doesn't blank it.
    $scrub = [ordered]@{}
    foreach ($pair in @(@($PWD.ProviderPath, "<repo>"), @($env:USERPROFILE, "<redacted>"))) {
        $path = $pair[0]
        if (-not $path) { continue }
        $scrub[$path] = $pair[1]
        $scrub[$path.Replace("\", "/")] = $pair[1]
        if ($path -match '^[A-Za-z]:\\') {
            $scrub["/" + $path.Substring(0, 1) + $path.Substring(2).Replace("\", "/")] = $pair[1]
        }
        $scrub[$path.Replace("\", "\\")] = $pair[1]
    }
    $text = Get-Content -Raw $Log
    foreach ($secret in $scrub.Keys) {
        $text = [regex]::Replace($text, [regex]::Escape($secret), $scrub[$secret], "IgnoreCase")
    }
    foreach ($name in @($env:COMPUTERNAME, $env:USERNAME)) {
        if ($name) { $text = $text.Replace($name, "<redacted>") }
    }
    Set-Content -Encoding utf8 -NoNewline -Path $Log -Value $text
    Compress-Archive -Force -Path $Log -DestinationPath "$Log.zip"
    Write-Host "log: $Log.zip"
    if ($code -eq 0) {
        Write-Host "Done. Commit or send back the folder $Out, then fill in docs\benchmarks\platform-results-template.md."
    }
    exit $code
}

Step "prerequisites (Windows, machine $Machine)"
$missing = $false
function Need($cmd, $hint) {
    if (Have $cmd) { Write-Host "ok      $cmd" } else { Write-Host "MISSING $cmd - $hint"; $script:missing = $true }
}
Need "cargo" "install rustup from https://rustup.rs (choose the MSVC toolchain)"
# Git Bash runs scripts/libwebrtc.sh. Not `bash` from PATH: that can be WSL's, which
# would fetch the Linux build. Git for Windows keeps it in <install>\bin\bash.exe, and
# `git --exec-path` names <install>\mingw64\libexec\git-core (or ucrt64\...), even when
# the git on PATH is a shim (scoop, chocolatey).
$GitBash = $null
if (Have "git") {
    $dir = (git --exec-path) -replace "/", "\"
    for ($up = 0; $dir -and -not $GitBash -and $up -lt 4; $up++) {
        $candidate = Join-Path $dir "bin\bash.exe"
        if (Test-Path $candidate) { $GitBash = $candidate }
        $dir = Split-Path -Parent $dir
    }
}
if ($GitBash) { Write-Host "ok      Git Bash ($GitBash)" }
else { Write-Host "MISSING Git Bash - install Git for Windows: winget install Git.Git"; $missing = $true }
# MSVC build tools: link.exe is found through vswhere, not PATH.
$vswhere = Join-Path ${env:ProgramFiles(x86)} "Microsoft Visual Studio\Installer\vswhere.exe"
$msvc = $null
if (Test-Path $vswhere) {
    $msvc = & $vswhere -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
}
if ($msvc) { Write-Host "ok      MSVC build tools ($msvc)" }
else { Write-Host "MISSING MSVC build tools - winget install Microsoft.VisualStudio.2022.BuildTools (workload: Desktop development with C++)"; $missing = $true }
$docker = $false
if (Have "docker") {
    docker info *> $null
    $docker = ($LASTEXITCODE -eq 0)
}
if ($docker) { Write-Host "ok      docker (Postgres-backed tests will run)" }
else { Write-Host "absent  docker - optional; Postgres-backed server tests will be SKIPPED" }
# libwebrtc's deepest file is 178 characters below its folder, so in a deep checkout its
# paths pass Windows' 260-character limit, which only long paths lift. Not fatal: this
# hasn't been tried with long paths off.
$longPaths = (Get-ItemProperty "HKLM:\SYSTEM\CurrentControlSet\Control\FileSystem" -Name LongPathsEnabled -ErrorAction SilentlyContinue).LongPathsEnabled -eq 1
$deepest = (Get-Location).Path.Length + "\.libwebrtc\.unpacking\win-x64-release\".Length + 178
if ($longPaths) { Write-Host "ok      long paths" }
elseif ($deepest -ge 260) {
    Write-Host "warning long paths are off, and libwebrtc's deepest path here is $deepest characters (limit 260): unpacking or building may fail. Clone to a shorter folder (such as C:\dev\yapp), or turn long paths on (as administrator: Set-ItemProperty HKLM:\SYSTEM\CurrentControlSet\Control\FileSystem LongPathsEnabled 1)"
}
if ($missing) {
    Record "prerequisites" "missing"
    Write-Host "Install the missing prerequisites above and re-run."
    Finish 1
}
Record "prerequisites" "ok"

Step "libwebrtc (voice; downloaded once, checked against its SHA-256)"
Native $GitBash scripts/libwebrtc.sh
if ($LASTEXITCODE -ne 0) {
    Record "libwebrtc" "FAIL"
    Write-Host "The tests and builds need libwebrtc. Fix the error above, or run scripts/libwebrtc.sh in Git Bash, and re-run."
    Finish 1
}
Record "libwebrtc" "ok"

Step "machine and toolchain"
Native rustc -Vv
Get-CimInstance Win32_OperatingSystem | Select-Object Caption, Version, BuildNumber | Format-List
Get-CimInstance Win32_Processor | Select-Object Name, NumberOfCores | Format-List
Get-CimInstance Win32_VideoController | Select-Object Name, CurrentRefreshRate, CurrentHorizontalResolution, CurrentVerticalResolution | Format-List

Step "cargo test --workspace"
if ($docker) {
    Native docker compose -f deployment/compose.dev.yaml up -d --wait
    $env:DATABASE_URL = "postgres://yapp:yapp-dev-only@127.0.0.1:55532/yapp"
    Run "tests" cargo test --workspace
} else {
    Write-Host "NOTICE: Docker absent - excluding yapp-server and its Postgres-backed tests."
    Native cargo test --workspace --exclude yapp-server
    if ($LASTEXITCODE -eq 0) { Record "tests" "pass (server tests skipped: no docker)" } else { Record "tests" "FAIL" }
}

Step "release builds"
# Not what ships: that's `yapp-desktop` with `--profile dist`, smaller and much slower to
# build. Everybody measures this one, so the machines compare with each other.
Run "build_gpui" cargo build --release -p yapp-gpui -p yapp-bench -p yapp-cli

Step "fixture"
if (-not (Test-Path $Fixture)) { Native .\target\release\yapp-cli.exe fixture build --out $Fixture }
if (Test-Path $Fixture) { Record "fixture" "ok"; (Get-FileHash -Algorithm SHA256 $Fixture).Hash } else { Record "fixture" "FAIL" }

$Gpui = Join-Path (Get-Location) "target\release\yapp-gpui.exe"

Step "sizes"
Get-Item $Gpui -ErrorAction SilentlyContinue | Select-Object Name, Length | Format-Table

Step "yapp-bench"
if ($env:SKIP_BENCH -eq "1") {
    Record "bench" "skipped (SKIP_BENCH=1)"
} else {
    # Not Tee-Object: in PowerShell 5.1 it writes UTF-16, which git stores as binary.
    $machineJson = .\target\release\yapp-bench.exe machine
    $machineJson
    [IO.File]::WriteAllLines((Join-Path (Get-Location) (Join-Path $Out "xplat-$Stamp-machine.json")), [string[]]$machineJson)
    foreach ($mode in @("launch", "scroll", "switch")) {
        $runs = if ($mode -eq "launch") { 11 } else { 5 }
        $dest = Join-Path $Out "xplat-$Stamp-gpui-$mode.json"
        Run "bench_gpui_$mode" .\target\release\yapp-bench.exe desktop --app $Gpui --fixture $Fixture --machine $Machine --runs $runs --mode $mode --out $dest
    }
}

Finish 0
