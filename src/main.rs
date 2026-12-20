use std::process::ExitCode;

fn main() -> ExitCode {
    // Exit quietly when stdout is closed early (e.g. `nagare doctor | head`).
    #[cfg(unix)]
    // SAFETY: restoring the default SIGPIPE disposition before any thread starts.
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_DFL);
    }
    nagare::cli::run()
}
