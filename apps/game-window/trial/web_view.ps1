# web_view.ps1 <image|stable|beta|dev|canary>: puts the WebView2 of that channel on GitHub's
# Windows and names it for run.py. The coming ones are part of Edge's previews. For a runner
# that is thrown away afterwards, never for somebody's own computer.
#
# Channels and links: https://learn.microsoft.com/microsoft-edge/webview2/how-to/set-preview-channel
param([Parameter(Mandatory)][ValidateSet("image", "stable", "beta", "dev", "canary")][string]$Channel)
$ErrorActionPreference = "Stop"
$ProgressPreference = "SilentlyContinue"

$shared = ${env:ProgramFiles(x86)}
$from = @{
    stable = "https://go.microsoft.com/fwlink/?linkid=2124701"
    beta   = "https://go.microsoft.com/fwlink/?linkid=2093376"
    dev    = "https://go.microsoft.com/fwlink/?linkid=2093291"
    canary = "https://go.microsoft.com/fwlink/?linkid=2084649&Channel=Canary&language=en"
}
$folders = @{
    image  = "$shared\Microsoft\EdgeWebView\Application"
    stable = "$shared\Microsoft\EdgeWebView\Application"
    beta   = "$shared\Microsoft\Edge Beta\Application"
    dev    = "$shared\Microsoft\Edge Dev\Application"
    canary = "$env:LOCALAPPDATA\Microsoft\Edge SxS\Application"
}

function Newest($folder) {
    Get-ChildItem $folder -Directory -ErrorAction SilentlyContinue |
        Where-Object Name -Match '^\d+(\.\d+){3}$' |
        Sort-Object { [version]$_.Name } | Select-Object -Last 1
}

if ($from[$Channel]) {
    $file = Join-Path $env:RUNNER_TEMP "web-view-$Channel"
    Invoke-WebRequest $from[$Channel] -OutFile $file
    # An installer for Windows is a program or a package: its first letters tell.
    $head = [IO.File]::ReadAllBytes($file)[0..1]
    $kind = if ($head[0] -eq 0x4D -and $head[1] -eq 0x5A) { "exe" } else { "msi" }
    Move-Item $file "$file.$kind" -Force
    $file = "$file.$kind"
    $signed = Get-AuthenticodeSignature $file
    if ($signed.Status -ne "Valid" -or $signed.SignerCertificate.Subject -notmatch 'O=Microsoft Corporation,') {
        throw "$Channel isn't signed by Microsoft: $($signed.Status) $($signed.SignerCertificate.Subject)"
    }
    $done = if ($kind -eq "msi") {
        Start-Process msiexec -ArgumentList "/i", "`"$file`"", "/qn", "/norestart" -Wait -PassThru
    } else {
        Start-Process $file -ArgumentList "/silent", "/install" -Wait -PassThru
    }
    "the installer ended with $($done.ExitCode)"
}
$found = Newest $folders[$Channel]
if (-not $found) { throw "no web view in $($folders[$Channel])" }
"$Channel is $($found.Name)"
# run.py checks that this one really ran.
"TRIAL_WEB_VIEW=$($found.Name)" >> $env:GITHUB_ENV
# The one Windows has is found as on anybody's computer. The others have to be named.
if ($Channel -notin "image", "stable") {
    "WEBVIEW2_BROWSER_EXECUTABLE_FOLDER=$($found.FullName)" >> $env:GITHUB_ENV
}
