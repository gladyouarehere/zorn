//! Command-line parsing: global options and a small per-command option parser.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::PathBuf;

use crate::output::Failure;

/// The global options and remaining arguments for the selected command.
pub struct Global {
    pub socket_dir: Option<PathBuf>,
    pub command: Option<String>,
    pub rest: Vec<String>,
}

/// Splits off global options before `option_end`, leaving `--` and its operands for the command.
/// Arguments that are not valid UTF-8 are a usage error, except the operands after `--` of `run`:
/// they are the program's arguments, which `run` takes byte for byte from `Ctx::operands`
/// (DESIGN.md §10.6.5); here they appear converted lossily.
pub fn global(argv: Vec<OsString>, option_end: usize) -> Result<Global, Failure> {
    let mut words = argv[..option_end].iter();
    let mut command = None;
    while let Some(a) = words.next() {
        if a == "--socket-dir" { words.next(); } else if !a.to_string_lossy().starts_with('-') { command = Some(a); break; }
    }
    let run = command.is_some_and(|a| a == "run");
    let mut args = Vec::new();
    for (i, a) in argv.into_iter().enumerate() {
        match a.into_string() {
            Ok(s) => args.push(s),
            Err(a) if run && i > option_end => args.push(a.to_string_lossy().into_owned()),
            Err(a) => return Err(Failure::usage(format!("argument is not valid UTF-8: {}", a.to_string_lossy()), "zorn <command> ...")),
        }
    }
    let mut g = Global { socket_dir: None, command: None, rest: Vec::new() };
    let mut args = args.into_iter();
    let mut it = args.by_ref().take(option_end);
    while let Some(a) = it.next() {
        if a == "--json" {
            continue;
        } else if a == "--socket-dir" {
            let dir = it.next().filter(|d| !d.is_empty())
                .ok_or_else(|| Failure::usage("--socket-dir needs a directory", "--socket-dir DIR"))?;
            g.socket_dir = Some(dir.into());
        } else if let Some(dir) = a.strip_prefix("--socket-dir=") {
            if dir.is_empty() { return Err(Failure::usage("--socket-dir needs a directory", "--socket-dir DIR")); }
            g.socket_dir = Some(dir.into());
        } else if g.command.is_none() && !a.starts_with('-') {
            g.command = Some(a);
        } else if g.command.is_none() && (a == "-h" || a == "--help") {
            g.command = Some("help".into());
        } else {
            g.rest.push(a);
        }
    }
    g.rest.extend(args);
    Ok(g)
}

/// One command's options.
pub struct Spec {
    pub usage: &'static str,
    /// Options that take a value. An entry written `"--name?"` takes an optional value: `--name=V`,
    /// or a following argument that `store::optional_value_candidate` accepts; else `""`.
    pub valued: &'static [&'static str],
    /// Options without a value.
    pub flags: &'static [&'static str],
    /// Minimum and maximum number of positional arguments.
    pub positional: (usize, usize),
}

pub struct Args {
    pub usage: &'static str,
    pub pos: Vec<String>,
    pub opts: BTreeMap<String, String>,
    /// Every option in command-line order, for pass-through.
    pub ordered: Vec<(String, Option<String>)>,
}

impl Spec {
    pub fn parse(&self, argv: &[String]) -> Result<Args, Failure> {
        let mut out = Args { usage: self.usage, pos: Vec::new(), opts: BTreeMap::new(), ordered: Vec::new() };
        let mut it = argv.iter().peekable();
        let mut only_positional = false;
        // An optional-valued option that took a separate argument as its value.
        let mut took = None;
        while let Some(a) = it.next() {
            if a == "--" && !only_positional { only_positional = true; continue; }
            // A REPL expression or JSON number may start with a minus.
            let operand = a.strip_prefix('-').is_some_and(|s| s.is_empty()
                || s.starts_with(|c: char| c.is_ascii_digit())
                || (self.valued.contains(&"-f") && !s.starts_with('-') && s != "f" && !s.starts_with("f=")));
            if only_positional || !a.starts_with('-') || operand {
                out.pos.push(a.clone());
                continue;
            }
            let (name, inline) = match a.split_once('=') {
                Some((n, v)) => (n.to_string(), Some(v.to_string())),
                None => (a.clone(), None),
            };
            if self.valued.iter().any(|v| v.strip_suffix('?') == Some(name.as_str())) {
                let value = match inline {
                    Some(v) if v.is_empty() => return Err(Failure::usage(format!("{name}= needs a value; write {name} alone for the default"), self.usage)),
                    Some(v) => Some(v),
                    None => match it.next_if(|next| crate::store::optional_value_candidate(next)) {
                        Some(next) => { took = Some(out.ordered.len()); Some(next.clone()) }
                        None => None,
                    },
                };
                out.opts.insert(name.clone(), value.clone().unwrap_or_default());
                out.ordered.push((name, value));
            } else if self.valued.contains(&name.as_str()) {
                let value = match inline { Some(v) => v, None => it.next_if(|next| next.as_str() != "--").cloned()
                    .ok_or_else(|| Failure::usage(format!("{name} needs a value"), self.usage))? };
                out.opts.insert(name.clone(), value.clone());
                out.ordered.push((name, Some(value)));
            } else if self.flags.contains(&name.as_str()) {
                if inline.is_some() { return Err(Failure::usage(format!("{name} takes no value"), self.usage)); }
                out.opts.insert(name.clone(), String::new());
                out.ordered.push((name, None));
            } else {
                return Err(Failure::usage(format!("unknown option {name}"), self.usage));
            }
        }
        let (min, max) = self.positional;
        if out.pos.len() < min {
            let Some(i) = took else { return Err(Failure::usage("missing argument", self.usage)); };
            let value = out.ordered[i].1.take().expect("separate option value");
            let name = &out.ordered[i].0;
            if name != "--store" || !crate::pipeline::is_project(&value) {
                return Err(Failure::usage(crate::store::took_positional_message(name, &value), self.usage));
            }
            // `run --store missing.zornproj` still names a program. Keep any later --store override.
            if !out.ordered[i + 1..].iter().any(|(key, _)| key == name) {
                out.opts.insert(name.clone(), String::new());
            }
            out.pos.push(value);
        }
        if out.pos.len() > max {
            return Err(Failure::usage(format!("unexpected argument {}", out.pos[max]), self.usage));
        }
        Ok(out)
    }
}

impl Args {
    pub fn has(&self, name: &str) -> bool { self.opts.contains_key(name) }

    pub fn get(&self, name: &str) -> Option<&str> { self.opts.get(name).map(String::as_str) }

    /// An optional unsigned integer option.
    pub fn u64(&self, name: &str) -> Result<Option<u64>, Failure> {
        match self.get(name) {
            None => Ok(None),
            Some(v) => v.parse().map(Some)
                .map_err(|_| Failure::usage(format!("{name} needs a non-negative integer, not {v:?}"), self.usage)),
        }
    }

    /// An optional positional argument parsed as an unsigned integer.
    pub fn pos_u64(&self, index: usize, what: &str) -> Result<Option<u64>, Failure> {
        match self.pos.get(index) {
            None => Ok(None),
            Some(v) => v.parse().map(Some)
                .map_err(|_| Failure::usage(format!("{what} must be a non-negative integer, not {v:?}"), self.usage)),
        }
    }

    /// A comma-separated list option (`--grant a,b`), empty entries dropped.
    pub fn list(&self, name: &str) -> Vec<String> {
        self.get(name).map(|v| v.split(',').map(str::trim).filter(|s| !s.is_empty()).map(String::from).collect())
            .unwrap_or_default()
    }
}
