//! `zornd`: the managed single-cell supervisor (DESIGN.md §8.5.1). Prints one ready line on
//! stdout; a startup failure is one `{"ok": false, "error": …}` line on stderr and a non-zero exit.

use std::process::ExitCode;

#[cfg(target_os = "linux")]
fn main() -> ExitCode {
    use zorn_cli::managed_service::{Config, Tools, run};
    let args: Vec<String> = match std::env::args_os().skip(1).map(|a| a.into_string()).collect() {
        Ok(args) => args,
        Err(_) => vec!["\u{fffd}".into()],
    };
    let outcome = Config::parse(&args).and_then(|config| run(config, Tools::locate()?));
    match outcome {
        Ok(()) => ExitCode::SUCCESS,
        Err(f) => {
            eprintln!("{}", serde_json::json!({"ok": false, "error": {"code": f.code, "message": f.message, "details": f.details}}));
            ExitCode::from(f.exit.max(1))
        }
    }
}

#[cfg(not(target_os = "linux"))]
fn main() -> ExitCode {
    eprintln!("{{\"ok\":false,\"error\":{{\"code\":\"E_USAGE\",\"message\":\"zornd requires the qualified Linux profile\",\"details\":{{}}}}}}");
    ExitCode::from(2)
}
