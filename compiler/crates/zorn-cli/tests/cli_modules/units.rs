use super::*;

const CELL: &str = "unitcounter";
const SOURCE: &str = "unit_counter.zorn";

fn history(t: &Tmp) -> Vec<Value> {
    t.json(&["history", CELL], 0)["result"]["entries"].as_array().unwrap().clone()
}

#[test]
fn live_eval_file_doubles_41_and_exec_returns_typed_values() {
    let t = Tmp::new("units");
    let Some(_) = start(&t, SOURCE, &["--paused", "--grant", "log"]) else { return skip_note() };
    let initial_history = history(&t);
    let count = t.json(&["state", CELL, "--path", "count"], 0);
    assert_eq!(count["result"]["value"], json!(41));

    let expr = t.write("expr.zorn", "state.count * 2\n");
    let reply = t.json(&["eval", CELL, "-f", expr.to_str().unwrap()], 0);
    assert_eq!(reply["result"]["value"], json!(82));
    assert_eq!(reply["result"]["type"], json!("i64"));
    assert_eq!(reply["result"]["type_hash"], count["result"]["type_hash"]);
    assert_eq!(history(&t), initial_history);

    let reply = t.json(&["exec", CELL, "state.step_size = 5;"], 0);
    assert_eq!(reply["result"], json!({}));
    t.json(&["tick", CELL], 0);
    let reply = t.json(&["exec", CELL, "return state.count;", "--returns", "i64"], 0);
    assert_eq!(reply["result"]["value"], json!(46));
    assert_eq!(reply["result"]["type_hash"], count["result"]["type_hash"]);

    t.json(&["stop", CELL], 0);
    t.assert_clean();
}

#[test]
fn live_unit_traps_and_deadlines_exit_4_without_changing_the_cell() {
    let t = Tmp::new("unit-faults");
    let Some(_) = start(&t, SOURCE, &["--paused", "--grant", "log"]) else { return skip_note() };
    let initial_history = history(&t);
    let initial = t.json(&["inspect", CELL, "--brief"], 0);
    let state = || t.json(&["state", CELL], 0)["result"]["value"].clone();
    let initial_state = state();
    for (args, code, trap, phase) in [
        (&["eval", CELL, "checked_count(in state)"][..], "E_EVAL_TRAP", "TRAP_ASSERT", "eval"),
        (&["eval", CELL, "spin(in state)", "--deadline-ms", "30"], "E_EVAL_TIMEOUT", "TRAP_DEADLINE", "eval"),
        (&["exec", CELL, "state.count += 1; assert state.count == 41;"], "E_EXEC_TRAP", "TRAP_ASSERT", "exec"),
        (&["exec", CELL, "state.count += 1; while state.count != 0 { }", "--deadline-ms", "30"], "E_EXEC_TIMEOUT", "TRAP_DEADLINE", "exec"),
        (&["call", CELL, "stall", "--deadline-ms", "30"], "E_EXEC_TIMEOUT", "TRAP_DEADLINE", "exec"),
    ] {
        let reply = t.json(args, 4);
        assert_eq!(error_code(&reply), code, "{reply}");
        let details = &reply["error"]["details"];
        let fault = &details["fault"];
        assert_eq!(fault["trap"], json!(trap), "{reply}");
        assert_eq!(fault["phase"], json!(phase));
        assert!(fault["line"].as_u64().is_some_and(|n| n > 0), "{reply}");
        if phase == "exec" {
            assert_eq!(details["restored"], json!(true));
        }
        assert_eq!(state(), initial_state, "{args:?}");
        assert_eq!(history(&t), initial_history, "{args:?}");
        let after = t.json(&["inspect", CELL, "--brief"], 0);
        for field in ["generation", "status", "tick"] {
            assert_eq!(after["result"][field], initial["result"][field], "{args:?}: {field}");
        }
    }

    t.json(&["stop", CELL], 0);
    t.assert_clean();
}

