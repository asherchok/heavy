<#
.SYNOPSIS
Builds the Windows app and turns it, with the heavy command, into the download:
  app-windows/package.ps1 -Heavy <heavy.exe> -Out <folder>      makes heavy-app-windows-<x86_64 or arm64>.zip
It builds for the kind of computer it runs on. The zip holds one folder that works wherever it is put.
#>
param([Parameter(Mandatory)][string]$Heavy, [Parameter(Mandatory)][string]$Out)
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true

$here = $PSScriptRoot
$Heavy = (Resolve-Path $Heavy).Path
$version = (Select-String -Path "$here/../Cargo.toml" -Pattern '^version = "(.*)"').Matches[0].Groups[1].Value
$found = & $Heavy --version
if ($found -ne "heavy $version") { throw "$Heavy is '$found', not version $version" }
$isArm = [Runtime.InteropServices.RuntimeInformation]::OSArchitecture -eq 'Arm64'
$runtime, $arch = if ($isArm) { 'win-arm64', 'arm64' } else { 'win-x64', 'x86_64' }

$work = Join-Path ([IO.Path]::GetTempPath()) "heavy-app-$PID"
try {
    $app = Join-Path $work 'Heavy'
    dotnet publish "$here/Heavy.App" -c Release -r $runtime -o $app
    Copy-Item $Heavy "$app/heavy.exe"
    Copy-Item "$here/../LICENSE" "$app/LICENSE.txt"
    # Microsoft's terms go with the parts of its Windows App SDK that are in the folder.
    $packages = if ($env:NUGET_PACKAGES) { $env:NUGET_PACKAGES } else { Join-Path $HOME '.nuget/packages' }
    $sdk = Get-ChildItem (Join-Path $packages 'microsoft.windowsappsdk.winui') | Sort-Object { [version]$_.Name } | Select-Object -Last 1
    New-Item -ItemType Directory "$app/Licenses" | Out-Null
    Copy-Item "$($sdk.FullName)/license.txt" "$app/Licenses/Windows App SDK.txt"
    Copy-Item "$($sdk.FullName)/NOTICE.txt" "$app/Licenses/Windows App SDK notices.txt"

    # SIGNING GOES HERE, before the files are zipped: sign heavy-app.exe, heavy-app.dll, Heavy.Core.dll and heavy.exe
    # with signtool and a time stamp. Microsoft's own files are already signed. Until then, Windows warns about the app.

    New-Item -ItemType Directory -Force $Out | Out-Null
    $zip = Join-Path (Resolve-Path $Out).Path "heavy-app-windows-$arch.zip"
    Remove-Item $zip -ErrorAction Ignore
    [IO.Compression.ZipFile]::CreateFromDirectory($app, $zip, 'SmallestSize', $true)
    $size = (Get-ChildItem $app -Recurse -File | Measure-Object Length -Sum)
    '{0}: {1:N1} MB, {2} files and {3:N1} MB unpacked' -f $zip, ((Get-Item $zip).Length / 1MB), $size.Count, ($size.Sum / 1MB)
}
finally {
    Remove-Item $work -Recurse -Force -ErrorAction Ignore
}
