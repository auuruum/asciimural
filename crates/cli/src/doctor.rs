use std::io::{self, Write};
use std::process::ExitCode;

pub(crate) fn run(json: bool) -> ExitCode {
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(_) => {
            eprintln!("asciimural doctor: could not initialize local I/O");
            return ExitCode::FAILURE;
        }
    };
    let report = runtime.block_on(asciimural_daemon::doctor::collect());
    let mut out = io::stdout().lock();
    let written = if json {
        serde_json::to_writer_pretty(&mut out, &report)
            .map_err(io::Error::other)
            .and_then(|()| writeln!(out))
    } else {
        write!(out, "{report}")
    };
    if written.and_then(|()| out.flush()).is_err() {
        eprintln!("asciimural doctor: could not write the report");
        return ExitCode::FAILURE;
    }
    ExitCode::from(u8::from(report.has_errors()))
}
