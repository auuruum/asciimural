# PowerShell 7, cross-platform: exercises dist/windows/package.ps1 with a
# crafted minimal PE header fixture. No real Windows host or Inno Setup
# needed, unlike dist/tests/windows-installer.ps1.
$ErrorActionPreference = 'Stop'
$root = Resolve-Path (Join-Path $PSScriptRoot '../..')
$package = Join-Path $root 'dist/windows/package.ps1'
$revision = '0123456789abcdef0123456789abcdef01234567'

function Assert($Condition, $Message) {
    if (!$Condition) { throw $Message }
}

function New-Fixture($Path, [uint16]$Machine) {
    # Minimal MZ/PE header: enough for package.ps1's architecture check.
    $bytes = [byte[]]::new(0x200)
    $bytes[0] = 0x4d; $bytes[1] = 0x5a                      # MZ
    $lfanew = 0x100
    [BitConverter]::GetBytes([uint32]$lfanew).CopyTo($bytes, 0x3c)
    $bytes[$lfanew] = 0x50; $bytes[$lfanew + 1] = 0x45      # PE
    [BitConverter]::GetBytes([uint16]$Machine).CopyTo($bytes, $lfanew + 4)
    [IO.File]::WriteAllBytes($Path, $bytes)
}

$tmp = (New-Item -ItemType Directory -Path (Join-Path ([IO.Path]::GetTempPath()) ([guid]::NewGuid()))).FullName
try {
    $fixture = Join-Path $tmp 'fixture.exe'
    New-Fixture $fixture 0x8664
    $out = Join-Path $tmp 'out'
    & $package $fixture $revision $out

    $zipName = "asciimural-windows-x86_64-$revision.zip"
    $zip = Join-Path $out $zipName
    Assert (Test-Path -LiteralPath $zip) 'Missing ZIP'
    $expectedHash = (Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash.ToLowerInvariant()
    $sums = Get-Content -LiteralPath (Join-Path $out 'SHA256SUMS')
    Assert ($sums -contains "$expectedHash  $zipName") 'Checksum entry missing or wrong'

    Expand-Archive -LiteralPath $zip -DestinationPath (Join-Path $tmp 'extracted')
    $extracted = Join-Path $tmp "extracted/asciimural-windows-x86_64-$revision"
    Assert ((Get-FileHash -LiteralPath (Join-Path $extracted 'asciimural.exe')).Hash -eq (Get-FileHash -LiteralPath $fixture).Hash) 'Executable changed'
    Assert ((Get-Content -LiteralPath (Join-Path $extracted 'REVISION')).Trim() -ceq $revision) 'Wrong revision'
    Assert (Test-Path -LiteralPath (Join-Path $extracted 'portable.flag')) 'Missing portable.flag'
    foreach ($notice in 'LICENSE', 'Inter-OFL.txt', 'JetBrainsMono-OFL.txt') {
        Assert (Test-Path -LiteralPath (Join-Path $extracted $notice)) "Missing $notice"
    }

    $rejected = Join-Path $tmp 'rejected.exe'
    New-Fixture $rejected 0x14c   # x86, not x64: must be refused
    $rejectedOut = Join-Path $tmp 'rejected-out'
    $threw = $false
    try { & $package $rejected $revision $rejectedOut } catch { $threw = $true }
    Assert $threw 'Did not reject a non-x64 executable'
    Assert (!(Test-Path -LiteralPath $rejectedOut)) 'Created output for a rejected executable'
} finally {
    Remove-Item -LiteralPath $tmp -Recurse -Force
}

Write-Host 'dist/windows/package.ps1 tests passed'
