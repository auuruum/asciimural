# Exercises the actual installer, HKCU, shortcuts and profile. Use a throwaway
# Windows account only. Never invoke this from cargo test on a developer PC.
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Setup,
    [Parameter(Mandatory)][string]$Binary,
    [Parameter(Mandatory)][string]$Revision,
    [Parameter(Mandatory)][string]$LegacySetup,
    [Parameter(Mandatory)][string]$FaultSetup,
    [switch]$DisposableAccount
)
$ErrorActionPreference = 'Stop'
if (!$IsWindows -or !$DisposableAccount) { throw 'Requires a disposable Windows account' }

function Assert($Condition, $Message) {
    if (!$Condition) { throw $Message }
}

function Invoke-Package($File, $Options = '', [switch]$Reject, [string]$ExpectLog) {
    $log = Join-Path $temp "$([guid]::NewGuid()).log"
    $arguments = '/VERYSILENT /SUPPRESSMSGBOXES /NORESTART /LOG="{0}" {1}' -f $log, $Options
    $process = Start-Process -FilePath $File -ArgumentList $arguments -PassThru -Wait
    if (($process.ExitCode -ne 0) -ne $Reject.IsPresent) {
        Get-Content -LiteralPath $log -Tail 35
        throw "$File $Options returned $($process.ExitCode)"
    }
    if ($ExpectLog) {
        Assert (Select-String -LiteralPath $log -SimpleMatch $ExpectLog -Quiet) "Did not reach: $ExpectLog"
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

    # Upgrade a genuine #47 installation with its original log and receipts.
    $legacy = 'aa21a85b297b3a69895e44390f54d0affc95923e'
    $exe = "$custom\asciimural.exe"
    $environment.SetValue('Path', $seed, $expand)
    Invoke-Package $LegacySetup ('/DIR="{0}" /TASKS="desktop,path,login"' -f $custom)
    $original = Get-ItemProperty -LiteralPath $receipt
    $oldHash = (Get-FileHash -LiteralPath $exe).Hash
    Assert ($oldHash -ne $expected -and $original.DisplayVersion -ceq $legacy) 'Not the original #47 build'
    Assert ($original.UninstallString -ceq ('"{0}\unins000.exe"' -f $custom)) 'Unexpected #47 uninstaller'
    Assert ($original.desktop -and $original.login -eq 'check' -and $original.path -eq 'check') 'Missing ownership receipts'
    Assert ((UserPath) -ceq "$seed;$custom") 'Legacy PATH not installed'
    $command = '"{0}\asciimural.exe" daemon --login' -f $custom
    Assert ($run.GetValue('asciimural') -ceq $command) 'Legacy login not installed'
    $environment.SetValue('Path', "$seed;$custom;C:\Later", $expand)
    $userFiles = $config, $copy, $source, $desktop, "$portable\asciimural.exe"
    $hashes = Get-FileHash -LiteralPath $userFiles

    function Check-Preserved {
        $current = Get-ItemProperty -LiteralPath $receipt
        foreach ($field in 'UninstallString', 'QuietUninstallString', 'InstallLocation',
                'Inno Setup: App Path', 'Inno Setup: Selected Tasks', 'Inno Setup: Deselected Tasks',
                'path', 'login', 'desktop', 'startmenu') {
            Assert ($current.$field -ceq $original.$field) "Changed receipt: $field"
        }
        foreach ($file in $hashes) {
            Assert ((Get-FileHash -LiteralPath $file.Path).Hash -ceq $file.Hash) "Changed $($file.Path)"
        }
        Assert (!(Test-Path $menu) -and (Test-Path $record)) 'Changed shortcut or PATH ownership'
        Assert ((UserPath) -ceq "$seed;$custom;C:\Later" -and $environment.GetValueKind('Path') -eq $expand) 'Changed PATH'
        Assert ($run.GetValue('asciimural') -ceq $command) 'Changed startup'
    }

    $mutex = [Threading.Mutex]::new($false, 'Local\asciimural.windows.x64.setup')
    try { Invoke-Package $Setup -Reject } finally { $mutex.Dispose() }
    Invoke-Package $Setup ('/DIR="{0}"' -f $default) -Reject
    New-Item -ItemType File -Path "$custom\portable.flag" | Out-Null
    Invoke-Package $Setup -Reject
    Remove-Item -LiteralPath "$custom\portable.flag"
    foreach ($target in $exe, "$custom\unins000.dat", "$custom\LICENSE") {
        $locked = [IO.File]::Open($target, 'Open', 'Read', 'None')
        try { Invoke-Package $Setup -Reject } finally { $locked.Dispose() }
    }
    Invoke-Package $FaultSetup '/FAULT=invalid' -Reject -ExpectLog 'Test: invalid payload'
    Invoke-Package $FaultSetup '/FAULT=cancel' -Reject -ExpectLog 'Test: cancel before replacement'
    Assert ((Get-FileHash -LiteralPath $exe).Hash -ceq $oldHash) 'Preflight changed old executable'
    Check-Preserved
    & $exe --version
    Assert ($LASTEXITCODE -eq 0) 'Preflight prevented subsequent launch'

    # Observe the real session-local stop events without opening a desktop.
    function Stop-Event($Path) {
        $canonical = '\\?\' + (Get-Item -LiteralPath $Path).FullName
        $digest = [Security.Cryptography.SHA256]::HashData([Text.Encoding]::UTF8.GetBytes($canonical))
        $id = [Convert]::ToHexString($digest).ToLowerInvariant()
        [Threading.EventWaitHandle]::new($false, 'ManualReset', "Local\asciimural-stop-$id")
    }
    $owned = Stop-Event $exe
    $other = Stop-Event "$portable\asciimural.exe"
    try {
        Invoke-Package $Setup '/TASKS="startmenu"' -ExpectLog 'Will append to existing uninstall log'
        Assert ($owned.WaitOne(0) -and !$other.WaitOne(0)) 'Incorrect installation stop scope'
    } finally { $owned.Dispose(); $other.Dispose() }
    Check-Installation $custom
    Check-Preserved
    Assert ((Get-ItemProperty $receipt).DisplayVersion -ceq $Revision) 'Stale Apps version'
    Invoke-Package $Setup
    Check-Installation $custom
    Check-Preserved

    # A genuine sharing violation on the next file after EXE replacement.
    # Do not assume the previous EXE survived Inno cancellation.
    Invoke-Package $FaultSetup '/FAULT=after' -Reject -ExpectLog 'Test: locked REVISION after replacing executable'
    Check-Preserved
    Invoke-Package $Setup
    Check-Installation $custom
    Check-Preserved
    Invoke-Package $FaultSetup '/FAULT=verify' -Reject -ExpectLog 'Upgrade incomplete.'
    Check-Preserved
    Remove-Item -LiteralPath $exe, "$custom\REVISION"
    Invoke-Package $Setup
    Check-Installation $custom
    Check-Preserved
    Invoke-Package ($original.UninstallString.Trim('"'))
    Assert (!(Test-Path $receipt) -and !(Test-Path $exe) -and !(Test-Path $desktop)) 'Incomplete upgraded uninstall'
    Assert ((UserPath) -ceq "$seed;C:\Later" -and !(Test-Path $record)) 'Lost PATH edit or leaked ownership'
    Assert ($null -eq $run.GetValue('asciimural')) 'Leaked owned Run command'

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
    Invoke-Package $Setup
    Check-Installation $custom
    Assert ((Get-Content $desktop) -ceq 'replacement' -and !(Test-Path $record)) 'Reclaimed foreign integrations'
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
    Invoke-Package $Setup
    Assert ((UserPath) -ceq "$seed;$custom" -and !(Test-Path $menu)) 'Upgrade reset later choices'
    Invoke-Package "$custom\unins000.exe"
    Assert ($run.GetValue('asciimural') -ceq $existingLogin) 'Claimed matching login command'
    Assert ((UserPath) -ceq $seed) 'Left later owned PATH setup behind'
    $run.DeleteValue('asciimural')

    # Opt in to login only. Never start the live desktop during this test.
    Invoke-Package $Setup ('/DIR="{0}" /TASKS="login"' -f $custom)
    Assert ($run.GetValue('asciimural') -ceq ('"{0}\asciimural.exe" daemon --login' -f $custom)) 'Wrong login command'
    Assert ((UserPath) -ceq $seed -and !(Test-Path $menu)) 'Ignored task deselection'
    # Lost log: Inno must create a new pair and Apps must point to it.
    Remove-Item -LiteralPath "$custom\unins000.dat"
    Invoke-Package $Setup
    Check-Installation $custom
    $replacement = (Get-ItemProperty $receipt).UninstallString.Trim('"')
    Assert ($replacement -ceq "$custom\unins001.exe") 'Apps points to a stale uninstaller'
    New-Item -ItemType Directory -Path "$library\project" | Out-Null
    Copy-Item $source "$library\project\source.asc"
    Copy-Item $source "$portable\source.asc"
    Invoke-Package $replacement '/REMOVEINSTALLEDDATA=1'
    Assert (!(Test-Path $receipt)) 'Replacement uninstaller leaked receipt'
    Assert ($null -eq $run.GetValue('asciimural')) 'Left login enabled'
    Assert (!(Test-Path $config) -and !(Test-Path $copy)) 'Kept managed data after explicit deletion'
    foreach ($file in $source, "$library\project\source.asc", "$portable\portable.flag", "$portable\source.asc") {
        Assert (Test-Path $file) "Removed unrelated file: $file"
    }

    # Uninstall never runs or removes an executable that isn't this build.
    # Without one it runs nothing, keeps data and removes only what the
    # executable's own ownership rules prove is this copy's.
    $changedDir = Join-Path $temp 'Changed 変'
    $changedExe = "$changedDir\asciimural.exe"
    $environment.SetValue('Path', $seed, $expand)
    Invoke-Package $Setup ('/DIR="{0}" /TASKS="startmenu,path,login"' -f $changedDir)
    Check-Installation $changedDir
    $changedLogin = '"{0}" daemon --login' -f $changedExe
    $uninstaller = (Get-ItemProperty $receipt).UninstallString.Trim('"')
    $environment.SetValue('Path', "$seed;$changedDir;C:\Later", $expand)
    function Check-Untouched {
        Assert ((Test-Path $receipt) -and (Test-Path $menu)) 'Removed the uninstall entry or shortcut'
        Assert ($run.GetValue('asciimural') -ceq $changedLogin) 'Changed startup'
        Assert ((UserPath) -ceq "$seed;$changedDir;C:\Later" -and (Test-Path $record)) 'Changed PATH'
    }
    Check-Untouched
    # Still a working build, so running it would signal its stop event.
    $stream = [IO.File]::Open($changedExe, 'Append', 'Write')
    try { $stream.Write([byte[]](0, 1, 2), 0, 3) } finally { $stream.Dispose() }
    $changedHash = (Get-FileHash -LiteralPath $changedExe).Hash
    $signal = Stop-Event $changedExe
    try {
        Invoke-Package $uninstaller -Reject -ExpectLog 'is not the build this uninstaller installed'
        Assert (!$signal.WaitOne(0)) 'Ran a changed executable'
    } finally { $signal.Dispose() }
    Assert ((Get-FileHash -LiteralPath $changedExe).Hash -ceq $changedHash) 'Did not keep a changed executable'
    Check-Untouched
    Remove-Item -LiteralPath $changedExe
    New-Item -ItemType Directory -Path $changedExe | Out-Null
    Invoke-Package $uninstaller -Reject -ExpectLog 'is not the build this uninstaller installed'
    Assert (Test-Path -LiteralPath $changedExe -PathType Container) 'Removed a folder in its place'
    Check-Untouched
    Remove-Item -LiteralPath $changedExe
    New-Item -ItemType Directory -Path "$roaming\config" -Force | Out-Null
    Set-Content -LiteralPath $config -Value 'renderer = "auto"'
    Invoke-Package $uninstaller '/REMOVEINSTALLEDDATA=1' -Reject -ExpectLog 'installed data cannot be removed safely'
    Check-Untouched
    # Settings or the CLI changing the same integration holds uninstall back.
    $held = [Threading.Mutex]::new($true, 'Local\asciimural-cli-path')
    try {
        Invoke-Package $uninstaller -Reject -ExpectLog 'The terminal command is being changed elsewhere'
    } finally { $held.ReleaseMutex(); $held.Dispose() }
    Check-Untouched
    $held = [Threading.Mutex]::new($true, 'Local\asciimural-login-startup')
    try {
        Invoke-Package $uninstaller -Reject -ExpectLog 'Start at login is being changed elsewhere'
    } finally { $held.ReleaseMutex(); $held.Dispose() }
    Assert ((UserPath) -ceq "$seed;C:\Later" -and !(Test-Path $record)) 'Did not remove the owned PATH entry'
    Assert ($environment.GetValueKind('Path') -eq $expand) 'Changed PATH type'
    Assert ($run.GetValue('asciimural') -ceq $changedLogin -and (Test-Path $receipt)) 'Changed startup while busy'
    Invoke-Package $uninstaller -ExpectLog 'asciimural.exe is missing, so uninstall will run nothing'
    Assert (!(Test-Path $receipt) -and !(Test-Path $menu)) 'Left the uninstall entry or owned shortcut'
    Assert ($null -eq $run.GetValue('asciimural')) 'Left the owned login command'
    Assert ((UserPath) -ceq "$seed;C:\Later") 'Changed independent PATH entries'
    Assert (Test-Path $config) 'Removed data without its checks'

    # Ambiguous entries stay: a duplicated PATH entry, and a login command
    # that was there before Setup, even if it names this copy.
    $environment.SetValue('Path', $seed, $expand)
    $run.SetValue('asciimural', $changedLogin)
    Invoke-Package $Setup ('/DIR="{0}" /TASKS="path,login"' -f $changedDir)
    Check-Installation $changedDir
    $uninstaller = (Get-ItemProperty $receipt).UninstallString.Trim('"')
    $doubled = "$seed;$changedDir;$changedDir"
    $environment.SetValue('Path', $doubled, $expand)
    Remove-Item -LiteralPath $changedExe
    Invoke-Package $uninstaller -ExpectLog 'asciimural.exe is missing, so uninstall will run nothing'
    Assert (!(Test-Path $receipt)) 'Left the uninstall entry'
    Assert ((UserPath) -ceq $doubled -and (Test-Path $record)) 'Removed an ambiguous PATH entry'
    Assert ($run.GetValue('asciimural') -ceq $changedLogin) 'Removed a login command Setup did not add'
    $run.DeleteValue('asciimural')
    $environment.SetValue('Path', $seed, $expand)
    Remove-Item -LiteralPath $record
} finally {
    if ($null -eq $before) { $environment.DeleteValue('Path', $false) }
    else { $environment.SetValue('Path', $before, $kind) }
    $environment.Dispose()
    $run.Dispose()
}
