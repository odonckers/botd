# Installs botd, bot and botmemd from a GitHub release of odonckers/botd.
#
#   irm https://botd.sh/install.ps1 | iex
#
# It downloads the zip for this machine, checks it against the release's
# SHA-256, and copies the three commands into
# %LOCALAPPDATA%\Programs\botd\bin. It adds that folder to your user PATH, in
# HKCU, when it is missing. It never needs admin, never runs anything
# elevated, and writes nothing else.
#
# Settings, as environment variables:
#   BOTD_VERSION        A release, such as 0.1.0. The latest when unset.
#   BOTD_INSTALL_DIR    Where the commands go.
#   BOTD_DOWNLOAD_BASE  Where the zip and its .sha256 are downloaded from,
#                       instead of GitHub. For testing. It must be an https
#                       URL, or http on localhost.
#
# Set them before the command, in the same window:
#   $env:BOTD_VERSION = '0.1.0'; irm https://botd.sh/install.ps1 | iex
#
# It runs in Windows PowerShell 5.1 and in PowerShell 7.
# The source is site/public/install.ps1 in https://github.com/odonckers/botd.

# Everything is in functions, called on the last line, so a download cut off
# part way runs nothing. There is no param block, so it also works piped to iex.

$BotdRepo = 'https://github.com/odonckers/botd'
$BotdCommands = @('bot', 'botd', 'botmemd')

function Write-Botd {
    param([string]$Message)
    Write-Host "botd: $Message"
}

# Prints the release target for this machine: windows-x64 or windows-arm64.
function Get-BotdTarget {
    if ($PSVersionTable.PSVersion.Major -ge 6 -and -not $IsWindows) {
        throw "botd.exe is for Windows. On macOS and Linux, run: curl -fsSL https://botd.sh/install.sh | sh"
    }
    $arch = $null
    try {
        $arch = [System.Runtime.InteropServices.RuntimeInformation]::OSArchitecture.ToString()
    } catch {
        # Windows PowerShell on .NET before 4.7.1 has no RuntimeInformation.
        $arch = $env:PROCESSOR_ARCHITEW6432
        if (-not $arch) { $arch = $env:PROCESSOR_ARCHITECTURE }
    }
    switch -Regex ($arch) {
        '^(X64|AMD64)$' { return 'windows-x64' }
        '^ARM64$' { return 'windows-arm64' }
        default { throw "no build for $arch. Build from source: $BotdRepo#install" }
    }
}

# download <url> <file>
function Get-BotdFile {
    param([string]$Url, [string]$Path)
    try {
        Invoke-WebRequest -UseBasicParsing -Uri $Url -OutFile $Path
    } catch {
        throw "could not download $Url"
    }
}

