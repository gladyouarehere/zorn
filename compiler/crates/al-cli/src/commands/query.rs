//! `agentlang query <target> ...`: static navigation of the running program without transferring
//! it (DESIGN.md §8.8, §8.8.1).

use std::path::PathBuf;

use serde_json::{Value, json};

use super::{Command, connect};
use crate::args::{Args, Spec};
use crate::client::Client;
use crate::navigation_index::{Base, IndexStore, NavIndex, QueryError, Refusal, SCHEMA, precheck};
use crate::navigation_resolver::{self, Resolved};
use crate::navigation_workspace::Workspace;
use crate::output::{Ctx, EXIT_REFUSED, EXIT_USAGE, Failure, Outcome, Success};

const USAGE: &str = "agentlang query <target> (symbols NAME [--def-kind KIND] | calls FUNCTION (--incoming|--outgoing) | \
accesses FIELD (--read|--write) | snippet KIND NAME | context NAME [--def-kind KIND] | --request JSON) \
[--base JSON | --ir-hash HASH] [--offset N] [--limit N] [--workspace PROGRAM] [--index-dir DIR]";

pub const COMMAND: Command = Command {
    name: "query",
    summary: "definitions, callers, field reads/writes and declaration text of the running program, without fetching it",
    spec: Spec {
        usage: USAGE,
        valued: &["--def-kind", "--request", "--base", "--ir-hash", "--offset", "--limit", "--workspace", "--index-dir"],
        flags: &["--incoming", "--outgoing", "--read", "--write"],
        positional: (1, 4),
    },
    run,
};

/// Observations of a base that changed while its index was being rebuilt, before giving up.
const ATTEMPTS: usize = 3;

/// What to ask: a complete request, or one built from the observed base.
enum Ask {
    Request(String),
    Built { query: Value, offset: Option<u64>, limit: Option<u64>, pin: Pin },
    Context { name: String, def_kind: Option<String>, pin: Pin },
}

enum Pin {
    Observed,
    Base(Value),
    IrHash(String),
}

fn usage(message: impl Into<String>) -> Failure { Failure::usage(message, USAGE) }

fn parse_ask(args: &Args) -> Result<Ask, Failure> {
    let flag = |name: &str| args.has(name);
    let pin = || -> Result<Pin, Failure> {
        match (args.get("--base"), args.get("--ir-hash")) {
            (Some(_), Some(_)) => Err(usage("--base and --ir-hash exclude each other")),
            (Some(base), None) => {
                let value = al_ir::parse_json(base.as_bytes())
                    .map_err(|e| bad_request(format!("--base is not a JSON base object: {e}"), json!({})))?;
                Ok(Pin::Base(value))
            }
            (None, Some(hash)) => Ok(Pin::IrHash(hash.to_string())),
            (None, None) => Ok(Pin::Observed),
        }
    };
    let only = |allowed: &[&str]| -> Result<(), Failure> {
        let all = ["--def-kind", "--incoming", "--outgoing", "--read", "--write", "--offset", "--limit"];
        match all.iter().find(|name| flag(name) && !allowed.contains(name)) {
            Some(name) => Err(usage(format!("{name} does not apply to this query"))),
            None => Ok(()),
        }
    };
    let positional = |count: usize| -> Result<(), Failure> {
        if args.pos.len() == count { Ok(()) } else { Err(usage(format!("this query takes {} argument(s) after the target", count - 2))) }
    };
    if let Some(request) = args.get("--request") {
        if args.pos.len() > 1 { return Err(usage("--request replaces the query arguments")); }
        if ["--base", "--ir-hash", "--offset", "--limit"].iter().any(|name| flag(name)) {
            return Err(usage("a --request carries its own base and page: drop --base, --ir-hash, --offset and --limit"));
        }
        only(&[])?;
        return Ok(Ask::Request(request.to_string()));
    }
    let Some(kind) = args.pos.get(1) else { return Err(usage("missing query: symbols, calls, accesses, snippet, context or --request")) };
    let offset = args.u64("--offset")?;
    let limit = args.u64("--limit")?;
    let def = |kind: &str, name: &str| json!({"kind": kind, "name": name});
    let one_of = |a: &str, b: &str| -> Result<bool, Failure> {
        match (flag(a), flag(b)) {
            (true, false) => Ok(true),
            (false, true) => Ok(false),
            _ => Err(usage(format!("give exactly one of {a} and {b}"))),
        }
    };
    let query = match kind.as_str() {
        "symbols" => {
            positional(3)?;
            only(&["--def-kind", "--offset", "--limit"])?;
            let mut query = json!({"kind": "symbols", "name": args.pos[2]});
            if let Some(def_kind) = args.get("--def-kind") { query["def_kind"] = json!(def_kind); }
            query
        }
        "calls" => {
            positional(3)?;
            only(&["--incoming", "--outgoing", "--offset", "--limit"])?;
            let direction = if one_of("--incoming", "--outgoing")? { "incoming" } else { "outgoing" };
            json!({"kind": "calls", "def": def("function", &args.pos[2]), "direction": direction})
        }
        "accesses" => {
            positional(3)?;
            only(&["--read", "--write", "--offset", "--limit"])?;
            let mode = if one_of("--read", "--write")? { "read" } else { "write" };
            json!({"kind": "accesses", "def": def("field", &args.pos[2]), "mode": mode})
        }
        "snippet" => {
            positional(4)?;
            only(&["--offset", "--limit"])?;
            json!({"kind": "snippet", "def": def(&args.pos[2], &args.pos[3])})
        }
        "context" => {
            positional(3)?;
            only(&["--def-kind"])?;
            return Ok(Ask::Context { name: args.pos[2].clone(), def_kind: args.get("--def-kind").map(String::from), pin: pin()? });
        }
        other => return Err(usage(format!("unknown query {other:?}: use symbols, calls, accesses, snippet, context or --request"))),
    };
    Ok(Ask::Built { query, offset, limit, pin: pin()? })
}

