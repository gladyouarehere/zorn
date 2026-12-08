//! The command of a confined managed build job (`zorn_cli::managed_build::job_main`): runs the
//! worker inside the sandbox and returns its reply and bundle over stdout. Never an agent endpoint.

fn main() -> std::process::ExitCode { zorn_cli::managed_build::job_main() }