# The user's own PATH, as stored in HKCU, with %VARS% left unexpanded.
function Get-BotdUserPath {
    $key = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey('Environment')
    try {
        return [string]$key.GetValue('Path', '', [Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames)
    } finally {
        $key.Close()
    }
}

# Writes the user's PATH to HKCU. It keeps the value's type, so %VARS% in it
# still expand, which [Environment]::SetEnvironmentVariable would not.
function Save-BotdUserPath {
    param([string]$Value)
    $key = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey('Environment', $true)
    try {
        $key.SetValue('Path', $Value, [Microsoft.Win32.RegistryValueKind]::ExpandString)
    } finally {
        $key.Close()
    }
    # Deleting a variable that does not exist is a no-op that still tells open
    # windows, such as Explorer, to read the environment again.
    [Environment]::SetEnvironmentVariable('BOTD_PATH_REFRESH', $null, 'User')
}

function Test-BotdPathHas {
    param([string]$PathValue, [string]$Dir)
    $want = $Dir.TrimEnd('\', '/')
    foreach ($entry in ($PathValue -split [regex]::Escape([IO.Path]::PathSeparator))) {
        if (-not $entry) { continue }
        $have = [Environment]::ExpandEnvironmentVariables($entry).TrimEnd('\', '/')
        if ($have -ieq $want) { return $true }
    }
    return $false
}

# Prints the major version of the newest PostgreSQL found, or 0 for none.
function Get-BotdPostgresMajor {
    $best = 0
    $initdb = Get-Command initdb -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
    if ($initdb) {
        try {
            $text = (& $initdb.Source --version) -join ' '
            if ($text -match '(\d+)(\.\d+)*\s*$') { $best = [int]$Matches[1] }
        } catch {
            # Not runnable. Look in the usual folders.
        }
    }
    foreach ($root in @($env:ProgramW6432, $env:ProgramFiles)) {
        if (-not $root) { continue }
        $folder = Join-Path $root 'PostgreSQL'
        if (-not (Test-Path -LiteralPath $folder)) { continue }
        foreach ($sub in Get-ChildItem -LiteralPath $folder -Directory -ErrorAction SilentlyContinue) {
            $initdbExe = Join-Path (Join-Path $sub.FullName 'bin') 'initdb.exe'
            if (($sub.Name -match '^(\d+)') -and (Test-Path -LiteralPath $initdbExe)) {
                $best = [Math]::Max($best, [int]$Matches[1])
            }
        }
    }
    return $best
}

function Install-Botd {
    $ErrorActionPreference = 'Stop'
    # Windows PowerShell 5.1 draws a progress bar that slows a download a lot.
    $ProgressPreference = 'SilentlyContinue'
    $tmp = $null
    try {
        # Windows PowerShell 5.1 may offer only TLS 1.0 to GitHub.
        try {
            [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
        } catch {
            # PowerShell 7 negotiates TLS on its own.
        }

        $target = Get-BotdTarget

        $version = "$env:BOTD_VERSION".Trim()
        if ($version.StartsWith('v')) { $version = $version.Substring(1) }
        if ($version -and $version -notmatch '^\d+\.\d+\.\d+([-+][0-9A-Za-z.+-]+)?$') {
            throw "BOTD_VERSION is '$version', which is not a release such as 0.1.0"
        }

        $base = "$env:BOTD_DOWNLOAD_BASE".Trim().TrimEnd('/')
        if ($base) {
            if ($base -notmatch '^(https://|http://(localhost|127\.0\.0\.1|\[::1\])([:/]|$))') {
                throw "BOTD_DOWNLOAD_BASE must be an https URL, or http on localhost"
            }
        } elseif ($version) {
            $base = "$BotdRepo/releases/download/v$version"
        } else {
            $base = "$BotdRepo/releases/latest/download"
        }

        if ($env:BOTD_INSTALL_DIR) {
            $dir = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($env:BOTD_INSTALL_DIR)
        } else {
            if (-not $env:LOCALAPPDATA) { throw 'LOCALAPPDATA is not set. Set BOTD_INSTALL_DIR.' }
            $dir = Join-Path $env:LOCALAPPDATA 'Programs\botd\bin'
        }

        $tmp = Join-Path ([IO.Path]::GetTempPath()) ('botd-' + [guid]::NewGuid().ToString('N'))
        New-Item -ItemType Directory -Path $tmp | Out-Null

        $archive = "botd-$target.zip"
        $label = if ($version) { $version } else { 'the latest release' }
        Write-Botd "downloading $label for $target"
        Get-BotdFile "$base/$archive" (Join-Path $tmp $archive)
        Get-BotdFile "$base/$archive.sha256" (Join-Path $tmp "$archive.sha256")

        $want = ((Get-Content -Raw -LiteralPath (Join-Path $tmp "$archive.sha256")).Trim() -split '\s+')[0].ToLowerInvariant()
        $got = (Get-FileHash -Algorithm SHA256 -LiteralPath (Join-Path $tmp $archive)).Hash.ToLowerInvariant()
        if ($want -ne $got) {
            throw "checksum mismatch for ${archive}: expected $want, got $got"
        }

        $out = Join-Path $tmp 'out'
        Expand-Archive -LiteralPath (Join-Path $tmp $archive) -DestinationPath $out

        New-Item -ItemType Directory -Force -Path $dir | Out-Null
        foreach ($cmd in $BotdCommands) {
            $src = Join-Path $out "$cmd.exe"
            if (-not (Test-Path -LiteralPath $src -PathType Leaf)) { throw "$archive has no $cmd.exe" }
            $dest = Join-Path $dir "$cmd.exe"
            $old = "$dest.old"
            # Windows will not overwrite a running exe, but it will rename one.
            # So a running botd keeps its old file until it exits.
            Remove-Item -LiteralPath $old -Force -ErrorAction SilentlyContinue
            if (Test-Path -LiteralPath $dest) { Move-Item -LiteralPath $dest -Destination $old -Force }
            Copy-Item -LiteralPath $src -Destination $dest -Force
            Remove-Item -LiteralPath $old -Force -ErrorAction SilentlyContinue
        }

        $installed = $null
        try { $installed = (& (Join-Path $dir 'botd.exe') --version 2>$null | Select-Object -First 1) } catch { $installed = $null }
        if (-not $installed) { $installed = 'botd' }
        Write-Botd "installed ${installed}: $($BotdCommands -join ' ') in $dir"

        # A bot, botd or botmemd elsewhere on PATH may run instead of ours.
        foreach ($cmd in $BotdCommands) {
            $other = Get-Command $cmd -CommandType Application -All -ErrorAction SilentlyContinue |
                Where-Object { $_.Source -and ((Split-Path -Parent $_.Source).TrimEnd('\', '/') -ine $dir.TrimEnd('\', '/')) } |
                Select-Object -First 1
            if ($other) {
                Write-Botd "$($other.Source) is also on PATH, so a new terminal may run that '$cmd', not $(Join-Path $dir "$cmd.exe")"
            }
        }

        if (-not (Test-BotdPathHas (Get-BotdUserPath) $dir)) {
            $user = (Get-BotdUserPath).TrimEnd(';')
            if ($user) { $user = "$user;$dir" } else { $user = $dir }
            Save-BotdUserPath $user
            Write-Botd "added $dir to your user PATH. New terminals will find the commands."
        }
        if (-not (Test-BotdPathHas $env:Path $dir)) {
            $env:Path = "$dir$([IO.Path]::PathSeparator)$env:Path"
        }

        $postgres = Get-BotdPostgresMajor
        if ($postgres -lt 16) {
            if ($postgres -gt 0) {
                Write-Botd "found PostgreSQL $postgres. botd needs 16 or newer, and runs its own database cluster from that install."
            } else {
                Write-Botd "PostgreSQL 16 or newer was not found. botd runs its own database cluster from your PostgreSQL install."
            }
            Write-Botd 'to install it, run:'
            Write-Host ''
            Write-Host '  winget install PostgreSQL.PostgreSQL.17'
            Write-Host ''
            Write-Botd "if it is installed somewhere else, set postgres_bin: $BotdRepo/blob/main/docs/configuration.md"
        }

        Write-Botd 'a running botd keeps the old version until it restarts'
        Write-Botd "next: run 'bot'. Docs: https://botd.sh"
        # The version and PostgreSQL probes may have failed on their own;
        # the install did not.
        $global:LASTEXITCODE = 0
    } catch {
        Write-Host "botd: $($_.Exception.Message)"
        $global:LASTEXITCODE = 1
    } finally {
        if ($tmp -and (Test-Path -LiteralPath $tmp)) {
            Remove-Item -LiteralPath $tmp -Recurse -Force -ErrorAction SilentlyContinue
        }
    }
}

Install-Botd
