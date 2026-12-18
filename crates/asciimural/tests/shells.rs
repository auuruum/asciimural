//! Real-shell contracts for the single shipped executable. No desktop required.
use std::process::Command;
use std::time::{Duration, Instant};

#[test]
fn login_invocation_selects_the_daemon_without_opening_the_manager() {
    // Help exercises the shipped parser without starting a wallpaper or touching
    // any profile. Real sign-in/console behavior is a separate native check.
    let output = Command::new(env!("CARGO_BIN_EXE_asciimural"))
        .args(["daemon", "--login", "--help"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let help = String::from_utf8(output.stdout).unwrap();
    let binary = format!("asciimural{}", std::env::consts::EXE_SUFFIX);
    let usage = format!("Usage: {binary} daemon [OPTIONS]");
    assert!(help.lines().any(|line| line == usage), "{help}");
    assert!(help.contains("--config"), "{help}");
    assert!(
        !help.contains("--login"),
        "internal login flag leaked into help"
    );
}

fn exercise(shell: &str, script: &str, args: &[&str], bom: bool) {
    let scratch = tempfile::tempdir().unwrap();
    let dir = scratch.path().join("shell café 日本");
    std::fs::create_dir(&dir).unwrap();
    let exe = dir.join(if cfg!(windows) {
        "mural test.exe"
    } else {
        "mural test"
    });
    std::fs::hard_link(env!("CARGO_BIN_EXE_asciimural"), &exe)
        .or_else(|_| std::fs::copy(env!("CARGO_BIN_EXE_asciimural"), &exe).map(|_| ()))
        .unwrap();
    std::fs::write(dir.join("portable.flag"), "").unwrap();
    std::fs::write(dir.join("broken.asc"), "not a wallpaper").unwrap();
    let file = dir.join(if shell == "cmd.exe" {
        "test.cmd"
    } else if shell == "sh" {
        "test.sh"
    } else {
        "test.ps1"
    });
    // Windows PowerShell 5.1 requires a BOM for UTF-8 script source.
    std::fs::write(
        &file,
        format!("{}{script}", if bom { "\u{feff}" } else { "" }),
    )
    .unwrap();
    let log = std::fs::File::create(dir.join("shell.log")).unwrap();
    let mut child = Command::new(shell)
        .args(args)
        .arg(&file)
        .current_dir(&dir)
        .env("MURAL_EXE", &exe)
        .env("PROJECT", "waves café 日本")
        // macOS has Metal hardware, not a software compute adapter.
        .env(
            "CHECK_ADAPTER",
            if cfg!(target_os = "macos") {
                "any"
            } else {
                "software"
            },
        )
        .env("ASCIIMURAL_RUNTIME_DIR", dir.join("ipc"))
        .stdout(log.try_clone().unwrap())
        .stderr(log)
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(180);
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if Instant::now() >= deadline {
            child.kill().unwrap();
            child.wait().unwrap();
            panic!("{shell} did not complete synchronously within 180 seconds");
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    assert!(
        status.success(),
        "{shell}: {}",
        std::fs::read_to_string(dir.join("shell.log")).unwrap()
    );
    let report: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.join("report.json")).unwrap()).unwrap();
    assert_eq!(report["check"], 1);
    assert!(
        matches!(report["verdict"].as_str(), Some("ok" | "over budget")),
        "{report}"
    );
    assert_eq!(report["kind"], "shader");
    assert_eq!(report["name"], "waves café 日本");
    assert!(report["cost"].is_object(), "{report}");
    let frames = report["frames"].as_array().unwrap();
    assert_eq!(frames.len(), 5);
    for frame in frames {
        let file = dir.join(frame["path"].as_str().unwrap());
        let decoder =
            png::Decoder::new(std::io::BufReader::new(std::fs::File::open(file).unwrap()));
        let reader = decoder.read_info().unwrap();
        assert_eq!((reader.info().width, reader.info().height), (1280, 720));
    }
    let invalid: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.join("invalid.json")).unwrap()).unwrap();
    assert_eq!(invalid["verdict"], "invalid");
    let offline: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.join("offline.json")).unwrap()).unwrap();
    assert_eq!(offline["daemon_running"], false);
    assert!(std::fs::read(dir.join("args.out")).unwrap().is_empty());
    assert!(
        String::from_utf8_lossy(&std::fs::read(dir.join("args.err")).unwrap())
            .contains("unexpected argument")
    );
    assert!(
        String::from_utf8_lossy(&std::fs::read(dir.join("offline.err")).unwrap())
            .contains("daemon not running")
    );
    assert!(std::fs::read(dir.join("check.err")).unwrap().is_empty());
    assert!(
        !dir.join("data").exists(),
        "offline shell commands initialized the profile"
    );
}

