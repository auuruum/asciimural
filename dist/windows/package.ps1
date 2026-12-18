# PowerShell 7, cross-platform: builds the portable ZIP from the same locked
# Windows x64 build used for the installer EXE (build-installer.ps1). Unlike
# that script, packaging is plain file I/O, so this validates the binary and
# runs without a real Windows host, letting it be exercised in CI and in
# dist/tests/windows-package.ps1 on any OS with PowerShell 7.
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Binary,
    [Parameter(Mandatory)][ValidatePattern('^[0-9a-f]{40}$')][string]$Revision,
    [Parameter(Mandatory)][string]$OutputDirectory
)
$ErrorActionPreference = 'Stop'

$binaryPath = (Get-Item -LiteralPath $Binary).FullName
$reader = [IO.BinaryReader]::new([IO.File]::OpenRead($binaryPath))
try {
    if ($reader.ReadUInt16() -ne 0x5a4d) { throw 'Expected a Windows executable' }
    $reader.BaseStream.Position = 0x3c
    $reader.BaseStream.Position = $reader.ReadUInt32()
    if ($reader.ReadUInt32() -ne 0x4550 -or $reader.ReadUInt16() -ne 0x8664) {
        throw 'Expected a Windows x64 executable'
    }
} finally {
    $reader.Dispose()
}

$root = Resolve-Path (Join-Path $PSScriptRoot '../..')
$name = "asciimural-windows-x86_64-$Revision"
$output = (New-Item -ItemType Directory -Force -Path $OutputDirectory).FullName
$work = (New-Item -ItemType Directory -Path (Join-Path ([IO.Path]::GetTempPath()) ([guid]::NewGuid()))).FullName
try {
    $packagePath = Join-Path $work $name
    New-Item -ItemType Directory -Path $packagePath | Out-Null
    Copy-Item -LiteralPath $binaryPath -Destination (Join-Path $packagePath 'asciimural.exe')
    [IO.File]::WriteAllText((Join-Path $packagePath 'REVISION'), "$Revision" + [Environment]::NewLine)
    New-Item -ItemType File -Path (Join-Path $packagePath 'portable.flag') | Out-Null
    foreach ($notice in 'LICENSE', 'assets/fonts/Inter-OFL.txt', 'assets/fonts/JetBrainsMono-OFL.txt') {
        Copy-Item -LiteralPath (Join-Path $root $notice) -Destination (Join-Path $packagePath (Split-Path -Leaf $notice))
    }

    $zip = Join-Path $output "$name.zip"
    if (Test-Path -LiteralPath $zip) { Remove-Item -LiteralPath $zip }
    Compress-Archive -Path $packagePath -DestinationPath $zip
    $hash = (Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash.ToLowerInvariant()
    Add-Content -LiteralPath (Join-Path $output 'SHA256SUMS') -Value "$hash  $(Split-Path -Leaf $zip)"
} finally {
    Remove-Item -LiteralPath $work -Recurse -Force
}
