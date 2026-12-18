# Exercises the actual installer, HKCU, shortcuts and profile. Use a throwaway
# Windows account only. Never invoke this from cargo test on a developer PC.
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Setup,
    [Parameter(Mandatory)][string]$Binary,
    [Parameter(Mandatory)][string]$Revision,
    [switch]$DisposableAccount
)
$ErrorActionPreference = 'Stop'
if (!$IsWindows -or !$DisposableAccount) { throw 'Requires a disposable Windows account' }

function Assert($Condition, $Message) {
    if (!$Condition) { throw $Message }
}

function Invoke-Package($File, $Options = '', [switch]$Reject) {
    $log = Join-Path $temp "$([guid]::NewGuid()).log"
    $arguments = '/VERYSILENT /SUPPRESSMSGBOXES /NORESTART /LOG="{0}" {1}' -f $log, $Options
    $process = Start-Process -FilePath $File -ArgumentList $arguments -PassThru -Wait
    if (($process.ExitCode -ne 0) -ne $Reject.IsPresent) {
        Get-Content -LiteralPath $log -Tail 35
        throw "$File $Options returned $($process.ExitCode)"
    }
}

function UserPath {
    $environment.GetValue('Path', $null, [Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames)
}

function Check-Installation($Folder) {
    $exe = Join-Path $Folder 'asciimural.exe'
    Assert ((Get-FileHash -LiteralPath $exe).Hash -eq $expected) 'Installer changed the executable'
    Assert (!(Test-Path "$Folder\portable.flag")) 'Installed a portable marker'
    Assert ((Get-Content "$Folder\REVISION") -ceq $Revision) 'Wrong revision'
    foreach ($notice in 'LICENSE', 'Inter-OFL.txt', 'JetBrainsMono-OFL.txt') {
        Assert (Test-Path "$Folder\$notice") "Missing $notice"
    }
    Assert (Test-Path $receipt) 'Missing user uninstall entry'
    & $exe --version
    Assert ($LASTEXITCODE -eq 0) 'Installed executable failed'
}

$temp = (New-Item -ItemType Directory -Path (Join-Path $env:TEMP "test 月 $([guid]::NewGuid())")).FullName
$expected = (Get-FileHash -LiteralPath $Binary).Hash
$default = Join-Path $env:LOCALAPPDATA 'Programs\asciimural'
$custom = Join-Path $temp 'Zoë 日本'
$portable = Join-Path $temp 'Portable'
$roaming = Join-Path ([Environment]::GetFolderPath('ApplicationData')) 'asciimural'
$menu = Join-Path ([Environment]::GetFolderPath('Programs')) 'asciimural.lnk'
$desktop = Join-Path ([Environment]::GetFolderPath('DesktopDirectory')) 'asciimural.lnk'
$receipt = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\asciimural.windows.x64_is1'
$record = 'HKCU:\Software\asciimural\CliPath'
foreach ($name in $default, $menu, $desktop, $receipt, $record, $roaming) {
    Assert (!(Test-Path -LiteralPath $name)) "Test needs a clean account: $name exists"
}
$run = [Microsoft.Win32.Registry]::CurrentUser.CreateSubKey('Software\Microsoft\Windows\CurrentVersion\Run')
$environment = [Microsoft.Win32.Registry]::CurrentUser.CreateSubKey('Environment')
Assert ($null -eq $run.GetValue('asciimural')) 'Login already registered'
$before = UserPath
$kind = if ($null -ne $before) { $environment.GetValueKind('Path') }
$seed = '%USERPROFILE%\Tools;;C:\Other'
$expand = [Microsoft.Win32.RegistryValueKind]::ExpandString
try {
    $environment.SetValue('Path', $seed, $expand)
    New-Item -ItemType Directory -Path $portable | Out-Null
    Copy-Item -LiteralPath $Binary -Destination "$portable\asciimural.exe"
    New-Item -ItemType File -Path "$portable\portable.flag" | Out-Null
    Invoke-Package $Setup ('/DIR="{0}"' -f $portable) -Reject
    Assert (!(Test-Path $receipt) -and (UserPath) -ceq $seed) 'Setup touched portable destination'
    & "$portable\asciimural.exe" installer setup-login --enable
    Assert ($LASTEXITCODE -ne 0) 'Portable executable accepted setup actions'

    Invoke-Package $Setup
    Check-Installation $default
    Assert ((Test-Path $menu) -and !(Test-Path $desktop)) 'Incorrect default shortcuts'
    Assert ($null -eq $run.GetValue('asciimural')) 'Enabled login by default'
    Assert ((UserPath) -ceq "$seed;$default") 'Incorrect default PATH'
    Assert ($environment.GetValueKind('Path') -eq $expand) 'Changed PATH type'

    $uninstall = "$default\unins000.exe"
    New-Item -ItemType File -Path "$default\portable.flag" | Out-Null
    Invoke-Package $uninstall -Reject
    Assert ((UserPath) -ceq "$seed;$default") 'Portable marker did not stop removal'
    Remove-Item -LiteralPath "$default\portable.flag"
    $locked = [IO.File]::Open("$default\asciimural.exe", 'Open', 'Read', 'None')
    try { Invoke-Package $uninstall -Reject } finally { $locked.Dispose() }
    Check-Installation $default
    Assert ((UserPath) -ceq "$seed;$default") 'Lock failure removed PATH'
    $environment.SetValue('Path', "$seed;$default;C:\Later", $expand)
    New-Item -ItemType Directory -Path "$roaming\config" | Out-Null
    $config = "$roaming\config\config.toml"
    Set-Content -LiteralPath $config -Value 'renderer = "auto"'
    $source = Join-Path $temp 'source.asc'
    Copy-Item (Join-Path $PSScriptRoot '..\..\examples\moon.asc') $source
    & "$default\asciimural.exe" import $source
    Assert ($LASTEXITCODE -eq 0) 'Import failed'
    $library = "$roaming\data\wallpapers"
    $copy = "$library\source.asc"
    $extra = "$default\not-installed.txt"
    Set-Content $extra 'keep me'
    Invoke-Package $uninstall
    Assert (!(Test-Path "$default\asciimural.exe") -and !(Test-Path $receipt)) 'Incomplete uninstall'
    Assert (!(Test-Path $menu) -and !(Test-Path $record)) 'Owned integration left behind'
    Assert ((UserPath) -ceq "$seed;C:\Later") 'Lost independent PATH edit'
    foreach ($file in $config, $copy, $source, $extra) {
        Assert (Test-Path $file) "Default removal deleted $file"
    }

    # Existing unowned PATH, Run and Start menu shortcut are not ours.
    $existing = "$seed;$custom"
    $environment.SetValue('Path', $existing, $expand)
    $foreign = '"C:\Another copy\asciimural.exe" daemon --login'
    $run.SetValue('asciimural', $foreign)
    Set-Content -LiteralPath $menu -Value 'user shortcut'
    $options = '/DIR="{0}" /TASKS="startmenu,desktop,path,login"' -f $custom
    Invoke-Package $Setup $options
    Check-Installation $custom
    Assert ((Test-Path $desktop) -and !(Test-Path $record)) 'Wrong custom integrations'
    Assert ((UserPath) -ceq $existing -and $run.GetValue('asciimural') -ceq $foreign) 'Claimed pre-existing values'
    Set-Content -LiteralPath $desktop -Value 'replacement'
    Invoke-Package "$custom\unins000.exe"
    Assert ((Get-Content $menu) -ceq 'user shortcut') 'Replaced existing shortcut'
    Assert ((Get-Content $desktop) -ceq 'replacement') 'Removed edited shortcut'
    Assert ((UserPath) -ceq $existing -and $run.GetValue('asciimural') -ceq $foreign) 'Removed foreign values'
    $run.DeleteValue('asciimural')
    Remove-Item -LiteralPath $menu, $desktop

    # Even an exact matching login command might predate this install.
    $existingLogin = '"{0}\asciimural.exe" daemon --login' -f $custom
    $run.SetValue('asciimural', $existingLogin)
    $environment.SetValue('Path', $seed, $expand)
    Invoke-Package $Setup ('/DIR="{0}" /TASKS="login"' -f $custom)
    & "$custom\asciimural.exe" path add
    Assert ($LASTEXITCODE -eq 0 -and (UserPath) -ceq "$seed;$custom") 'Later PATH setup failed'
    Invoke-Package "$custom\unins000.exe"
    Assert ($run.GetValue('asciimural') -ceq $existingLogin) 'Claimed matching login command'
    Assert ((UserPath) -ceq $seed) 'Left later owned PATH setup behind'
    $run.DeleteValue('asciimural')

    # Opt in to login only. Never start the live desktop during this test.
    Invoke-Package $Setup ('/DIR="{0}" /TASKS="login"' -f $custom)
    Assert ($run.GetValue('asciimural') -ceq ('"{0}\asciimural.exe" daemon --login' -f $custom)) 'Wrong login command'
    Assert ((UserPath) -ceq $seed -and !(Test-Path $menu)) 'Ignored task deselection'
    New-Item -ItemType Directory -Path "$library\project" | Out-Null
    Copy-Item $source "$library\project\source.asc"
    Copy-Item $source "$portable\source.asc"
    Invoke-Package "$custom\unins000.exe" '/REMOVEINSTALLEDDATA=1'
    Assert ($null -eq $run.GetValue('asciimural')) 'Left login enabled'
    Assert (!(Test-Path $config) -and !(Test-Path $copy)) 'Kept managed data after explicit deletion'
    foreach ($file in $source, "$library\project\source.asc", "$portable\portable.flag", "$portable\source.asc") {
        Assert (Test-Path $file) "Removed unrelated file: $file"
    }
} finally {
    if ($null -eq $before) { $environment.DeleteValue('Path', $false) }
    else { $environment.SetValue('Path', $before, $kind) }
    $environment.Dispose()
    $run.Dispose()
}
