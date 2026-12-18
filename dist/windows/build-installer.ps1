# PowerShell 7 on Windows. Supply the same locked x64 build used for the ZIP.
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Binary,
    [Parameter(Mandatory)][ValidatePattern('^[0-9a-f]{40}$')][string]$Revision,
    [Parameter(Mandatory)][string]$OutputDirectory,
    [switch]$TestFailures
)
$ErrorActionPreference = 'Stop'
if (!$IsWindows) { throw 'Build the installer on Windows with PowerShell 7.' }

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

# Upstream asset digest: https://api.github.com/repos/jrsoftware/issrc/releases/tags/is-7_1_1
$url = 'https://github.com/jrsoftware/issrc/releases/download/is-7_1_1/innosetup-7.1.1-x64.exe'
$sha256 = '8a5a6711c3766a6e5fb74f280ba0e3551e719ce94538d901fdbd1f8f9920b3f0'
$work = (New-Item -ItemType Directory -Path (Join-Path ([IO.Path]::GetTempPath()) ([guid]::NewGuid()))).FullName
try {
    $download = Join-Path $work 'inno.exe'
    Invoke-WebRequest -Uri $url -OutFile $download
    if ((Get-FileHash -LiteralPath $download -Algorithm SHA256).Hash -ne $sha256) {
        throw 'Inno Setup compiler SHA-256 mismatch; refusing to run it'
    }
    # Upstream portable mode: no installed compiler, shortcuts or associations.
    $compiler = Join-Path $work 'compiler'
    $process = Start-Process -FilePath $download -Wait -PassThru -ArgumentList (
        '/PORTABLE=1 /CURRENTUSER /VERYSILENT /SUPPRESSMSGBOXES /NORESTART /DIR="{0}"' -f $compiler)
    if ($process.ExitCode) { throw "Inno Setup extraction failed: $($process.ExitCode)" }

    $output = (New-Item -ItemType Directory -Force -Path $OutputDirectory).FullName
    $hash = (Get-FileHash -LiteralPath $binaryPath -Algorithm SHA256).Hash
    [IO.File]::WriteAllText((Join-Path $work 'REVISION'), "$Revision" + [Environment]::NewLine)
    $options = @(
        '--no-ide-signtools', '--no-signing', '--quiet-progress',
        "--output-dir=$output", "--define=BuildDir=$work", "--define=Binary=$binaryPath",
        "--define=BinaryHash=$hash", "--define=Revision=$Revision"
    )
    # Only for the disposable-account test, never the packaged installer.
    if ($TestFailures) {
        $options += '--define=TestFailures=1', '--output-filename=upgrade-faults'
    }
    & (Join-Path $compiler 'ISCC.exe') @options (Join-Path $PSScriptRoot 'asciimural.iss')
    if ($LASTEXITCODE) { throw "ISCC failed: $LASTEXITCODE" }

    # Record the checksum alongside package.ps1's, for the test-artifact
    # SHA256SUMS described in docs/test-artifacts.md.
    $setupName = if ($TestFailures) { 'upgrade-faults.exe' } else { "asciimural-windows-x86_64-$Revision-setup.exe" }
    $setupHash = (Get-FileHash -LiteralPath (Join-Path $output $setupName) -Algorithm SHA256).Hash.ToLowerInvariant()
    Add-Content -LiteralPath (Join-Path $output 'SHA256SUMS') -Value "$setupHash  $setupName"
} finally {
    Remove-Item -LiteralPath $work -Recurse -Force
}
