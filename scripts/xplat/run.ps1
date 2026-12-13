# Founder-run evidence on Windows (plan Task 16). macOS/Linux: scripts/xplat/run.sh.
#
#   $env:MACHINE = "win-local"; powershell -ExecutionPolicy Bypass -File scripts\xplat\run.ps1
#   $env:SKIP_BENCH = "1"   # build and test only
#
# Steps: prerequisites -> cargo test -> release builds of both desktop apps -> fixture ->
# yapp-bench (launch, scroll, switch) for both apps. Everything lands in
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
function Run($key, [scriptblock]$block) {
    & $block
    if ($LASTEXITCODE -eq 0) { Record $key "pass" } else { Record $key "FAIL" }
}

Step "prerequisites (Windows, machine $Machine)"
$missing = $false
function Need($cmd, $hint) {
    if (Have $cmd) { Write-Host "ok      $cmd" } else { Write-Host "MISSING $cmd - $hint"; $script:missing = $true }
}
Need "cargo" "install rustup from https://rustup.rs (choose the MSVC toolchain)"
Need "node" "install Node 26 (winget install OpenJS.NodeJS)"
Need "pnpm" "corepack enable; corepack prepare pnpm@latest --activate"
if (Have "node") {
    $major = [int](node -p "process.versions.node.split('.')[0]")
    if ($major -lt 26) { Write-Host "MISSING Node >= 26 (found $(node -v))"; $missing = $true }
}
# MSVC build tools: link.exe is found through vswhere, not PATH.
$vswhere = Join-Path ${env:ProgramFiles(x86)} "Microsoft Visual Studio\Installer\vswhere.exe"
$msvc = $null
if (Test-Path $vswhere) {
    $msvc = & $vswhere -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
}
if ($msvc) { Write-Host "ok      MSVC build tools ($msvc)" }
else { Write-Host "MISSING MSVC build tools - winget install Microsoft.VisualStudio.2022.BuildTools (workload: Desktop development with C++)"; $missing = $true }
# WebView2 runtime (ships with Windows 11; Evergreen installer otherwise).
$wv2 = @(
    "HKLM:\SOFTWARE\WOW6432Node\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}",
    "HKCU:\Software\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}"
) | Where-Object { Test-Path $_ }
if ($wv2) { Write-Host "ok      WebView2 runtime" }
else { Write-Host "MISSING WebView2 runtime - https://developer.microsoft.com/microsoft-edge/webview2/"; $missing = $true }
$docker = $false
if (Have "docker") {
    docker info *> $null
    $docker = ($LASTEXITCODE -eq 0)
}
if ($docker) { Write-Host "ok      docker (Postgres-backed tests will run)" }
else { Write-Host "absent  docker - optional; Postgres-backed server tests will be SKIPPED" }
if ($missing) {
    Record "prerequisites" "missing"
    Write-Host "Install the missing prerequisites above and re-run."
    Stop-Transcript | Out-Null
    exit 1
}
Record "prerequisites" "ok"

Step "machine and toolchain"
rustc -Vv; node -v; pnpm -v
Get-CimInstance Win32_OperatingSystem | Select-Object Caption, Version, BuildNumber | Format-List
Get-CimInstance Win32_Processor | Select-Object Name, NumberOfCores | Format-List
Get-CimInstance Win32_VideoController | Select-Object Name, CurrentRefreshRate, CurrentHorizontalResolution, CurrentVerticalResolution | Format-List

Step "cargo test --workspace"
if ($docker) {
    docker compose -f deployment/compose.dev.yaml up -d --wait
    $env:DATABASE_URL = "postgres://yapp:yapp-dev-only@127.0.0.1:55532/yapp"
    Run "tests" { cargo test --workspace }
} else {
    Write-Host "NOTICE: Docker absent - excluding yapp-server and its Postgres-backed tests."
    cargo test --workspace --exclude yapp-server
    if ($LASTEXITCODE -eq 0) { Record "tests" "pass (server tests skipped: no docker)" } else { Record "tests" "FAIL" }
}

Step "web tests (Tauri front end)"
Push-Location apps\desktop-tauri
Run "web" { pnpm install --frozen-lockfile; if ($LASTEXITCODE -eq 0) { pnpm lint }; if ($LASTEXITCODE -eq 0) { pnpm test }; if ($LASTEXITCODE -eq 0) { pnpm exec tsc --noEmit } }
Pop-Location

Step "release builds"
Run "build_gpui" { cargo build --release -p yapp-gpui -p yapp-bench -p yapp-cli }
Push-Location apps\desktop-tauri
# The configured bundle targets (.app/.dmg) are macOS-only; build the plain executable.
Run "build_tauri" { pnpm tauri build --no-bundle }
Pop-Location

Step "fixture"
if (-not (Test-Path $Fixture)) { .\target\release\yapp-cli.exe fixture build --out $Fixture }
if (Test-Path $Fixture) { Record "fixture" "ok"; (Get-FileHash -Algorithm SHA256 $Fixture).Hash } else { Record "fixture" "FAIL" }

$Gpui = Join-Path (Get-Location) "target\release\yapp-gpui.exe"
$Tauri = Join-Path (Get-Location) "target\release\yapp-tauri.exe"

Step "sizes"
Get-Item $Gpui, $Tauri -ErrorAction SilentlyContinue | Select-Object Name, Length | Format-Table

Step "yapp-bench"
if ($env:SKIP_BENCH -eq "1") {
    Record "bench" "skipped (SKIP_BENCH=1)"
} else {
    .\target\release\yapp-bench.exe machine | Tee-Object -FilePath (Join-Path $Out "xplat-$Stamp-machine.json")
    foreach ($app in @("gpui", "tauri")) {
        $exe = if ($app -eq "gpui") { $Gpui } else { $Tauri }
        foreach ($mode in @("launch", "scroll", "switch")) {
            $runs = if ($mode -eq "launch") { 11 } else { 5 }
            $dest = Join-Path $Out "xplat-$Stamp-$app-$mode.json"
            Run "bench_${app}_$mode" { .\target\release\yapp-bench.exe desktop --app $exe --fixture $Fixture --machine $Machine --runs $runs --mode $mode --out $dest }
        }
    }
}

Step "summary"
$commit = (git rev-parse HEAD) 2>$null
git diff --quiet 2>$null
if ($LASTEXITCODE -ne 0) { $commit = "$commit (dirty)" }
[ordered]@{ schema = 1; machine = $Machine; os = "Windows"; stamp = $Stamp; commit = $commit; steps = $Steps } |
    ConvertTo-Json -Depth 4 | Set-Content -Encoding utf8 $Summary
Get-Content $Summary
Stop-Transcript | Out-Null
# The log is meant to be committed: drop the user name, profile path and machine name
# (the transcript header records them).
$text = Get-Content -Raw $Log
foreach ($secret in @($env:USERPROFILE, $env:COMPUTERNAME, $env:USERNAME)) {
    if ($secret) { $text = $text.Replace($secret, "<redacted>") }
}
Set-Content -Encoding utf8 -NoNewline -Path $Log -Value $text
Compress-Archive -Force -Path $Log -DestinationPath "$Log.zip"
Write-Host "log: $Log.zip"
Write-Host "Done. Commit or send back the folder $Out, then fill in docs\benchmarks\platform-results-template.md."