#[test]
fn live_calls_route_by_signature_and_preserve_exact_integers() {
    let t = Tmp::new("unit-call");
    let Some(_) = start(&t, SOURCE, &["--paused", "--grant", "log"]) else { return skip_note() };
    let initial = history(&t);
    assert_eq!(t.json(&["call", CELL, "read"], 0)["result"]["value"], json!(41));
    assert_eq!(t.json(&["call", CELL, "local", "1"], 0)["result"]["value"], json!(42));
    let ends = t.json(&["call", CELL, "ends", "-9223372036854775808", "18446744073709551615"], 0);
    assert_eq!(ends["result"]["value"], json!({"low": i64::MIN, "high": u64::MAX}));
    assert_eq!(history(&t), initial);

    let add = t.json(&["call", CELL, "unitcounter.add", "5"], 0);
    assert_eq!(add["result"]["value"], json!(46));
    assert_eq!(t.json(&["state", CELL, "--path", "count"], 0)["result"]["value"], json!(46));
    assert_eq!(t.json(&["call", CELL, "logged"], 0)["result"]["value"], json!(46));
    assert_eq!(t.json(&["call", CELL, "quiet"], 0)["result"], json!({}));
    let after = history(&t);
    assert_eq!(&after[..initial.len()], initial.as_slice());
    let execs = &after[initial.len()..];
    assert_eq!(execs.len(), 3, "{after:?}");
    for (row, name) in execs.iter().zip(["unitcounter.add(", "unitcounter.logged(", "unitcounter.quiet("]) {
        assert_eq!(row["kind"], json!("exec"));
        assert_eq!(row["status"], json!("applied"));
        assert!(row["source"].as_str().unwrap().contains(name), "{row}");
    }
    t.json(&["call", CELL, "put", r#"{"some":{"high":18446744073709551615,"l\u006fw":-9}}"#], 0);
    assert_eq!(t.json(&["state", CELL, "--path", "count"], 0)["result"]["value"], -9);
    t.json(&["stop", CELL], 0);
    t.assert_clean();
}

#[test]
fn prepared_eval_reuses_verified_code_for_changing_arguments() {
    let t = Tmp::new("prepared");
    let Some(started) = start(&t, SOURCE, &["--paused", "--grant", "log"]) else { return skip_note() };
    let socket = started["socket"].as_str().unwrap();
    let inspect = t.json(&["inspect", CELL, "--brief"], 0);
    let hash = inspect["result"]["ir_hash"].clone();
    let generation = inspect["result"]["generation"].clone();
    let mut ctx = zorn_cli::output::Ctx::new(false, None);
    let ir = zorn_cli::pipeline::check_file(&mut ctx, fixture(SOURCE).to_str().unwrap()).unwrap();
    let types = vec![("arg0".into(), "u64".into()), ("arg1".into(), "i64".into()), ("arg2".into(), "i64".into())];
    let unit = zorn_check::check_parameterized_eval(&ir,
        "unitcounter.triple(in state, arg0, arg1, arg2)", &types).unwrap();
    let artifact = zorn_codegen_c::build_unit(&ir, &unit, zorn_check::Platform::base(), &t.path("unit"),
        &zorn_codegen_c::BuildOptions::default()).unwrap();
    let mut client = zorn_cli::client::Client::connect(std::path::Path::new(socket)).unwrap();
    use zorn_cli::parameterized_call::{Argument, PreparedCall};
    assert!(PreparedCall::prepare(&mut ctx, &mut client, "add").is_err());
    let api = PreparedCall::prepare(&mut ctx, &mut client, "triple").unwrap();
    assert!(api.run(&mut client, &[Argument::I64(0)], None).is_err());
    std::thread::scope(|scope| {
        for i in 0..8u64 {
            let api = &api;
            scope.spawn(move || {
                let mut client = zorn_cli::client::Client::connect(std::path::Path::new(socket)).unwrap();
                let (reply, _) = api.run(&mut client,
                    &[Argument::U64(i), Argument::I64(-(i as i64)), Argument::I64(i64::MAX)], None).unwrap();
                assert_eq!(reply["value"], json!({"count": 41, "a": i, "b": -(i as i64), "c": i64::MAX}));
            });
        }
    });
    api.release(&mut client).unwrap();

    let request = |method, params| serde_json::from_str::<Value>(&wire(socket, method, params)).unwrap();
    let prepared = request("eval_prepare", json!({"so_path": artifact.so_path, "base_ir_hash": hash, "base_generation": generation}));
    let id = prepared["result"]["unit_id"].as_str().expect("prepared unit");
    let run = |values: Value, gen_value: Value| request("eval_run", json!({
        "unit_id": id, "base_ir_hash": hash, "base_generation": gen_value, "args": values
    }));
    for i in 0..24i64 {
        let values = json!([i as u64, -i, i64::MAX - i]);
        let reply = run(values.clone(), generation.clone());
        let ordinary = t.json(&["call", CELL, "triple", &i.to_string(), &(-i).to_string(),
            &(i64::MAX - i).to_string()], 0);
        assert_eq!(reply["result"], ordinary["result"], "{reply}");
        assert_eq!(reply["result"]["value"], json!({"count": 41, "a": i, "b": -i, "c": i64::MAX - i}));
    }
    let extremes = run(json!([u64::MAX, i64::MIN, i64::MAX]), generation.clone());
    assert_eq!(extremes["result"]["value"], json!({"count": 41, "a": u64::MAX, "b": i64::MIN, "c": i64::MAX}));
    for args in [json!([1, 2]), json!([-1, 2, 3]), json!([1, 2.0, 3]), json!([1, 2, 9223372036854775808u64]), json!([1, 2, 3, 4])] {
        assert!(run(args, generation.clone()).get("error").is_some());
    }
    let stale = run(json!([1, 2, 3]), json!(generation.as_u64().unwrap() + 1));
    assert_eq!(stale["error"]["code"], "E_UNIT_STALE_BASE");
    let failed = t.json(&["call", CELL, "fail", "0"], 4);
    assert_eq!(error_code(&failed), "E_EVAL_TRAP");
    let timeout = t.json(&["call", CELL, "wait", "0", "--deadline-ms", "30"], 4);
    assert_eq!(error_code(&timeout), "E_EVAL_TIMEOUT");
    assert_eq!(t.json(&["call", CELL, "ends", "-0", "-0"], 0)["result"]["value"],
        json!({"low": 0, "high": 0}));
    t.json(&["call", CELL, "add", "1"], 0);
    assert_eq!(run(json!([1, 2, 3]), generation.clone())["result"]["value"]["count"], 42);
    assert!(request("eval_release", json!({"unit_id": id})).get("result").is_some());
    assert!(run(json!([1, 2, 3]), generation.clone()).get("error").is_some());
    let retained = request("eval_prepare", json!({"so_path": artifact.so_path, "base_ir_hash": hash, "base_generation": generation}));
    let old_id = retained["result"]["unit_id"].as_str().unwrap().to_owned();
    let other = Tmp::new("prepared-other");
    let other_started = start(&other, SOURCE, &["--paused", "--grant", "log"]).unwrap();
    let other_socket = other_started["socket"].as_str().unwrap();
    let foreign: Value = serde_json::from_str(&wire(other_socket, "eval_run", json!({
        "unit_id": old_id, "base_ir_hash": hash, "base_generation": generation, "args": [1, 2, 3]
    }))).unwrap();
    assert!(foreign.get("error").is_some(), "{foreign}");
    let own = request("eval_run", json!({"unit_id": old_id, "base_ir_hash": hash,
        "base_generation": generation, "args": [1, 2, 3]}));
    assert_eq!(own["result"]["value"]["count"], 42);
    other.json(&["stop", CELL], 0);
    other.assert_clean();
    let patch = t.write("change.zorn", &format!("patch unitcounter base #{} {{\n\
        fn unitcounter.read(in s: State) -> i64 {{ return s.count + 1; }}\n}}", hash.as_str().unwrap()));
    t.json(&["patch", CELL, patch.to_str().unwrap()], 0);
    let stale = request("eval_run", json!({"unit_id": old_id, "base_ir_hash": hash,
        "base_generation": generation, "args": [1, 2, 3]}));
    assert_eq!(stale["error"]["code"], "E_UNIT_STALE_BASE");
    t.json(&["stop", CELL], 0);
    t.assert_clean();
    let restarted = start(&t, SOURCE, &["--paused", "--grant", "log"]).unwrap();
    let restarted_socket = restarted["socket"].as_str().unwrap();
    let reply: Value = serde_json::from_str(&wire(restarted_socket, "eval_run", json!({
        "unit_id": old_id, "base_ir_hash": hash, "base_generation": generation, "args": [1, 2, 3]
    }))).unwrap();
    assert!(reply.get("error").is_some());
    t.json(&["stop", CELL], 0);
    t.assert_clean();
}

#[test]
fn prepared_eval_rejects_same_ir_repair_generation() {
    use zorn_cli::parameterized_call::{Argument, PreparedCall};

    let t = Tmp::new("prepared-repair");
    let Some(started) = start(&t, SOURCE, &["--paused", "--grant", "log"]) else { return skip_note() };
    let mut client = zorn_cli::client::Client::connect(std::path::Path::new(started["socket"].as_str().unwrap())).unwrap();
    let before = t.json(&["inspect", CELL], 0)["result"].clone();
    let mut ctx = zorn_cli::output::Ctx::new(false, None);
    let prepared = PreparedCall::prepare(&mut ctx, &mut client, "triple").unwrap();
    let args = [Argument::U64(7), Argument::I64(-8), Argument::I64(9)];
    assert_eq!(prepared.run(&mut client, &args, None).unwrap().0["value"],
        json!({"count": 41, "a": 7, "b": -8, "c": 9}));

    let repair = template("patch unitcounter base #{{ir_hash}} {
        migrate State#{{type_hash:State}} -> State (old) {
            return State { count: 99, ..old };
        }
    }", &before);
    let path = t.write("repair.zorn", &repair);
    t.json(&["patch", CELL, path.to_str().unwrap(), "--probation-ticks", "0"], 0);
    let after = t.json(&["inspect", CELL, "--brief"], 0)["result"].clone();
    assert_eq!(after["ir_hash"], before["ir_hash"]);
    assert_eq!(after["generation"].as_u64().unwrap(), before["generation"].as_u64().unwrap() + 1);
    let error = prepared.run(&mut client, &args, None).unwrap_err();
    assert_eq!(error.code, "E_UNIT_STALE_BASE");
    assert_eq!(error.details["active_generation"], after["generation"]);
    assert_eq!(error.details["request_generation"], before["generation"]);
    prepared.release(&mut client).unwrap();
    let fresh = PreparedCall::prepare(&mut ctx, &mut client, "triple").unwrap();
    assert_eq!(fresh.run(&mut client, &args, None).unwrap().0["value"],
        json!({"count": 99, "a": 7, "b": -8, "c": 9}));
    fresh.release(&mut client).unwrap();
    t.json(&["stop", CELL], 0);
    t.assert_clean();
}

#[test]
fn parameterized_call_releases_after_host_refusal() {
    let t = Tmp::new("prepared-release");
    let (sent, requests) = std::sync::mpsc::channel();
    scripted_units(&t, Box::new(move |method, params| {
        sent.send((method.to_owned(), params.clone())).unwrap();
        match method {
            "eval_prepare" => ok(json!({"unit_id": "test-unit"})),
            "eval_run" => err("E_EVAL_TIMEOUT", json!({"deadline": params["deadline_ms"]})),
            "eval_release" => ok(json!({})),
            _ => None,
        }
    }));
    let reply = t.json(&["call", CELL, "ends", "-9", "18446744073709551615", "--deadline-ms", "17"], 4);
    assert_eq!(error_code(&reply), "E_EVAL_TIMEOUT");
    let (method, prepare) = requests.recv().unwrap();
    assert_eq!(method, "eval_prepare");
    assert_eq!(prepare["base_generation"], 1);
    let (method, run) = requests.recv().unwrap();
    assert_eq!(method, "eval_run");
    assert_eq!(run["args"], json!([-9, u64::MAX]));
    assert_eq!(run["deadline_ms"], 17);
    let (method, release) = requests.recv().unwrap();
    assert_eq!(method, "eval_release");
    assert_eq!(release["unit_id"], "test-unit");
}

// The scripted peer observes requests the CLI may send even on machines without a qualified host.
fn scripted_units(t: &Tmp, unit_handler: Handler) {
    let ir = t.json(&["ir", fixture(SOURCE).to_str().unwrap()], 0)["result"].clone();
    let inspect = json!({"ir_hash": ir["ir_hash"], "generation": 1, "caps": {"granted": ["log"]}});
    let source = json!({"ir_hash": ir["ir_hash"], "text": ir["ir"].to_string()});
    scripted_host(t, CELL, Box::new(move |method, params| match method {
        "inspect" => ok(inspect.clone()),
        "source" => ok(source.clone()),
        _ => unit_handler(method, params),
    }));
}

#[test]
fn unit_deadline_overrides_reach_the_rpc_for_eval_exec_and_call() {
    let t = Tmp::new("unit-ms");
    scripted_units(&t, Box::new(|method, params| match method {
        "eval" => err("E_EVAL_TIMEOUT", json!({"deadline": params["deadline_ms"]})),
        "exec" => err("E_EXEC_TIMEOUT", json!({"deadline": params["deadline_ms"]})),
        _ => None,
    }));
    for (args, code, ms) in [
        (["eval", CELL, "spin(in state)", "--deadline-ms", "17"], "E_EVAL_TIMEOUT", 17),
        (["exec", CELL, "while state.count != 0 { }", "--deadline-ms", "29"], "E_EXEC_TIMEOUT", 29),
        (["call", CELL, "stall", "--deadline-ms", "43"], "E_EXEC_TIMEOUT", 43),
    ] {
        let reply = t.json(&args, 4);
        assert_eq!(error_code(&reply), code);
        assert_eq!(reply["error"]["details"]["deadline"], json!(ms), "{reply}");
    }
}

#[test]
fn invalid_call_arguments_are_rejected_without_dispatch() {
    let t = Tmp::new("unit-refuse");
    let (sent, requests) = std::sync::mpsc::channel();
    scripted_units(&t, Box::new(move |method, _| {
        sent.send(method.to_owned()).unwrap();
        None
    }));
    let rejected = t.json(&["call", CELL, "handle", r#"{"items":[null]}"#], 1);
    assert_eq!(error_code(&rejected), "E_CALL_ARG_UNSUPPORTED");
    assert_eq!(rejected["error"]["details"]["parameter"], json!("handles_"));
    assert_eq!(rejected["error"]["details"]["expected"], json!("HandleArgs"));
    for (low, high, parameter, ty) in [
        ("-9223372036854775809", "0", "low", "i64"),
        ("9223372036854775808", "0", "low", "i64"),
        ("0", "-1", "high", "u64"),
        ("0", "18446744073709551616", "high", "u64"),
    ] {
        let reply = t.json(&["call", CELL, "ends", low, high], 1);
        assert_eq!(error_code(&reply), "E_CALL_ARG");
        assert_eq!(reply["error"]["details"]["parameter"], json!(parameter));
        assert_eq!(reply["error"]["details"]["expected"], json!(ty));
    }
    for arg in [
        r#"{"some":{"low":1,"high":2},"s\u006fme":{"low":3,"high":4}}"#,
        r#"{"some":{"low":1,"l\u006fw":3,"high":2}}"#,
    ] {
        let reply = t.json(&["call", CELL, "put", arg], 1);
        assert_eq!(error_code(&reply), "E_CALL_ARG");
        assert_eq!(reply["error"]["details"]["parameter"], "value");
    }
    assert!(matches!(requests.try_recv(), Err(std::sync::mpsc::TryRecvError::Empty)));
}

// ---- Declaration order of typed values (DESIGN.md §8.3, §8.7) --------------------------------

/// A JSON value whose object members stay in document order; scalars keep their spelling class.
#[derive(Debug, PartialEq)]
enum Ordered {
    Object(Vec<(String, Ordered)>),
    Array(Vec<Ordered>),
    Scalar(String),
}

impl<'de> serde::Deserialize<'de> for Ordered {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> serde::de::Visitor<'de> for V {
            type Value = Ordered;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result { f.write_str("JSON") }
            fn visit_bool<E>(self, v: bool) -> Result<Ordered, E> { Ok(Ordered::Scalar(v.to_string())) }
            fn visit_i64<E>(self, v: i64) -> Result<Ordered, E> { Ok(Ordered::Scalar(v.to_string())) }
            fn visit_u64<E>(self, v: u64) -> Result<Ordered, E> { Ok(Ordered::Scalar(v.to_string())) }
            fn visit_f64<E>(self, v: f64) -> Result<Ordered, E> { Ok(Ordered::Scalar(format!("{v:?}"))) }
            fn visit_str<E>(self, v: &str) -> Result<Ordered, E> { Ok(Ordered::Scalar(format!("{v:?}"))) }
            fn visit_unit<E>(self) -> Result<Ordered, E> { Ok(Ordered::Scalar("null".into())) }
            fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut seq: A) -> Result<Ordered, A::Error> {
                let mut items = Vec::new();
                while let Some(item) = seq.next_element()? { items.push(item); }
                Ok(Ordered::Array(items))
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(self, mut map: A) -> Result<Ordered, A::Error> {
                let mut members = Vec::new();
                while let Some(member) = map.next_entry()? { members.push(member); }
                Ok(Ordered::Object(members))
            }
        }
        d.deserialize_any(V)
    }
}

impl Ordered {
    fn parse(text: &str) -> Ordered { serde_json::from_str(text).unwrap_or_else(|e| panic!("not JSON ({e}): {text}")) }

    fn get(&self, key: &str) -> &Ordered {
        match self {
            Ordered::Object(members) => members.iter().find(|(k, _)| k == key).map(|(_, v)| v)
                .unwrap_or_else(|| panic!("no member {key} in {self:?}")),
            _ => panic!("not an object: {self:?}"),
        }
    }

    fn at(&self, i: usize) -> &Ordered {
        match self { Ordered::Array(items) => &items[i], _ => panic!("not an array: {self:?}") }
    }

    fn keys(&self) -> Vec<&str> {
        match self { Ordered::Object(members) => members.iter().map(|(k, _)| k.as_str()).collect(), _ => panic!("not an object: {self:?}") }
    }

    /// Every object, at any depth, lists its keys in UTF-8 byte order.
    fn sorted_everywhere(&self) -> bool {
        match self {
            Ordered::Object(members) => members.windows(2).all(|w| w[0].0.as_bytes() < w[1].0.as_bytes())
                && members.iter().all(|(_, v)| v.sorted_everywhere()),
            Ordered::Array(items) => items.iter().all(Ordered::sorted_everywhere),
            Ordered::Scalar(_) => true,
        }
    }
}

/// The host's reply line to one request, exactly as it is on the wire.
fn wire(socket: &str, method: &str, params: Value) -> String {
    let stream = std::os::unix::net::UnixStream::connect(socket).unwrap();
    let mut writer = stream.try_clone().unwrap();
    writeln!(writer, "{}", json!({"v": 1, "id": "wire", "method": method, "params": params})).unwrap();
    let mut line = String::new();
    BufReader::new(stream).read_line(&mut line).unwrap();
    line
}

const INNER_KEYS: [&str; 3] = ["zeta", "alpha", "mid"];

fn assert_inner(v: &Ordered) { assert_eq!(v.keys(), INNER_KEYS, "{v:?}"); }

#[test]
fn typed_values_keep_declaration_order_through_cli_output() {
    let t = Tmp::new("ordered");
    let Some(started) = start(&t, "ordered_state.zorn", &["--paused"]) else { return skip_note() };
    let socket = started["socket"].as_str().unwrap();

    // `state`: the CLI's stdout carries the wire value's members in the same order.
    for (args, params) in [
        (&["state", "ordered"][..], json!({})),
        (&["state", "ordered", "--path", "inner"], json!({"path": "inner"})),
        (&["state", "ordered", "--path", "beta", "--offset", "1"], json!({"path": "beta", "offset": 1})),
        (&["state", "ordered", "--depth", "2"], json!({"depth": 2})),
    ] {
        let mut argv = vec!["--json"];
        argv.extend_from_slice(args);
        let run = t.run(&argv);
        let envelope = run.envelope("state");
        assert_eq!(run.code, Some(0), "{envelope}");
        let cli = Ordered::parse(&run.stdout);
        let host = Ordered::parse(&wire(socket, "state", params.clone()));
        assert_eq!(cli.get("result").get("value"), host.get("result").get("value"), "{args:?}");
        // The envelope and the other result members keep their usual (sorted) encoding.
        assert_eq!(cli.keys(), ["command", "diagnostics", "ok", "result"]);
        let mut wire_keys = host.get("result").keys();
        wire_keys.sort_unstable();
        assert_eq!(cli.get("result").keys(), wire_keys, "{args:?}");
        assert_eq!(envelope["result"], serde_json::from_str::<Value>(&wire(socket, "state", params))
            .unwrap()["result"], "{args:?}");
    }
    let run = t.run(&["--json", "state", "ordered"]);
    let value = Ordered::parse(&run.stdout);
    let value = value.get("result").get("value");
    assert_eq!(value.keys(), ["zulu", "inner", "beta", "alpha"]);
    assert_inner(value.get("inner"));
    assert_inner(value.get("beta").at(0));
    assert_inner(value.get("beta").at(1));
    assert_inner(value.get("alpha").get("some"));
    assert_eq!(value.get("zulu"), &Ordered::Scalar("9".into()));

    // Text mode pretty-prints the same members in the same order.
    let run = t.run(&["state", "ordered"]);
    assert_eq!(run.code, Some(0), "{}", run.stderr);
    let (head, body) = run.stdout.split_once('\n').unwrap();
    assert!(head.starts_with("OrderedState #"), "{}", run.stdout);
    assert!(body.contains("\n  \"zulu\": 9,\n  \"inner\": {\n    \"zeta\": 1,"), "{}", run.stdout);
    assert_eq!(&Ordered::parse(body), value);

    // eval, exec and call return struct values in declaration order too.
    for (command, args) in [
        ("eval", &["eval", "ordered", "state.inner"][..]),
        ("exec", &["exec", "ordered", "return state.inner;", "--returns", "Inner"]),
        ("call", &["call", "ordered", "pair"]),
    ] {
        let mut argv = vec!["--json"];
        argv.extend_from_slice(args);
        let run = t.run(&argv);
        let envelope = run.envelope(command);
        assert_eq!(run.code, Some(0), "{envelope}");
        let reply = Ordered::parse(&run.stdout);
        assert_inner(reply.get("result").get("value"));
        assert_eq!(envelope["result"]["value"], json!({"zeta": 1, "alpha": true, "mid": 2}));
        let text = t.run(args);
        assert_eq!(text.code, Some(0), "{}", text.stderr);
        assert_eq!(text.stdout, "{\"zeta\":1,\"alpha\":true,\"mid\":2}\n", "{args:?}");
    }

    // The canonical IR still sorts every object key, and its bytes still hash to the ir_hash.
    let path = fixture("ordered_state.zorn");
    let ir = t.run(&["ir", path.to_str().unwrap()]);
    assert_eq!(ir.code, Some(0), "{}", ir.stderr);
    assert!(Ordered::parse(&ir.stdout).sorted_everywhere(), "canonical IR keys must stay sorted");
    assert_eq!(sha256_hex(ir.stdout.as_bytes()), started["ir_hash"].as_str().unwrap());

    t.json(&["stop", "ordered"], 0);
    t.assert_clean();
}