fn bad_request(message: impl Into<String>, details: Value) -> Failure {
    Failure::new(EXIT_USAGE, "E_BAD_REQUEST", message, details)
}

fn query_failure(error: QueryError, request: &Value) -> Failure {
    match error {
        QueryError::Refused(Refusal { code, details }) => match code {
            "E_NAVIGATION_STALE_BASE" => Failure::new(EXIT_REFUSED, code,
                "the pinned base is not the published program: query again with the actual base", details),
            "E_BAD_REQUEST" => bad_request("the navigation request is invalid (DESIGN.md §8.8)", details),
            _ => Failure::new(EXIT_REFUSED, code, "the navigation request was refused", details),
        },
        QueryError::NotStatic => Failure::new(EXIT_REFUSED, "E_NAVIGATION_DENIED",
            "no window has opted into frame observations through this view",
            json!({"query": request["query"]["kind"]})),
        QueryError::WrongIndex => Failure::internal("the resolved index belongs to another program"),
    }
}

fn request_with(base: &Value, query: &Value, offset: Option<u64>, limit: Option<u64>) -> Value {
    let mut request = json!({"schema": SCHEMA, "base": base, "query": query});
    if let Some(offset) = offset { request["offset"] = json!(offset); }
    if let Some(limit) = limit { request["limit"] = json!(limit); }
    request
}

fn pinned(pin: &Pin, observed: &Base) -> Value {
    match pin {
        Pin::Observed => json!(observed),
        Pin::Base(value) => value.clone(),
        Pin::IrHash(hash) => {
            let mut base = json!(observed);
            base["ir_hash"] = json!(hash);
            base
        }
    }
}

/// 1-based line and Unicode scalar column of byte offsets in the canonical source.
struct Lines<'a> {
    source: &'a str,
    starts: Vec<usize>,
}

impl<'a> Lines<'a> {
    fn new(source: &'a str) -> Self {
        let starts = std::iter::once(0).chain(source.match_indices('\n').map(|(i, _)| i + 1)).collect();
        Lines { source, starts }
    }

    fn at(&self, offset: u64) -> (usize, usize) {
        let offset = (offset as usize).min(self.source.len());
        let line = self.starts.partition_point(|&start| start <= offset);
        let start = self.starts[line - 1];
        (line, self.source.get(start..offset).map_or(0, |text| text.chars().count()) + 1)
    }

    fn canonical(&self, span: [u64; 2]) -> Value {
        let (line, column) = self.at(span[0]);
        let (end_line, end_column) = self.at(span[1]);
        json!({"span": span, "line": line, "column": column, "end_line": end_line, "end_column": end_column})
    }
}

