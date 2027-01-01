# Installs Heavy on Windows 10 (1809 or later) or 11, or updates it, from the latest release. In PowerShell:
#   irm https://github.com/asherchok/heavy/releases/latest/download/get.ps1 | iex
# It puts heavy.exe in .local\bin in your user folder, adds that folder to your PATH, and sets up your coding agents.
& {
    $ErrorActionPreference = 'Stop'
    $ProgressPreference = 'SilentlyContinue'
    if ($env:OS -ne 'Windows_NT') { throw 'This installer is for Windows. On a Mac or Linux, use get.sh.' }
    if ([Environment]::OSVersion.Version.Build -lt 17763) { throw 'Heavy needs Windows 10 version 1809 or later.' }
    # Asked of Windows itself: a PowerShell made for another processor would name that one.
    $processor = (Get-ItemProperty 'HKLM:\SYSTEM\CurrentControlSet\Control\Session Manager\Environment').PROCESSOR_ARCHITECTURE
    $arch = switch ($processor) {
        'AMD64' { 'x86_64' }
        'ARM64' { 'arm64' }
        default { throw "There is no Heavy for Windows on $processor yet." }
    }
    $file = "heavy-windows-$arch.zip"
    $from = if ($env:HEAVY_FROM) { $env:HEAVY_FROM } else { 'https://github.com/asherchok/heavy/releases/latest/download' }
    $dir = Join-Path ([IO.Path]::GetTempPath()) "heavy-$([guid]::NewGuid())"
    New-Item -ItemType Directory $dir | Out-Null
    try {
        Write-Host "Downloading $file"
        # Older PowerShells don't offer the version of TLS that GitHub needs.
        [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
        $web = New-Object Net.WebClient
        $web.DownloadFile("$from/$file", "$dir\$file")
        $web.DownloadFile("$from/SHA256SUMS", "$dir\SHA256SUMS")
        $wanted = Get-Content "$dir\SHA256SUMS" | Where-Object { $_ -match "^[0-9a-f]{64} [ *]$([regex]::Escape($file))$" }
        if (-not $wanted) { throw "SHA256SUMS doesn't list $file, so nothing was installed." }
        if ((Get-FileHash "$dir\$file" -Algorithm SHA256).Hash -ne "$wanted".Substring(0, 64)) {
            throw "$file isn't the file that was published, so nothing was installed. Try again."
        }
        Expand-Archive "$dir\$file" "$dir\files"

        $bin = "$env:USERPROFILE\.local\bin"
        $has = { param($path) "$path".Split(';') | Where-Object { [Environment]::ExpandEnvironmentVariables($_).TrimEnd('\') -eq $bin } }
        if (-not (& $has $env:Path)) { $env:Path = "$env:Path;$bin" } # for this window
        & "$dir\files\heavy.exe" install
        if ($LASTEXITCODE) { throw "heavy install failed (exit code $LASTEXITCODE)." }

        # Straight in the registry: setx would cut a long PATH short, and other ways would fill in its %NAMES%.
        $key = [Microsoft.Win32.Registry]::CurrentUser.CreateSubKey('Environment')
        try {
            $path = [string]$key.GetValue('Path', '', 'DoNotExpandEnvironmentNames')
            if (-not (& $has $path)) {
                $kind = if ($path) { $key.GetValueKind('Path') } else { 'ExpandString' }
                $key.SetValue('Path', ((@($path.TrimEnd(';'), $bin) | Where-Object { $_ }) -join ';'), $kind)
                # Deleting a variable that isn't there tells Windows that they changed, so new terminals get the new PATH.
                [Environment]::SetEnvironmentVariable('HEAVY_PATH', [NullString]::Value, 'User')
                Write-Host "Added $bin to your PATH. Restart open terminals and agents, so they find heavy."
            }
        } finally {
            $key.Close()
        }
    } finally {
        Remove-Item $dir -Recurse -Force -ErrorAction SilentlyContinue
    }
}
