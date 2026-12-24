# Installs the YAPP desktop app on Windows, or updates it to the newest version:
#
#   irm https://raw.githubusercontent.com/EliasHanken/yapp/main/install.ps1 | iex
#
# It runs YAPP's own installer: for your user only, no administrator. The download comes
# from this repository's releases and is checked against the SHA-256 GitHub lists for it.
# $env:YAPP_VERSION = '0.0.2' picks a version; $env:YAPP_NO_START = '1' doesn't open it.
# To remove it: Settings > Apps > Installed apps > YAPP.

# In a function, so nothing here stays in your PowerShell, and errors never close it.
function Install-Yapp {
    $ErrorActionPreference = 'Stop'
    $ProgressPreference = 'SilentlyContinue' # Windows PowerShell downloads far slower with it.
    [Net.ServicePointManager]::SecurityProtocol =
        [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
    $repo = 'EliasHanken/yapp'

    if (Get-Process -Name 'YAPP' -ErrorAction SilentlyContinue) {
        throw 'YAPP is open. Quit it, then run this again.'
    }
    # The installer would close it, and the shell in it.
    if (Get-Process -Name 'yapp-term' -ErrorAction SilentlyContinue) {
        throw 'You have a terminal open that was shared with YAPP. Leave it with "exit", then run this again.'
    }

    $releases = Invoke-RestMethod "https://api.github.com/repos/$repo/releases?per_page=100"
    $newest = $releases | ForEach-Object {
        if (-not $_.draft -and $_.tag_name -match '^desktop-v(\d+\.\d+\.\d+)$') {
            $version = $Matches[1]
            $setup = $_.assets | Where-Object name -eq "YAPP-$version-windows-x86_64-setup.exe"
            if ($setup -and (-not $env:YAPP_VERSION -or $env:YAPP_VERSION -eq $version)) {
                [pscustomobject]@{ Version = [version]$version; Setup = $setup }
            }
        }
    } | Sort-Object Version -Descending | Select-Object -First 1
    if (-not $newest) { throw "There's no Windows version to install. See https://github.com/$repo/releases" }
    if ($newest.Setup.digest -notmatch '^sha256:([0-9a-f]{64})$') {
        throw 'GitHub lists no SHA-256 for the download, so nothing was installed.'
    }
    $sum = $Matches[1]

    $folder = Join-Path ([IO.Path]::GetTempPath()) "yapp-$([guid]::NewGuid())"
    New-Item -ItemType Directory $folder | Out-Null
    try {
        $file = Join-Path $folder $newest.Setup.name
        Write-Host "Downloading YAPP $($newest.Version)"
        Invoke-WebRequest $newest.Setup.browser_download_url -OutFile $file -UseBasicParsing
        if ((Get-FileHash $file -Algorithm SHA256).Hash -ne $sum) {
            throw "The download isn't what GitHub lists, so nothing was installed."
        }
        $setup = Start-Process $file '/SILENT /SUPPRESSMSGBOXES /NORESTART' -Wait -PassThru
        if ($setup.ExitCode -ne 0) { throw "The installer stopped with code $($setup.ExitCode)." }
    } finally {
        Remove-Item $folder -Recurse -Force -ErrorAction SilentlyContinue
    }

    # 0.0.5 and older can't make the folder an update inside the app is downloaded to.
    # Without it only that update fails, so nothing here stops the install.
    if ($newest.Version -le [version]'0.0.5') {
        try {
            $data = Join-Path ([Environment]::GetFolderPath('ApplicationData')) 'yapp'
            $first = -not (Test-Path $data)
            New-Item -ItemType Directory -Force (Join-Path $data 'updates\downloads') | Out-Null
            # What the app notes at a first start, which it tells by an empty folder.
            if ($first) { [IO.File]::WriteAllText((Join-Path $data 'whats-new-seen'), "$($newest.Version)") }
        } catch {
            Write-Host "The folder for updates couldn't be made. If an update fails, run this again."
        }
    }

    Write-Host "YAPP $($newest.Version) is installed. It's in your Start menu."
    if (-not $env:YAPP_NO_START) {
        Start-Process (Join-Path $env:LOCALAPPDATA 'Programs\YAPP\YAPP.exe')
    }
}

Install-Yapp