fn span_of(value: &Value) -> Option<[u64; 2]> {
    Some([value.get(0)?.as_u64()?, value.get(1)?.as_u64()?])
}

/// Everything one answer is computed from.
struct View<'a> {
    index: &'a NavIndex,
    base: &'a Base,
    lines: Lines<'a>,
    workspace: Option<&'a Workspace>,
}

impl View<'_> {
    fn answer(&self, request: &Value) -> Result<Value, Failure> {
        let bytes = serde_json::to_vec(request).expect("request serializes");
        self.index.query(&bytes, self.base).map_err(|e| query_failure(e, request))
    }

    fn matched(&self, reason: String, span: [u64; 2]) -> Value {
        let location = self.workspace.map_or(Value::Null, |w| w.locate(span));
        json!({"reason": reason, "canonical": self.lines.canonical(span), "location": location})
    }

    /// One match per item of `response`; for a snippet, one for the whole declaration.
    fn matches(&self, request: &Value, response: &Value) -> Vec<Value> {
        let query = &request["query"];
        if query["kind"] == "snippet" {
            let fact = self.index.definitions().iter().find(|fact| json!(fact.def) == query["def"]);
            return match (response["status"].as_str(), fact) {
                (Some("ok"), Some(fact)) => vec![self.matched("declaration".into(), fact.span)],
                _ => Vec::new(),
            };
        }
        let items = response["items"].as_array().map(Vec::as_slice).unwrap_or_default();
        items.iter().filter_map(|item| {
            let reason = match query["kind"].as_str()? {
                "symbols" => {
                    let name = query["name"].as_str()?;
                    if name.contains("::") || name.contains('.') { "qualified_name".into() } else { "leaf_name".into() }
                }
                "calls" => format!("{}_call", item["role"].as_str()?),
                "accesses" => format!("{}_{}", item["access"].as_str()?, item["role"].as_str()?),
                _ => return None,
            };
            Some(self.matched(reason, span_of(&item["span"])?))
        }).collect()
    }

    fn page(&self, request: Value) -> Result<Value, Failure> {
        let response = self.answer(&request)?;
        let matches = self.matches(&request, &response);
        Ok(json!({"request": request, "response": response, "matches": matches}))
    }
}

fn run(ctx: &mut Ctx, args: &Args) -> Outcome {
    let ask = parse_ask(args)?;
    let store = match args.get("--index-dir") {
        Some(dir) => PathBuf::from(dir),
        None => navigation_resolver::default_store_dir().ok_or_else(|| usage(
            "no index store: set XDG_CACHE_HOME or HOME to an absolute path, or give --index-dir"))?,
    };
    let store = IndexStore::new(store);
    let (_, mut client) = connect(ctx, args)?;
    let target = navigation_resolver::target_id(&client)?;

    let mut first = None;
    for _ in 0..ATTEMPTS {
        let base = navigation_resolver::observe(&mut client, &target)?;
        first.get_or_insert_with(|| base.clone());
        // Refuse a stale, malformed or visual request before any index is read or built.
        let request = match &ask {
            Ask::Request(text) => {
                precheck(text.as_bytes(), &base).map_err(|e| query_failure(e, &al_ir::parse_json(text.as_bytes()).unwrap_or(Value::Null)))?;
                None
            }
            Ask::Built { query, offset, limit, pin } => {
                let request = request_with(&pinned(pin, &base), query, *offset, *limit);
                precheck(&serde_json::to_vec(&request).expect("request"), &base).map_err(|e| query_failure(e, &request))?;
                Some(request)
            }
            Ask::Context { name, def_kind, pin } => {
                let mut query = json!({"kind": "symbols", "name": name});
                if let Some(kind) = def_kind { query["def_kind"] = json!(kind); }
                let request = request_with(&pinned(pin, &base), &query, None, None);
                precheck(&serde_json::to_vec(&request).expect("request"), &base).map_err(|e| query_failure(e, &request))?;
                Some(request)
            }
        };
        let Some(resolved) = navigation_resolver::resolve(&mut client, &store, &base)? else { continue };
        return answer(args, &ask, request, &base, resolved, &client);
    }
    let actual = navigation_resolver::observe(&mut client, &target)?;
    Err(Failure::new(EXIT_REFUSED, "E_NAVIGATION_STALE_BASE",
        "the running program kept changing while its index was rebuilt; query again",
        json!({"expected": first, "actual": actual})))
}