#[cfg(unix)]
#[test]
fn posix_shell_waits_and_preserves_streams_and_status() {
    exercise(
        "sh",
        r#"set -eu
"$MURAL_EXE" new "$PROJECT" > new.txt
cd "$PROJECT"
test -f "$PROJECT.asc"
cd ..
"$MURAL_EXE" --version | grep '^asciimural ' > version.txt
code=0
"$MURAL_EXE" check "$PROJECT/$PROJECT.asc" --adapter "$CHECK_ADAPTER" --json --out frames > report.json 2> check.err || code=$?
test "$code" -eq 0 -o "$code" -eq 2
code=0
"$MURAL_EXE" check broken.asc --json > invalid.json 2> invalid.err || code=$?
test "$code" -eq 1
code=0
"$MURAL_EXE" --not-an-option > args.out 2> args.err || code=$?
test "$code" -eq 2
code=0
"$MURAL_EXE" resources --json > offline.json 2> offline.err || code=$?
test "$code" -eq 1
"#,
        &[],
        false,
    );
}

#[test]
fn watch_rechecks_after_a_save_and_exits_on_interrupt() {
    struct Watch(std::process::Child);
    impl Drop for Watch {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        use windows_sys::Win32::System::Threading::CREATE_NEW_CONSOLE;
        // Control events require a shared console. Isolate that console in
        // a driver process, never detach or signal the test runner's console.
        if std::env::var_os("ASCIIMURAL_WATCH_CONSOLE_DRIVER").is_none() {
            let scratch = tempfile::tempdir().unwrap();
            let path = scratch.path().join("driver.log");
            let log = std::fs::File::create(&path).unwrap();
            let mut driver = Watch(
                Command::new(std::env::current_exe().unwrap())
                    .args([
                        "--exact",
                        "watch_rechecks_after_a_save_and_exits_on_interrupt",
                        "--nocapture",
                    ])
                    .env("ASCIIMURAL_WATCH_CONSOLE_DRIVER", "1")
                    .creation_flags(CREATE_NEW_CONSOLE)
                    .stdout(log.try_clone().unwrap())
                    .stderr(log)
                    .spawn()
                    .unwrap(),
            );
            let deadline = Instant::now() + Duration::from_secs(180);
            loop {
                if let Some(status) = driver.0.try_wait().unwrap() {
                    assert!(
                        status.success(),
                        "{}",
                        std::fs::read_to_string(path).unwrap()
                    );
                    return;
                }
                assert!(
                    Instant::now() < deadline,
                    "Windows watch console driver timed out"
                );
                std::thread::sleep(Duration::from_millis(20));
            }
        }
    }
    let scratch = tempfile::tempdir().unwrap();
    let source = std::path::Path::new(env!("CARGO_BIN_EXE_asciimural"));
    let exe = scratch.path().join(source.file_name().unwrap());
    std::fs::hard_link(source, &exe)
        .or_else(|_| std::fs::copy(source, &exe).map(|_| ()))
        .unwrap();
    std::fs::write(scratch.path().join("portable.flag"), "").unwrap();
    let project = "watch café 日本";
    assert!(
        Command::new(&exe)
            .current_dir(scratch.path())
            .env("ASCIIMURAL_RUNTIME_DIR", scratch.path().join("ipc"))
            .args(["new", project])
            .output()
            .unwrap()
            .status
            .success()
    );
    let file = scratch.path().join(project).join(format!("{project}.asc"));
    let original = std::fs::read_to_string(&file).unwrap();
    let report = scratch.path().join("report.json");
    let errors = scratch.path().join("watch.err");
    let mut command = Command::new(&exe);
    command
        .arg("check")
        .arg(&file)
        .args(["--watch", "--json", "--adapter", "any", "--out"])
        .arg(scratch.path().join("frames"))
        .env("ASCIIMURAL_RUNTIME_DIR", scratch.path().join("ipc"))
        .stdout(std::fs::File::create(&report).unwrap())
        .stderr(std::fs::File::create(&errors).unwrap());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(windows_sys::Win32::System::Threading::CREATE_NEW_PROCESS_GROUP);
    }
    let mut watch = Watch(command.spawn().unwrap());
    for count in 1..=3 {
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            let text = std::fs::read_to_string(&report).unwrap();
            let reports: Vec<serde_json::Value> = serde_json::Deserializer::from_str(&text)
                .into_iter()
                .filter_map(Result::ok)
                .collect();
            if reports.len() >= count {
                let checked = &reports[count - 1];
                if count == 2 {
                    assert_eq!(checked["verdict"], "invalid", "{checked}");
                    assert!(checked["errors"][0].as_str().unwrap().contains("unknown"));
                    assert_eq!(checked["frames"], serde_json::json!([]));
                } else {
                    assert!(
                        matches!(checked["verdict"].as_str(), Some("ok" | "over budget")),
                        "{checked}"
                    );
                    assert_eq!(checked["kind"], "shader");
                    assert_eq!(checked["frames"].as_array().unwrap().len(), 5);
                    assert!(checked["cost"].is_object());
                }
                break;
            }
            assert!(watch.0.try_wait().unwrap().is_none());
            assert!(
                Instant::now() < deadline,
                "watch did not report save {count}"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        if count == 1 {
            std::fs::write(&file, original.replace("return draw(", "return unknown(")).unwrap();
        } else if count == 2 {
            std::fs::write(&file, format!("{original}\n// restored save\n")).unwrap();
        }
    }
    #[cfg(unix)]
    assert!(
        Command::new("kill")
            .args(["-INT", &watch.0.id().to_string()])
            .status()
            .unwrap()
            .success()
    );
    #[cfg(windows)]
    // SAFETY: the live child was created as a new process group in this
    // driver's console. CTRL_BREAK targets only that group, not the runner.
    // https://learn.microsoft.com/windows/console/generateconsolectrlevent
    assert_ne!(
        unsafe {
            windows_sys::Win32::System::Console::GenerateConsoleCtrlEvent(
                windows_sys::Win32::System::Console::CTRL_BREAK_EVENT,
                watch.0.id(),
            )
        },
        0
    );
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(status) = watch.0.try_wait().unwrap() {
            assert!(!status.success());
            break;
        }
        assert!(
            Instant::now() < deadline,
            "watch ignored console interruption"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(
        Command::new(&exe)
            .arg("--version")
            .output()
            .unwrap()
            .status
            .success()
    );
    assert!(
        !scratch.path().join("data").exists(),
        "watch initialized the profile"
    );
}

#[cfg(windows)]
#[test]
fn cmd_waits_and_preserves_streams_and_status() {
    exercise(
        "cmd.exe",
        r#"@echo off
chcp 65001 > nul
"%MURAL_EXE%" new "%PROJECT%" > new.txt
if errorlevel 1 exit /b 10
cd "%PROJECT%"
if not exist "%PROJECT%.asc" exit /b 11
cd ..
"%MURAL_EXE%" --version | findstr /b asciimural > version.txt
if errorlevel 1 exit /b 12
"%MURAL_EXE%" check "%PROJECT%/%PROJECT%.asc" --adapter "%CHECK_ADAPTER%" --json --out frames > report.json 2> check.err
if errorlevel 3 exit /b 13
if errorlevel 2 goto valid
if errorlevel 1 exit /b 14
:valid
"%MURAL_EXE%" check broken.asc --json > invalid.json 2> invalid.err
if not errorlevel 1 exit /b 15
if errorlevel 2 exit /b 16
"%MURAL_EXE%" --not-an-option > args.out 2> args.err
if not errorlevel 2 exit /b 17
if errorlevel 3 exit /b 18
"%MURAL_EXE%" resources --json > offline.json 2> offline.err
if not errorlevel 1 exit /b 19
if errorlevel 2 exit /b 20
exit /b 0
"#,
        &["/d", "/c"],
        false,
    );
}

#[cfg(windows)]
fn powershell(shell: &str) {
    exercise(
        shell,
        r#"$ErrorActionPreference = 'Stop'
$utf8 = New-Object System.Text.UTF8Encoding($false)
[Console]::OutputEncoding = $utf8
$OutputEncoding = $utf8
& $env:MURAL_EXE new $env:PROJECT > new.txt
if ($LASTEXITCODE -ne 0) { exit 10 }
Set-Location $env:PROJECT
if (-not (Test-Path "${env:PROJECT}.asc")) { exit 11 }
Set-Location ..
$version = & $env:MURAL_EXE --version | Select-String '^asciimural '
if (-not $version) { exit 12 }
# PowerShell 5.1 transcodes > to UTF-16. Read its redirected JSON through
# the shell and export UTF-8 for the cross-platform contract assertions.
& $env:MURAL_EXE check "${env:PROJECT}/${env:PROJECT}.asc" --adapter $env:CHECK_ADAPTER --json --out frames 2> check.err | Set-Content -Encoding UTF8 ps-report.json
if ($LASTEXITCODE -ne 0 -and $LASTEXITCODE -ne 2) { exit 13 }
$report = Get-Content -Raw ps-report.json | ConvertFrom-Json
[IO.File]::WriteAllText((Join-Path $PWD 'report.json'), ($report | ConvertTo-Json -Depth 20), $utf8)
# Capture native stderr separately without PowerShell 5.1 converting a
# native error record into a terminating error under Stop.
$ErrorActionPreference = 'Continue'
& $env:MURAL_EXE check broken.asc --json 2> invalid.err | Set-Content -Encoding UTF8 ps-invalid.json
if ($LASTEXITCODE -ne 1) { exit 14 }
[IO.File]::WriteAllText((Join-Path $PWD 'invalid.json'), (Get-Content -Raw ps-invalid.json), $utf8)
& $env:MURAL_EXE --not-an-option > args.out 2> args.err
if ($LASTEXITCODE -ne 2) { exit 15 }
& $env:MURAL_EXE resources --json 2> offline.err | Set-Content -Encoding UTF8 ps-offline.json
if ($LASTEXITCODE -ne 1) { exit 16 }
[IO.File]::WriteAllText((Join-Path $PWD 'offline.json'), (Get-Content -Raw ps-offline.json), $utf8)
# Normalize text-only error captures for the shared assertions.
foreach ($name in @('args.out', 'args.err', 'offline.err', 'check.err')) {
  $text = [string](Get-Content -Raw $name)
  [IO.File]::WriteAllText((Join-Path $PWD $name), $text, $utf8)
}
exit 0
"#,
        &[
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-File",
        ],
        true,
    );
}

#[cfg(windows)]
#[test]
fn windows_powershell_waits_and_preserves_streams_and_status() {
    powershell("powershell.exe");
}

#[cfg(windows)]
#[test]
fn powershell_7_waits_and_preserves_streams_and_status_when_installed() {
    if Command::new("pwsh.exe").arg("-Version").output().is_ok() {
        powershell("pwsh.exe");
    } else {
        eprintln!("PowerShell 7 not installed; Windows PowerShell and cmd are required separately");
    }
}
