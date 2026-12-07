#!/usr/bin/env python3
"""Run the §8.8 vectors against recorded facts, without a host or renderer."""

import json
from hashlib import sha256
from pathlib import Path


HERE = Path(__file__).resolve().parent
SCHEMA = "agentlang.navigation/v1"
U32_MAX = (1 << 32) - 1
SOURCE = (HERE / "source.al").read_bytes()


def distinct_keys(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise ValueError(f"duplicate JSON key {key!r}")
        result[key] = value
    return result


def read(name):
    return json.loads((HERE / name).read_text(encoding="utf-8"), object_pairs_hook=distinct_keys)


def canonical(row):
    return json.dumps(row, ensure_ascii=False, sort_keys=True, separators=(",", ":")).encode()


def distinct_rows(rows):
    return [row for _, row in sorted({canonical(row): row for row in rows}.items())]


class Refused(Exception):
    def __init__(self, code, **details):
        self.payload = {"error": {"code": code, "details": details}}


def check_base(context, expected, scope, window=None):
    has_window_scope = window is None or (
        "visual" in context["scopes"] and window in context.get("window_ids", [window])
    )
    if scope not in context["scopes"] or not has_window_scope:
        raise Refused("E_NAVIGATION_DENIED")
    if expected != context["base"]:
        raise Refused("E_NAVIGATION_STALE_BASE", expected=expected, actual=context["base"])


def static_rows(facts, query):
    kind = query["kind"]
    definitions = facts["definitions"]
    if kind == "symbols":
        name = query["name"]
        qualified = "::" in name or "." in name
        return [row for row in definitions
                if query.get("def_kind", row["def"]["kind"]) == row["def"]["kind"]
                and name == (row["def"]["name"] if qualified
                             else row["def"]["name"].split("::")[-1].split(".")[-1])]
    definition = query["def"]
    if kind == "calls" and definition["kind"] == "function":
        key = {"incoming": "callee", "outgoing": "caller"}[query["direction"]]
        return [row for row in facts["calls"] if row[key] == definition]
    if kind == "accesses" and definition["kind"] == "field":
        return [row for row in facts["accesses"]
                if row["field"] == definition and row["role"] == query["mode"]]
    raise Refused("E_BAD_REQUEST")


def snippet(facts, definition, offset, limit):
    for row in facts["definitions"]:
        if row["def"] != definition:
            continue
        start, end = row["span"]
        if end - start > U32_MAX:
            raise Refused("E_BAD_REQUEST", reason="result_limit")
        left = min(start + offset, end)
        if left < end and SOURCE[left] & 0xC0 == 0x80:
            raise Refused("E_BAD_REQUEST", reason="snippet_offset")
        right = min(left + limit, end)
        while right < end and SOURCE[right] & 0xC0 == 0x80:
            right -= 1
        return {"status": "ok", "span": [left, right], "text": SOURCE[left:right].decode(),
                "next_offset": right - start if right < end else None}
    return {"status": "no_match", "span": None, "text": "", "next_offset": None}


def visual_rows(context, base, query):
    window = context["windows"].get(query["frame"]["window"])
    if window is None:
        return "frame_missed", []
    if not window["semantic"]:
        return "unsupported_renderer", []
    frame = next((frame for frame in window["frames"]
                  if frame["present"] == query["frame"]["present"] and frame["base"] == base), None)
    if frame is None:
        return "frame_missed", []

    point = query.get("at")
    if point is not None and (point["x"] >= frame["width"] or point["y"] >= frame["height"]):
        return "no_match", []
    samples = [context["samples"][sample_id] for sample_id in frame["samples"]]
    samples = [sample for sample in samples if point is None or sample["at"] == point]
    unresolved = any(sample.get("unresolved", False) for sample in samples)
    objects = {}
    for sample in samples:
        for hit in sample["visible"]:
            _, roles = objects.setdefault(canonical(hit["object"]), (hit["object"], set()))
            roles.update(hit["roles"])

    if query["kind"] == "visible_objects":
        rows = [{"object": obj, "roles": sorted(roles)} for obj, roles in objects.values()]
        ambiguous = unresolved or (point is not None and len(rows) > 1)
    else:
        selected = query.get("object")
        role = query["role"]
        rows = []
        for sample in samples:
            for hit in sample["visible"]:
                if selected is None or selected == hit["object"]:
                    unresolved |= role in hit.get("unresolved_roles", [])
                    rows.extend({"object": hit["object"], "owner": owner}
                                for owner in hit["roles"].get(role, []))
        rows = distinct_rows(rows)
        ambiguous = unresolved or (selected is None and len(objects) > 1) or len(rows) > 1
    return ("ambiguous" if ambiguous else "ok" if rows else "no_match"), distinct_rows(rows)


def navigate(facts, context, request):
    required = {"schema", "base", "query"}
    if not required <= request.keys() <= required | {"offset", "limit"} or request["schema"] != SCHEMA:
        raise Refused("E_BAD_REQUEST")
    query = request["query"]
    kind = query["kind"]
    visual = kind in {"visible_objects", "property_owners"}
    base = request["base"]
    window = query["frame"]["window"] if visual else None
    check_base(context, base, "visual" if visual else "static", window)

    offset = request.get("offset", 0)
    minimum, maximum, default = (4, 4096, 4096) if kind == "snippet" else (1, 64, 16)
    limit = request.get("limit", default)
    if (type(offset) is not int or not 0 <= offset <= U32_MAX
            or type(limit) is not int or not minimum <= limit <= maximum):
        raise Refused("E_BAD_REQUEST")
    if kind == "snippet":
        result = {"base": base, **snippet(facts, query["def"], offset, limit)}
    else:
        if visual:
            status, rows = visual_rows(context, base, query)
        else:
            rows = sorted(distinct_rows(static_rows(facts, query)),
                          key=lambda row: (*row["span"], canonical(row)))
            status = "ambiguous" if kind == "symbols" and len(rows) > 1 else "ok" if rows else "no_match"
        end = offset + limit
        page = rows[offset:end]
        result = {"base": base, "status": status, "items": page, "total": len(rows),
                  "next_offset": end if end < len(rows) else None}
        if kind == "property_owners" and status == "ok" and page:
            result["guard"] = {"base": base, "selection": query, **page[0]}
    if len(canonical(result)) > 65536:
        raise Refused("E_BAD_REQUEST", reason="result_limit")
    return result


def check_guard(context, guard):
    selection = guard["selection"]
    check_base(context, guard["base"], "guard", selection["frame"]["window"])
    row = {"object": guard["object"], "owner": guard["owner"]}
    status, rows = visual_rows(context, guard["base"], selection)
    if status != "ok" or rows != [row]:
        raise Refused("E_NAVIGATION_STALE_SELECTION", reason="frame")
    live = next((obj for obj in context["live_objects"]
                 if obj["window"] == selection["frame"]["window"] and obj["object"] == row["object"]), None)
    if live is None:
        raise Refused("E_NAVIGATION_STALE_SELECTION", reason="object")
    if distinct_rows(live["roles"].get(selection["role"], [])) != [row["owner"]]:
        raise Refused("E_NAVIGATION_STALE_SELECTION", reason="owner")
    return {"dispatch": True}


def require_equal(actual, expected, label):
    if actual != expected:
        raise AssertionError(f"{label}\nexpected {json.dumps(expected, ensure_ascii=False)}\n"
                             f"     got {json.dumps(actual, ensure_ascii=False)}")


def check_index_fixtures():
    """Check the independent facts that the navigation index test compares with its output."""
    expected = read("index/expected.json")
    rows = 0
    for program in expected.values():
        source = (HERE / "index" / program["file"]).read_bytes()
        require_equal(sha256(source).hexdigest(), program["source_sha256"], f"{program['file']} digest")
        spans = {row["def"]["name"]: row["span"] for row in program["definitions"]}
        for table, owner in (("definitions", None), ("calls", "caller"), ("accesses", "function")):
            seen = set()
            for row in program[table]:
                start, end = row["span"]
                if not 0 <= start < end <= len(source):
                    raise AssertionError(f"invalid canonical source range in {row}")
                require_equal(source[start:end].decode(), row["source"], f"{program['file']} {table} site")
                if owner is not None:
                    outer = spans[row[owner]["name"]]
                    if not (outer[0] <= start and end <= outer[1]):
                        raise AssertionError(f"site outside {row[owner]['name']}: {row}")
                key = canonical({k: v for k, v in row.items() if k != "source"})
                if key in seen:
                    raise AssertionError(f"duplicate row {row}")
                seen.add(key)
                rows += 1
    renamed = {row["def"]["name"] for row in expected["edited"]["definitions"]}
    if "Enemy.hp" in renamed or "Enemy.health" not in renamed:
        raise AssertionError("the edited program must rename Enemy.hp to Enemy.health")
    return rows


def main():
    facts = read("facts.json")
    vectors = read("vectors.json")
    require_equal(sha256(SOURCE).hexdigest(), facts["source_sha256"], "canonical source digest")
    for table in ("definitions", "calls", "accesses"):
        for row in facts[table]:
            start, end = row["span"]
            if not 0 <= start < end <= len(SOURCE):
                raise AssertionError(f"invalid canonical source range in {row}")
            require_equal(SOURCE[start:end].decode(), row["source"], f"{table} source site")
        facts[table] = [{key: value for key, value in row.items() if key != "source"} for row in facts[table]]

    contexts = facts["contexts"]
    results = {}
    for case in vectors["queries"]:
        context = {**contexts["live"], **contexts[case.get("context", "live")]}
        request = {"schema": SCHEMA, "base": contexts["live"]["base"], **case["request"]}
        expected = case["expect"]
        if "status" in expected:
            expected = {"base": request["base"], **expected}
            if expected.get("guard") is True:
                expected["guard"] = {"base": request["base"], "selection": request["query"],
                                     **expected["items"][0]}
        try:
            actual = navigate(facts, context, request)
        except Refused as error:
            actual = error.payload
        require_equal(actual, expected, case["name"])
        results[case["name"]] = actual

    for case in vectors["guards"]:
        context = {**contexts["live"], **contexts[case.get("context", "live")]}
        guard = {**results[case["from"]]["guard"], **case.get("replace", {})}
        try:
            actual = check_guard(context, guard)
        except Refused as error:
            actual = error.payload
        require_equal(actual, case["expect"], case["name"])

    index_rows = check_index_fixtures()
    print(f"Checked {len(vectors['queries'])} navigation queries, {len(vectors['guards'])} edit guards "
          f"and {index_rows} navigation index facts")


if __name__ == "__main__":
    main()
