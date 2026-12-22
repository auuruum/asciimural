//! Native process-boundary checks, not mocks of console API calls.
#![cfg(windows)]

use asciimural_platform::process::{release_manager_console, without_console};
use std::process::{Command, Stdio};
use windows_sys::Win32::System::Console::GetConsoleProcessList;
use windows_sys::Win32::System::Threading::CREATE_NEW_CONSOLE;

fn attached() -> u32 {
    let mut processes = [0u32; 4];
    // SAFETY: the array has the supplied capacity. Only the count is observed.
    unsafe { GetConsoleProcessList(processes.as_mut_ptr(), 4) }
}

fn probe(mode: &str) -> Command {
    let mut command = Command::new(std::env::current_exe().unwrap());
    command
        .args(["--exact", "console_probe", "--nocapture"])
        .env("ASCIIMURAL_CONSOLE_PROBE", mode)
        .stdin(Stdio::null());
    command
}

#[test]
fn console_probe() {
    let Ok(mode) = std::env::var("ASCIIMURAL_CONSOLE_PROBE") else {
        return;
    };
    match mode.as_str() {
        "hidden" => {
            assert_eq!(attached(), 0, "GUI-launched children must have no console");
            // Native doctor probes still need their redirected output pipe.
            println!("detached probe output");
        }
        "manager" => {
            assert_eq!(attached(), 1);
            release_manager_console();
            assert_eq!(
                attached(),
                0,
                "manager must release its private legacy console"
            );
        }
        "shell-parent" => {
            assert_eq!(attached(), 1);
            let output = probe("shell-child").output().unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            assert_eq!(attached(), 1, "parent terminal must remain attached");
        }
        "shell-child" => {
            assert!(attached() >= 2);
            release_manager_console();
            assert!(attached() >= 2, "must not detach from an existing terminal");
        }
        _ => panic!("unknown probe mode"),
    }
}

#[test]
fn gui_children_have_no_console_and_manager_preserves_shell_attachment() {
    use std::os::windows::process::CommandExt;
    let output = without_console(&mut probe("hidden")).output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        String::from_utf8_lossy(&output.stdout).contains("detached probe output"),
        "detaching the child must preserve redirected stdout"
    );
    // Separate short-lived consoles model a direct legacy launch and a shell.
    // The test runner's own terminal is never detached or modified.
    for mode in ["manager", "shell-parent"] {
        let output = probe(mode)
            .creation_flags(CREATE_NEW_CONSOLE)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}