fn answer(args: &Args, ask: &Ask, request: Option<Value>, base: &Base, resolved: Resolved, client: &Client) -> Outcome {
    let Resolved { index, report, read } = resolved;
    let workspace = args.get("--workspace").map(|program| Workspace::open(program, &base.ir_hash, index.source()));
    let view = View { index: &index, base, lines: Lines::new(index.source()), workspace: workspace.as_ref() };

    let request = match (ask, request) {
        (Ask::Request(text), _) => al_ir::parse_json(text.as_bytes())
            .map_err(|e| bad_request(format!("the navigation request is not JSON: {e}"), json!({})))?,
        (_, Some(request)) => request,
        (_, None) => unreachable!("built requests are kept"),
    };
    let page = view.page(request)?;
    let mut result = json!({
        "request": page["request"], "response": page["response"], "matches": page["matches"],
        "index": navigation_resolver::report_json(&report),
        "workspace": workspace.as_ref().map(Workspace::to_json),
    });
    if matches!(ask, Ask::Context { .. }) {
        result["context"] = context(&view, &page["request"], &page["response"])?;
    }
    let transfers = client.transfers();
    result["transfer"] = json!({
        "requests": transfers,
        "sent_bytes": transfers.iter().map(|t| t.sent_bytes).sum::<u64>(),
        "received_bytes": transfers.iter().map(|t| t.received_bytes).sum::<u64>(),
        "index_bytes_read": read.index_bytes,
        "source_bytes_read": read.source_bytes,
    });
    let human = human(&result);
    Ok(Success::with_human(result, human))
}

/// The first pages around a uniquely matched definition, under the same base.
fn context(view: &View, request: &Value, response: &Value) -> Result<Value, Failure> {
    let items = response["items"].as_array().map(Vec::as_slice).unwrap_or_default();
    if response["status"] != "ok" || items.len() != 1 { return Ok(Value::Null); }
    let def = items[0]["def"].clone();
    let base = &request["base"];
    let page = |query: Value| view.page(request_with(base, &query, None, None));
    let mut pages = serde_json::Map::new();
    pages.insert("snippet".into(), page(json!({"kind": "snippet", "def": def}))?);
    match def["kind"].as_str() {
        Some("function") => {
            pages.insert("callers".into(), page(json!({"kind": "calls", "def": def, "direction": "incoming"}))?);
            pages.insert("callees".into(), page(json!({"kind": "calls", "def": def, "direction": "outgoing"}))?);
        }
        Some("field") => {
            pages.insert("reads".into(), page(json!({"kind": "accesses", "def": def, "mode": "read"}))?);
            pages.insert("writes".into(), page(json!({"kind": "accesses", "def": def, "mode": "write"}))?);
        }
        _ => {}
    }
    Ok(json!({"def": def, "pages": pages}))
}

fn human(result: &Value) -> String {
    let response = &result["response"];
    let mut text = format!("ir_hash: {}\ngeneration: {}\nstatus: {}", response["base"]["ir_hash"].as_str().unwrap_or(""),
        response["base"]["generation"], response["status"].as_str().unwrap_or(""));
    let line = |m: &Value| format!("{}:{}", m["canonical"]["line"], m["canonical"]["column"]);
    if let Some(text_page) = response["text"].as_str() {
        text.push('\n');
        text.push_str(text_page);
    } else if let Some(items) = response["items"].as_array() {
        text.push_str(&format!(" ({} of {})", items.len(), response["total"]));
        for (item, matched) in items.iter().zip(result["matches"].as_array().into_iter().flatten()) {
            let what = item.get("def").or(item.get("caller")).or(item.get("function")).map(|d| d["name"].clone()).unwrap_or_default();
            text.push_str(&format!("\n  {:<8} {} {}", line(matched), what.as_str().unwrap_or(""), matched["reason"].as_str().unwrap_or("")));
        }
    }
    if let Some(next) = response["next_offset"].as_u64() { text.push_str(&format!("\nnext offset: {next}")); }
    text
}
