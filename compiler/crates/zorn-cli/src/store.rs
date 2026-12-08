//! The CLI side of the durable store (DESIGN.md §7.8, §8.3): the `--store [DIR]` option of
//! `zorn run`, the default store directory, and cell-name validation.

use std::ffi::OsString;
use std::path::{Component, Path, PathBuf};

use serde_json::json;

use crate::args::Args;
use crate::output::{EXIT_TARGET, Failure};

/// Whether a separate argument after an optional-valued option (`--store`) is its value: it does
/// not start with `-`, is not an existing regular file, and is not a bundle directory (one that
/// contains `manifest.json`). Anything else is left for the positional arguments.
pub fn optional_value_candidate(arg: &str) -> bool {
    if arg.is_empty() || arg.starts_with('-') { return false; }
    let p = Path::new(arg);
    !(p.is_file() || (p.is_dir() && p.join("manifest.json").is_file()))
}

/// The usage message when an optional-valued option took the argument the command needed.
pub fn took_positional_message(name: &str, value: &str) -> String {
    format!("missing argument: {name} took {value:?} as its directory; write {name}=DIR to give a directory, \
or put the target first ({name} alone then means the default directory)")
}

/// A cell name as the language spells it: `[A-Za-z_][A-Za-z0-9_]*`. Only a valid name is ever
/// joined into a path.
pub fn valid_cell_name(name: &str) -> bool {
    let mut bytes = name.bytes();
    matches!(bytes.next(), Some(b) if b.is_ascii_alphabetic() || b == b'_')
        && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

/// `$XDG_STATE_HOME/zorn/cells/<cell>` (only when set, non-empty and absolute), else
/// `$HOME/.local/state/zorn/cells/<cell>`; `None` without a usable base or for an invalid name.
pub fn default_dir_from(xdg_state_home: Option<OsString>, home: Option<OsString>, cell: &str) -> Option<PathBuf> {
    if !valid_cell_name(cell) { return None; }
    let xdg = xdg_state_home.map(PathBuf::from).filter(|p| !p.as_os_str().is_empty() && p.is_absolute());
    let base = match xdg {
        Some(x) => x,
        None => home.map(PathBuf::from).filter(|p| !p.as_os_str().is_empty())?.join(".local").join("state"),
    };
    Some(base.join("zorn").join("cells").join(cell))
}

/// The default store directory of a cell, from this process's environment.
pub fn default_dir(cell: &str) -> Option<PathBuf> {
    default_dir_from(std::env::var_os("XDG_STATE_HOME"), std::env::var_os("HOME"), cell)
}

/// `path` made absolute against `cwd`, with `.` components dropped (`..` is kept: it is not
/// resolved lexically, since a symlink may precede it).
pub fn absolute(path: &Path, cwd: &Path) -> PathBuf {
    let joined = if path.is_absolute() { path.to_path_buf() } else { cwd.join(path) };
    joined.components().filter(|c| !matches!(c, Component::CurDir)).collect()
}

/// The store options of `zorn run`.
pub struct StoreOpts {
    /// `--store DIR` / `--store=DIR`, made absolute; `None` for a bare `--store`.
    pub dir: Option<PathBuf>,
}

/// Validates the store options: `--restore` and `--checkpoint-every` need `--store`, and
/// `--checkpoint-every` takes a non-negative integer. `None` without `--store`.
pub fn options(args: &Args) -> Result<Option<StoreOpts>, Failure> {
    args.u64("--checkpoint-every")?;
    let Some(value) = args.get("--store") else {
        for flag in ["--restore", "--checkpoint-every"] {
            if args.has(flag) { return Err(Failure::usage(format!("{flag} needs --store"), args.usage)); }
        }
        return Ok(None);
    };
    if value.is_empty() { return Ok(Some(StoreOpts { dir: None })); }
    let cwd = std::env::current_dir().map_err(|e| Failure::io(".", "read the working directory", &e))?;
    Ok(Some(StoreOpts { dir: Some(absolute(Path::new(value), &cwd)) }))
}

/// Whether the positional of `run --store` names a stored cell rather than a file: it does not
/// exist and is not an explicitly named source, binary or bundle.
pub fn is_cell_name_target(target: &str) -> bool {
    !crate::pipeline::is_project(target) && !Path::new(target).exists() && ![".zorn", ".so", ".zornbundle"].iter().any(|ext| target.ends_with(ext))
}

/// The store directory of `run <cell-name> --store [DIR]`: it must hold a journal. Whether that
/// journal's head is the named cell is for the host to check under the store lock (`--expect-cell`).
pub fn stored_cell_dir(name: &str, opts: &StoreOpts, usage: &str) -> Result<PathBuf, Failure> {
    if !valid_cell_name(name) {
        return Err(Failure::usage(format!("{name:?} is neither an existing file nor a valid cell name ([A-Za-z_][A-Za-z0-9_]*)"), usage));
    }
    let dir = match &opts.dir {
        Some(dir) => dir.clone(),
        None => default_dir(name).ok_or_else(|| Failure::usage(
            "cannot compute the default store directory: neither $XDG_STATE_HOME (absolute) nor $HOME is set; give --store DIR", usage))?,
    };
    if !dir.join("journal.ndjson").is_file() {
        return Err(Failure::new(EXIT_TARGET, "E_TARGET_NOT_FOUND",
            format!("no stored cell {name:?}: {} has no journal.ndjson", dir.display()),
            json!({"target": name, "store_dir": dir})));
    }
    Ok(dir)
}

/// The single host argument naming the store: `--store=<dir>`, or a bare `--store` when the
/// directory is unknown (the host then computes the default from the cell it loads).
pub fn host_arg(dir: Option<&Path>) -> String {
    match dir {
        Some(d) => format!("--store={}", d.display()),
        None => "--store".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::args::Spec;

    fn os(s: &str) -> Option<OsString> { Some(OsString::from(s)) }

    #[test]
    fn default_dir_prefers_absolute_xdg_state_home() {
        assert_eq!(default_dir_from(os("/x/state"), os("/home/u"), "counter"), Some(PathBuf::from("/x/state/zorn/cells/counter")));
        // Unset, empty or relative XDG_STATE_HOME falls back to $HOME/.local/state.
        let home = Some(PathBuf::from("/home/u/.local/state/zorn/cells/counter"));
        assert_eq!(default_dir_from(None, os("/home/u"), "counter"), home);
        assert_eq!(default_dir_from(os(""), os("/home/u"), "counter"), home);
        assert_eq!(default_dir_from(os("rel/state"), os("/home/u"), "counter"), home);
        assert_eq!(default_dir_from(None, None, "counter"), None);
        assert_eq!(default_dir_from(None, os(""), "counter"), None);
        assert_eq!(default_dir_from(os("/x"), None, "../evil"), None);
    }

    #[test]
    fn cell_names_are_identifiers() {
        for good in ["counter", "_x", "A9_b", "x"] { assert!(valid_cell_name(good), "{good}"); }
        for bad in ["", "9x", "../x", "a-b", "a/b", "a.b", ".", "..", "ünï", "a b"] { assert!(!valid_cell_name(bad), "{bad}"); }
    }

    #[test]
    fn absolute_paths() {
        let cwd = Path::new("/work/here");
        assert_eq!(absolute(Path::new("rel/dir"), cwd), PathBuf::from("/work/here/rel/dir"));
        assert_eq!(absolute(Path::new("./rel/./dir"), cwd), PathBuf::from("/work/here/rel/dir"));
        assert_eq!(absolute(Path::new("/abs/dir"), cwd), PathBuf::from("/abs/dir"));
        assert_eq!(absolute(Path::new("../up"), cwd), PathBuf::from("/work/here/../up"));
    }

    const SPEC: Spec = Spec { usage: "u", valued: &["--store?", "--n"], flags: &["--restore"], positional: (1, 1) };

    fn parse(argv: &[&str]) -> Result<Args, Failure> {
        SPEC.parse(&argv.iter().map(|s| s.to_string()).collect::<Vec<_>>())
    }

    #[test]
    fn optional_value_parsing() {
        let tmp = std::env::temp_dir().join(format!("zorn-store-unit-{}", std::process::id()));
        std::fs::create_dir_all(tmp.join("bundle")).unwrap();
        std::fs::write(tmp.join("bundle/manifest.json"), "{}").unwrap();
        std::fs::write(tmp.join("file.zorn"), "").unwrap();
        let file = tmp.join("file.zorn");
        let bundle = tmp.join("bundle");
        let (file, bundle, plain) = (file.to_str().unwrap(), bundle.to_str().unwrap(), tmp.to_str().unwrap());

        // Bare, at the end or before another option.
        let a = parse(&["t", "--store"]).unwrap();
        assert_eq!((a.get("--store"), a.pos.as_slice()), (Some(""), &["t".to_string()][..]));
        let a = parse(&["t", "--store", "--restore"]).unwrap();
        assert_eq!(a.get("--store"), Some(""));
        assert!(a.has("--restore"));
        // Inline always takes the value, even an existing file.
        let a = parse(&["--store=d", "t"]).unwrap();
        assert_eq!(a.get("--store"), Some("d"));
        assert_eq!(parse(&["t", &format!("--store={file}")]).unwrap().get("--store"), Some(file));
        assert!(parse(&["t", "--store="]).is_err());
        // A separate argument: a nonexistent path or a plain directory is the value.
        let a = parse(&["t", "--store", "some/dir"]).unwrap();
        assert_eq!(a.get("--store"), Some("some/dir"));
        assert_eq!(a.ordered, vec![("--store".to_string(), Some("some/dir".to_string()))]);
        assert_eq!(parse(&["t", "--store", plain]).unwrap().get("--store"), Some(plain));
        // An existing regular file or a bundle directory stays positional.
        let a = parse(&["--store", file]).unwrap();
        assert_eq!((a.get("--store"), a.pos[0].as_str()), (Some(""), file));
        let a = parse(&["--store", bundle]).unwrap();
        assert_eq!((a.get("--store"), a.pos[0].as_str()), (Some(""), bundle));
        // Swallowing the only positional names the cause.
        let f = parse(&["--store", "mycell"]).err().unwrap();
        assert_eq!(f.code, "E_USAGE");
        assert!(f.message.contains("--store took \"mycell\" as its directory") && f.message.contains("--store=DIR"), "{}", f.message);
        // Ordinary valued options are unchanged.
        assert_eq!(parse(&["t", "--n", "-5"]).unwrap().get("--n"), Some("-5"));
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn restore_and_checkpoint_every_need_store() {
        const RUN: Spec = Spec { usage: "u", valued: &["--store?", "--checkpoint-every"], flags: &["--restore"], positional: (1, 1) };
        let p = |argv: &[&str]| RUN.parse(&argv.iter().map(|s| s.to_string()).collect::<Vec<_>>()).unwrap();
        assert!(options(&p(&["t"])).unwrap().is_none());
        assert_eq!(options(&p(&["t", "--restore"])).err().unwrap().code, "E_USAGE");
        assert_eq!(options(&p(&["t", "--checkpoint-every", "5"])).err().unwrap().code, "E_USAGE");
        assert_eq!(options(&p(&["t", "--store", "--checkpoint-every", "x"])).err().unwrap().code, "E_USAGE");
        let o = options(&p(&["t", "--store", "--restore", "--checkpoint-every", "5"])).unwrap().unwrap();
        assert!(o.dir.is_none());
        let o = options(&p(&["t", "--store=rel"])).unwrap().unwrap();
        assert_eq!(o.dir.unwrap(), std::env::current_dir().unwrap().join("rel"));
    }

    #[test]
    fn cell_name_targets() {
        assert!(is_cell_name_target("no_such_cell_here"));
        assert!(!is_cell_name_target("missing.zorn"));
        assert!(!is_cell_name_target("missing.so"));
        assert!(!is_cell_name_target("missing.zornbundle"));
        assert!(!is_cell_name_target("/"));
        let opts = StoreOpts { dir: Some(PathBuf::from("/nonexistent-store-dir")) };
        assert_eq!(stored_cell_dir("../x", &opts, "u").err().unwrap().code, "E_USAGE");
        let f = stored_cell_dir("counter", &opts, "u").err().unwrap();
        assert_eq!((f.code.as_str(), f.exit), ("E_TARGET_NOT_FOUND", EXIT_TARGET));
        assert!(f.message.contains("/nonexistent-store-dir"));
        assert_eq!(host_arg(Some(Path::new("/s/d"))), "--store=/s/d");
        assert_eq!(host_arg(None), "--store");
    }
}
