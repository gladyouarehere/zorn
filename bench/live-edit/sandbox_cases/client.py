"""Deterministic, model-free controller for plain-language 3D Sandbox requests.

Runs alone in an empty Bubblewrap filesystem namespace. Receives one JSON line
`{"request": {"schema": ..., "frame": ..., "text": ...}, "grant": {...}}` on
stdin, exchanges JSON tool calls with the harness broker on stdout/stdin, and
finishes with `{"outcome": ..., "reason": ..., "retries": N}`.

The controller resolves plain requests (such as "make the car red", "the person
should wear a green shirt", "make all tree trunks purple", "brighter sun",
"the cube should spin faster", or "add a floating spinning cyan cube") to their
owner and scope using ONLY:
- the sandbox's pick entries (`pick`) and entity names/regions in live state;
- the published artifact index (`zorn query`, indexed rows) or live canonical
  source (`source`, baseline row), pinned to the observed `ir_hash`.

Unsupported, missing, wrong-scope, stale-frame and ambiguous requests are
reported cleanly and never edited.
"""

import json
import re
import sys

TRANSIENT = {"E_CELL_BUSY", "E_TRANSPORT"}
STALE = {"E_NAVIGATION_STALE_BASE", "E_PATCH_STALE_BASE", "E_UNIT_STALE_BASE"}

# Natural everyday English colours -> linear RGB floats in [0.0, 1.0].
COLORS = {
    "red": (1.0, 0.0, 0.0),
    "green": (0.0, 0.9, 0.05),
    "blue": (0.05, 0.25, 1.0),
    "cyan": (0.0, 1.0, 1.0),
    "magenta": (1.0, 0.0, 1.0),
    "purple": (0.65, 0.05, 0.95),
    "yellow": (1.0, 0.95, 0.0),
    "orange": (1.0, 0.45, 0.0),
    "pink": (1.0, 0.2, 0.65),
    "teal": (0.0, 0.75, 0.75),
    "gold": (1.0, 0.78, 0.05),
    "white": (0.98, 0.98, 0.98),
}

UNSUPPORTED_WORDS = {
    "rain", "raindrop", "raindrops", "splash", "splashes", "storm", "weather",
    "melody", "music", "song", "sound", "audio", "clap", "tone",
    "camera", "orbit", "toon", "outline", "shader", "moon",
}

PRIMITIVE_SHAPES = {
    "cube": "Box",
    "box": "Box",
    "crate": "Box",
    "block": "Box",
    "prism": "Box",
    "sphere": "Sphere",
    "orb": "Sphere",
}

BRIGHTNESS_UP = {"brighter", "brighten"}
BRIGHTNESS_DOWN = {"dimmer", "darken", "darker"}
BRIGHTNESS_WORDS = BRIGHTNESS_UP | BRIGHTNESS_DOWN | {"brightness"}

SPEED_UP = {"faster", "quicker"}
SPEED_DOWN = {"slower"}
SPEED_WORDS = SPEED_UP | SPEED_DOWN | {"speed"}
SPIN_VERBS = {"spin", "spins", "spinning", "rotate", "rotates", "rotating", "turn", "turns"}
MOVE_VERBS = {"move", "moves", "moving", "drive", "drives", "driving", "walk", "walks", "walking", "go", "goes", "travel"}

MATERIAL_WORDS = {"shirt", "outfit", "coat", "jacket", "tunic", "sweater"}
PLURAL_QUANTIFIERS = {"all", "every"}
INSTANCE_MARKERS = {"only", "just", "this", "single", "instance"}
SHARED_MARKERS = {"shared", "material"}

RECOLOR_STOP = {
    "make", "paint", "turn", "color", "colour", "change", "give", "set",
    "wear", "wearing", "be", "should", "the", "a", "an", "to", "of", "in",
    "into", "with", "on", "for", "please", "could", "would", "like", "have",
} | MATERIAL_WORDS | PLURAL_QUANTIFIERS | INSTANCE_MARKERS | SHARED_MARKERS

SPEED_STOP = {
    "make", "the", "a", "an", "to", "of", "should", "be", "go", "more", "less",
    "please", "double", "half", "increase", "decrease", "only", "this", "that",
    "shared", "material", "producer", "instance",
} | SPEED_WORDS | SPIN_VERBS | MOVE_VERBS

BRIGHTNESS_STOP = {
    "make", "the", "a", "an", "to", "of", "should", "be", "increase", "decrease",
    "lower", "raise", "more", "less", "please", "only", "this", "that", "just",
    "instance", "shared", "material", "all", "every", "light", "lighting",
} | BRIGHTNESS_WORDS


class Outcome(Exception):
    def __init__(self, outcome, reason):
        super().__init__(reason)
        self.outcome, self.reason = outcome, reason


def refuse(reason):
    return Outcome("refused", reason)


def ambiguous(reason):
    return Outcome("ambiguous", reason)


def unsupported(reason):
    return Outcome("unsupported", reason)


def singularize(word):
    if len(word) > 3 and word.endswith("s") and not word.endswith("ss"):
        return word[:-1]
    return word


def tokenize(text):
    cleaned = re.sub(r"'s\b", " ", text.lower())
    return re.findall(r"[a-z0-9_]+", cleaned)


def parse_request(text):
    """Deterministically parse a plain English sandbox request into a structured intent."""
    if not isinstance(text, str) or not text.strip():
        raise unsupported("empty request")
    tokens = tokenize(text)
    if not tokens:
        raise unsupported("empty request")
    tok_set = set(tokens)

    # Reject requests outside the bounded deterministic transform vocabulary.
    if tok_set & UNSUPPORTED_WORDS:
        raise unsupported("unsupported behaviour outside deterministic vocabulary")

    # 1. New entity: "add/create/spawn a floating spinning <color> <shape>"
    if tokens[0] in ("add", "create", "spawn", "place"):
        colors = [t for t in tokens if t in COLORS]
        shapes = [singularize(t) for t in tokens if singularize(t) in PRIMITIVE_SHAPES]
        if len(shapes) != 1 or len(colors) != 1:
            raise unsupported("new entity requires one supported primitive shape and one colour")
        shape = shapes[0]
        return {
            "kind": "add_entity",
            "noun": shape,
            "mesh": PRIMITIVE_SHAPES[shape],
            "color": colors[0],
            "rgb": COLORS[colors[0]],
            "spinning": bool(tok_set & (SPIN_VERBS | {"floating"})),
        }

    # 2. Producer brightness rule: "brighter sun", "make the sun brighter", "increase the sun brightness"
    if tok_set & BRIGHTNESS_WORDS:
        explicit_wrong = None
        if tok_set & INSTANCE_MARKERS:
            explicit_wrong = "instance"
        elif tok_set & SHARED_MARKERS:
            explicit_wrong = "shared_asset"
        dim = bool(tok_set & (BRIGHTNESS_DOWN | {"decrease", "lower", "less"}))
        nouns = [singularize(t) for t in tokens if t not in BRIGHTNESS_STOP and t not in COLORS]
        nouns = ["sun" if t in ("sunlight", "daylight") else t for t in nouns]
        if not nouns:
            nouns = ["sun"]
        return {
            "kind": "brightness",
            "direction": "dimmer" if dim else "brighter",
            "nouns": nouns,
            "explicit_scope": explicit_wrong,
        }

    # 3. Behaviour speed parameter: "the cube should spin faster", "make the car move faster"
    if tok_set & SPEED_WORDS:
        explicit_wrong = None
        if tok_set & SHARED_MARKERS:
            explicit_wrong = "shared_asset"
        elif "producer" in tok_set:
            explicit_wrong = "producer"
        slower = bool(tok_set & (SPEED_DOWN | {"decrease", "half", "less"}))
        if tok_set & SPIN_VERBS:
            motion = "spin"
        elif tok_set & MOVE_VERBS:
            motion = "move"
        else:
            motion = "any"
        nouns = [singularize(t) for t in tokens if t not in SPEED_STOP and t not in COLORS]
        if not nouns:
            raise unsupported("speed request names no entity")
        return {
            "kind": "speed",
            "motion": motion,
            "factor": 0.5 if slower else 2.0,
            "nouns": nouns,
            "explicit_scope": explicit_wrong,
        }

    # 4. Recolor (instance or shared material)
    colors = [t for t in tokens if t in COLORS]
    if len(colors) == 1:
        color = colors[0]
        has_shared = bool(tok_set & SHARED_MARKERS) or bool(tok_set & PLURAL_QUANTIFIERS) or bool(tok_set & MATERIAL_WORDS)
        has_instance = bool(tok_set & INSTANCE_MARKERS)
        if has_shared and not (has_instance and "instance" in tok_set):
            req_scope = "shared_asset"
        else:
            req_scope = "instance"
        nouns = [singularize(t) for t in tokens if t not in RECOLOR_STOP and t != color]
        if not nouns:
            raise unsupported("color request names no entity")
        return {
            "kind": "recolor",
            "scope": req_scope,
            "color": color,
            "rgb": COLORS[color],
            "nouns": nouns,
            "explicit_scope": has_shared or has_instance,
        }

    raise unsupported("request does not match a deterministic sandbox transform")


def decode_pick_bytes(chunk):
    return bytes(chunk["bytes"][:chunk["length"]]).decode("utf-8", errors="replace")


def entity_tokens(name):
    return set(re.findall(r"[a-z0-9]+", name.lower()))


def match_entities(query_nouns, candidates):
    """Match natural noun tokens against `(key, display_name)` candidates.

    Every query token must appear in the entity's word tokens. If an exact
    token-set match exists, prefer it; otherwise return all subset matches.
    """
    qset = set(query_nouns)
    exact = []
    subset = []
    for cand in candidates:
        etoks = entity_tokens(cand["name"])
        if etoks == qset:
            exact.append(cand)
        elif qset <= etoks:
            subset.append(cand)
    return exact if exact else subset


def balanced_block(text, start=0):
    open_at = text.index("{", start)
    depth = 0
    in_str = False
    esc = False
    for idx in range(open_at, len(text)):
        ch = text[idx]
        if in_str:
            if esc:
                esc = False
            elif ch == "\\":
                esc = True
            elif ch == '"':
                in_str = False
            continue
        if ch == '"':
            in_str = True
        elif ch == "{":
            depth += 1
        elif ch == "}":
            depth -= 1
            if depth == 0:
                return text[open_at + 1:idx], open_at, idx
    raise unsupported("unbalanced declaration")


def struct_fields(text):
    body, _, _ = balanced_block(text, 0)
    return re.findall(r"(?m)^\s*(\w+)\s*:\s*([^,\n]+?),?\s*$", body)


def fn_params(text):
    m = re.match(r"fn\s+([\w.:]+)\(([^)]*)\)", text)
    if not m:
        raise unsupported("unrecognized function signature")
    params = []
    for raw in m.group(2).split(","):
        part = raw.strip()
        if not part:
            continue
        pm = re.match(r"(?:(?:in|inout|move)\s+)?(\w+)\s*:\s*(.+)$", part)
        if pm:
            params.append((pm.group(1), pm.group(2).strip()))
    return m.group(1), params


class Broker:
    def __init__(self):
        self.retries = 0

    def ask(self, tool, **params):
        for attempt in range(3):
            print(json.dumps(dict(tool=tool, **params)), flush=True)
            line = sys.stdin.readline()
            if not line:
                raise Outcome("error", "broker closed stdin")
            reply = json.loads(line)
            code = (reply.get("error") or {}).get("code")
            if reply.get("ok") or code not in TRANSIENT or attempt == 2:
                return reply
            self.retries += 1
        return reply

    def result(self, tool, **params):
        reply = self.ask(tool, **params)
        if not reply.get("ok"):
            error = reply.get("error") or {}
            if error.get("code") in STALE:
                raise refuse("stale_base")
            raise Outcome("error", f"{tool}: {error.get('code')}: {error.get('message')}")
        return reply["result"]


class IndexCode:
    """Program facts from navigation queries pinned to the observed base."""

    def __init__(self, broker, ir_hash):
        self.broker, self.ir_hash = broker, ir_hash
        self.cache = {}

    def query(self, *args):
        rows, offset = [], 0
        while True:
            page = ["--offset", str(offset)] if offset else []
            result = self.broker.result("query", args=[*args, "--ir-hash", self.ir_hash, *page])
            response = result["response"]
            if "items" not in response:
                return response
            rows += response["items"]
            if response["next_offset"] is None:
                return dict(response, items=rows)
            offset = response["next_offset"]

    def snippet(self, kind, name):
        key = (kind, name)
        if key not in self.cache:
            text, offset = "", 0
            while True:
                page = ["--offset", str(offset)] if offset else []
                result = self.broker.result("query", args=["snippet", kind, name, "--ir-hash", self.ir_hash, *page])
                response = result["response"]
                if response["status"] != "ok":
                    raise unsupported(f"no declaration {kind} {name}")
                text += response["text"]
                if response["next_offset"] is None:
                    break
                offset = response["next_offset"]
            self.cache[key] = text
        return self.cache[key]

    def function(self, name):
        return self.snippet("function", name)

    def type(self, name):
        return self.snippet("type", name)

    def readers(self, field):
        return sorted({row["function"]["name"] for row in self.query("accesses", field, "--read")["items"]})

    def callers(self, name):
        return sorted({row["caller"]["name"] for row in self.query("calls", name, "--incoming")["items"]})


class ScanCode:
    """Equivalent facts from one read of the complete canonical live source."""

    def __init__(self, broker, ir_hash):
        live = broker.result("source")
        if live["ir_hash"] != ir_hash:
            raise refuse("stale_base")
        self.decls = {}
        text = live["text"]
        decl_re = re.compile(r'(?m)^(?:extern "C" )?(fn|struct|enum|cell)\s+([\w.:]+)')
        for match in decl_re.finditer(text):
            kind = {"struct": "type", "enum": "type", "fn": "function"}.get(match.group(1), match.group(1))
            start = match.start()
            brace = text.find("{", start)
            semi = text.find(";\n", start)
            if kind == "function" and semi != -1 and (brace == -1 or semi < brace):
                end = semi + 1
            elif brace != -1:
                _, _, close_idx = balanced_block(text, start)
                end = close_idx + 1
            else:
                continue
            self.decls[(kind, match.group(2))] = text[start:end]

    def snippet(self, kind, name):
        if (kind, name) not in self.decls:
            raise unsupported(f"no declaration {kind} {name}")
        return self.decls[(kind, name)]

    def function(self, name):
        return self.snippet("function", name)

    def type(self, name):
        return self.snippet("type", name)

    def readers(self, field):
        member = field.rsplit(".", 1)[1]
        pattern = re.compile(rf"\.{re.escape(member)}\b")
        return sorted(name for (kind, name), text in self.decls.items()
                      if kind == "function" and pattern.search(text))

    def callers(self, name):
        pattern = re.compile(rf"(?<![\w.]){re.escape(name)}\(")
        return sorted(other for (kind, other), text in self.decls.items()
                      if kind == "function" and other != name and pattern.search(text.split("{", 1)[-1]))


class SandboxController:
    def __init__(self, broker, request, grant):
        self.broker = broker
        self.request = request
        self.grant = grant
        self.info = None
        self.code = None

    def ensure_code(self):
        if self.code is None:
            cls = IndexCode if self.grant["index"] else ScanCode
            self.code = cls(self.broker, self.request["frame"]["base"]["ir_hash"])
        return self.code

    def init_session(self):
        frame = self.request["frame"]
        if frame["window"] not in self.grant["windows"]:
            raise refuse("window_not_authorized")
        self.info = self.broker.result("inspect")
        base = frame["base"]
        if (self.info["generation"], self.info["ir_hash"]) != (base["generation"], base["ir_hash"]):
            raise refuse("stale_base")
        # Validate frame freshness immediately through the sandbox's own pick entry.
        probe = self.pick_raw(frame["present"], 0, 0)
        status = probe["status"]
        if status == "Stale":
            raise refuse("stale_frame")
        if status == "NoFrame":
            raise refuse("no_frame")
        if status == "Closed":
            raise refuse("window_closed")

    def pick_raw(self, frame_no, x, y):
        return self.broker.result("pick", frame=frame_no, x=x, y=y)["value"]

    def pick_entity(self, frame_no, entity_id, region, expected_name):
        """Find a proven depth-tested pixel inside `region` belonging to `expected_name`."""
        if not region["visible"] or region["width"] == 0 or region["height"] == 0:
            raise refuse("entity_not_visible")
        x0, y0, w, h = region["x"], region["y"], region["width"], region["height"]
        # Deterministic probe grid inside bounding region (centre first, then strata).
        points = [(x0 + w // 2, y0 + h // 2)]
        for fy in (1, 3, 2, 0, 4):
            py = min(y0 + h - 1, y0 + (h * fy) // 4)
            for fx in (1, 3, 2, 0, 4):
                px = min(x0 + w - 1, x0 + (w * fx) // 4)
                pt = (px, py)
                if pt not in points:
                    points.append(pt)
        # Fallback row scan inside the bounding box for thin or partially occluded meshes.
        step_y = max(1, h // 6)
        step_x = max(1, w // 6)
        for py in range(y0, y0 + h, step_y):
            for px in range(x0, x0 + w, step_x):
                if (px, py) not in points:
                    points.append((px, py))
        for px, py in points:
            res = self.pick_raw(frame_no, px, py)
            if res["status"] == "Stale":
                raise refuse("stale_frame")
            if res["status"] != "Ready":
                continue
            if decode_pick_bytes(res["name"]) == expected_name:
                return res
        raise refuse("entity_occluded")

    def list_pick_candidates(self):
        names = self.broker.result("state", path="pick_names")["value"]
        regions = self.broker.result("state", path="pick_regions")["value"]
        out = []
        for idx, (entry, region) in enumerate(zip(names, regions)):
            text = entry["text"]
            if text:
                out.append({"source": "pick", "id": idx, "name": text, "region": region})
        return out

    def list_extra_state_entities(self):
        """Discover entity fields on the root state struct that are outside pick_names[0..10]."""
        state_ty = self.info["state_type"]
        s_fields = struct_fields(self.code.type(state_ty))
        # Identify non-primitive, non-fixed-infrastructure fields on the state struct.
        skip_types = {"u8", "u16", "u32", "u64", "usize", "i8", "i16", "i32", "i64", "f32", "f64", "bool",
                      "render::Frame", "Camera", "Keys", "Models"}
        extra = []
        for fname, ftype in s_fields:
            if ftype in skip_types or ftype.startswith(("Handle<", "[")):
                continue
            # Probe shallow state (depth=1) to see if this struct has a `name` String field.
            val = self.broker.result("state", path=fname, depth=1)["value"]
            if isinstance(val, dict) and "name" in val and "transform" in val and "material" in val:
                name_val = self.broker.result("state", path=f"{fname}.name")["value"]
                if isinstance(name_val, dict) and isinstance(name_val.get("text"), str):
                    extra.append({"source": "state", "field": fname, "type": ftype, "name": name_val["text"]})
        return extra

    def handle_recolor(self, intent):
        frame_no = self.request["frame"]["present"]
        candidates = self.list_pick_candidates()
        matches = match_entities(intent["nouns"], candidates)
        if not matches:
            # Also check extra state entities (e.g., cube) before declaring no_match.
            extra = self.list_extra_state_entities()
            matches = match_entities(intent["nouns"], extra)
        if not matches:
            raise refuse("no_match")

        scope = intent["scope"]
        r, g, b = intent["rgb"]

        if scope == "instance":
            if len(matches) > 1:
                raise ambiguous(f"{len(matches)} entities match {' '.join(intent['nouns'])}")
            target = matches[0]
            if target["source"] == "pick":
                picked = self.pick_entity(frame_no, target["id"], target["region"], target["name"])
                obj = picked["object"]
                inst_path = decode_pick_bytes(picked["instance_path"])
                ent_path = decode_pick_bytes(picked["entity_path"])
                if not obj["instance_color"] or not inst_path:
                    raise refuse("scope_mismatch")
                rel_ent = ent_path.removeprefix("state.")
                ent_type = self.broker.result("state", path=rel_ent, depth=0)["type"]
            else:
                ent_type = target["type"]
                ent_fields = dict(struct_fields(self.code.type(ent_type)))
                ov_field = next((k for k, v in ent_fields.items() if v.startswith("Option<")), None)
                if not ov_field:
                    raise refuse("scope_mismatch")
                inst_path = f"state.{target['field']}.{ov_field}"

            ent_fields = dict(struct_fields(self.code.type(ent_type)))
            ov_field = inst_path.rsplit(".", 1)[1]
            opt_ty = ent_fields.get(ov_field, "")
            m = re.fullmatch(r"Option<([\w.:]+)>", opt_ty)
            if not m:
                raise unsupported(f"override field {ov_field} is not Option<Material>")
            mat_type = m.group(1)
            mat_fields = dict(struct_fields(self.code.type(mat_type)))
            color_field = next((k for k, v in mat_fields.items() if v == "math3d::Vec3"), None)
            emissive_field = next((k for k, v in mat_fields.items() if v == "f32"), None)
            if not color_field or not emissive_field:
                raise unsupported("unexpected material struct layout")
            unit = (
                f"{inst_path} = Some({mat_type} {{ "
                f"{color_field}: math3d::Vec3 {{ x: {r}f32, y: {g}f32, z: {b}f32 }}, "
                f"{emissive_field}: 0.0f32 }});\n"
            )
            self.submit("exec", "instance", unit)

        # Shared-material edit
        if any(m["source"] != "pick" for m in matches):
            raise refuse("scope_mismatch")
        picked_list = [self.pick_entity(frame_no, m["id"], m["region"], m["name"]) for m in matches]
        shared_paths = set()
        for picked in picked_list:
            sp = decode_pick_bytes(picked["shared_path"])
            if not picked["object"]["shared_color"] or not sp:
                raise refuse("scope_mismatch")
            shared_paths.add(sp)
        if len(shared_paths) > 1:
            raise ambiguous(f"matched entities use {len(shared_paths)} distinct shared materials")
        shared_path = shared_paths.pop()
        # Verify the material field type through the artifact index.
        mat_rel = shared_path.removeprefix("state.").rsplit(".", 1)[0]
        mat_field = shared_path.rsplit(".", 1)[1]
        mat_type = self.broker.result("state", path=mat_rel, depth=0)["type"]
        mat_fields = dict(struct_fields(self.code.type(mat_type)))
        if mat_fields.get(mat_field) != "math3d::Vec3":
            raise unsupported(f"shared material field {shared_path} is not math3d::Vec3")
        unit = f"{shared_path} = math3d::Vec3 {{ x: {r}f32, y: {g}f32, z: {b}f32 }};\n"
        self.submit("exec", "shared_asset", unit)

    def handle_brightness(self, intent):
        if intent["explicit_scope"] is not None:
            raise refuse("scope_mismatch")
        frame_no = self.request["frame"]["present"]
        candidates = self.list_pick_candidates()
        matches = match_entities(intent["nouns"], candidates)
        if not matches:
            raise refuse("no_match")
        if len(matches) > 1:
            raise ambiguous(f"{len(matches)} entities match {' '.join(intent['nouns'])}")
        picked = self.pick_entity(frame_no, matches[0]["id"], matches[0]["region"], matches[0]["name"])
        producer = decode_pick_bytes(picked["producer"])
        if not producer:
            raise refuse("scope_mismatch")
        fn_text = self.code.function(producer)
        # Canonical shading line:
        #   let shade = clamp_unit(0.16 + daylight * (0.18 + 0.66 * diffuse) + d.material.emissive);
        pattern = re.compile(
            r"(let\s+\w+\s*=\s*\w+\()([0-9.]+)(\s*\+\s*\w+\s*\*\s*\()([0-9.]+)(\s*\+\s*)([0-9.]+)(\s*\*\s*\w+\)\s*\+\s*[^;]+\);)"
        )
        m = pattern.search(fn_text)
        if not m:
            raise unsupported(f"producer {producer} has no recognized shading expression")
        if intent["direction"] == "brighter":
            updated = fn_text[:m.start()] + f"{m.group(1)}0.55{m.group(3)}0.25{m.group(5)}0.4{m.group(7)}" + fn_text[m.end():]
        else:
            updated = fn_text[:m.start()] + f"{m.group(1)}0.06{m.group(3)}0.08{m.group(5)}0.3{m.group(7)}" + fn_text[m.end():]
        cell = self.info["cell_name"]
        base_hash = self.request["frame"]["base"]["ir_hash"]
        self.submit("patch", "producer", f"patch {cell} base #{base_hash} {{\n{updated}\n}}\n")

    def handle_speed(self, intent):
        if intent["explicit_scope"] is not None:
            raise refuse("scope_mismatch")
        frame_no = self.request["frame"]["present"]
        pick_cands = self.list_pick_candidates()
        matches = match_entities(intent["nouns"], pick_cands)
        if not matches:
            extra_cands = self.list_extra_state_entities()
            matches = match_entities(intent["nouns"], extra_cands)
        if not matches:
            raise refuse("no_match")
        if len(matches) > 1:
            raise ambiguous(f"{len(matches)} entities match {' '.join(intent['nouns'])}")
        target = matches[0]
        if target["source"] == "pick":
            picked = self.pick_entity(frame_no, target["id"], target["region"], target["name"])
            ent_path = decode_pick_bytes(picked["entity_path"])
            if not ent_path:
                raise refuse("scope_mismatch")
            rel_path = ent_path.removeprefix("state.")
            ent_type = self.broker.result("state", path=rel_path, depth=0)["type"]
            state_field = rel_path.split(".", 1)[-1]
        else:
            rel_path = target["field"]
            ent_path = f"state.{rel_path}"
            ent_type = target["type"]
            state_field = target["field"]

        # Discover the f32 speed field on Entity from live state + artifact index.
        ent_sample = self.broker.result("state", path=rel_path, depth=1)["value"]
        f32_fields = [k for k, v in ent_sample.items() if type(v) in (int, float)]
        if len(f32_fields) != 1:
            ent_fields = struct_fields(self.code.type(ent_type))
            f32_fields = [name for name, ty in ent_fields if ty == "f32"]
        if len(f32_fields) != 1:
            raise unsupported(f"{ent_type} has no unique f32 speed parameter")
        speed_field = f32_fields[0]

        # Verify via reverse accesses that a motion/spin updater actually reads this field.
        readers = self.code.readers(f"{ent_type}.{speed_field}")
        motion = intent["motion"]
        step_src = self.code.function(f"{self.info['cell_name']}.step")
        # Prioritize readers called directly with `state_field` in step to minimize query count.
        ordered_readers = sorted(
            readers,
            key=lambda r: 0 if re.search(rf"\b{re.escape(r)}\([^;]*\b{re.escape(state_field)}\b", step_src) else 1,
        )
        verified_motion = False
        for reader in ordered_readers:
            body = self.code.function(reader)
            writes_rot = ".rotation." in body
            writes_path = ".path." in body or ".position." in body
            if motion == "spin" and not writes_rot:
                continue
            if motion == "move" and not writes_path:
                continue
            if motion == "any" and not (writes_rot or writes_path):
                continue
            # Confirm the matched entity is driven by this updater (directly in step or inside world updater).
            if re.search(rf"\b{re.escape(reader)}\([^;]*\b{re.escape(state_field)}\b", step_src) or re.search(
                    rf"\b{re.escape(state_field)}\b", body):
                verified_motion = True
                break
            # Check callers (e.g. update_world calls move_on_path(inout world.car, dt)).
            for caller in self.code.callers(reader):
                if re.search(rf"\b{re.escape(reader)}\([^;]*\.{re.escape(state_field)}\b",
                             self.code.function(caller)):
                    verified_motion = True
                    break
            if verified_motion:
                break
        if not verified_motion:
            raise refuse("scope_mismatch")

        current = ent_sample.get(speed_field)
        if type(current) not in (int, float) or current <= 0.0:
            raise refuse("scope_mismatch")

        factor = intent["factor"]
        param_path = f"{ent_path}.{speed_field}"
        unit = f"assert {param_path} > 0.0f32;\n{param_path} = {param_path} * {factor}f32;\n"
        self.submit("exec", "behaviour_parameter", unit)

    def handle_add_entity(self, intent):
        frame_no = self.request["frame"]["present"]
        noun = intent["noun"]
        # Ensure the entity does not already exist in pick_names or root state.
        pick_cands = self.list_pick_candidates()
        if any(entity_tokens(c["name"]) == {noun} for c in pick_cands):
            raise refuse("already_exists")

        cell = self.info["cell_name"]
        state_ty = self.info["state_type"]
        state_hash = self.info["state_type_hash"]
        base_hash = self.request["frame"]["base"]["ir_hash"]

        # Pick one visible built-in entity FIRST (while still on frame_no!) to discover
        # world/materials/override/base_color paths before slower navigation queries run.
        car_cand = next((c for c in pick_cands if c["id"] == 7 and c["region"]["visible"]), None)
        if car_cand is None:
            car_cand = next((c for c in pick_cands if 1 <= c["id"] <= 9 and c["region"]["visible"]), None)
        if car_cand is None:
            raise unsupported("no visible reference entity")
        picked = self.pick_entity(frame_no, car_cand["id"], car_cand["region"], car_cand["name"])
        ent_path = decode_pick_bytes(picked["entity_path"]).removeprefix("state.")
        inst_path = decode_pick_bytes(picked["instance_path"]).removeprefix("state.")
        shared_path = decode_pick_bytes(picked["shared_path"]).removeprefix("state.")
        world_field, sample_ent = ent_path.split(".", 1)
        ov_field = inst_path.rsplit(".", 1)[1]
        mats_field = shared_path.split(".")[1] if shared_path else "materials"
        bc_field = shared_path.rsplit(".", 1)[1] if shared_path else "base_color"

        state_src = self.code.type(state_ty)
        s_fields = dict(struct_fields(state_src))
        if noun in s_fields:
            raise refuse("already_exists")

        world_ty = s_fields[world_field]
        ent_ty = self.broker.result("state", path=ent_path, depth=0)["type"]
        ent_sample = self.broker.result("state", path=ent_path, depth=1)["value"]
        speed_field = next((k for k, v in ent_sample.items() if type(v) in (int, float)), None)
        if not speed_field:
            raise unsupported("could not discover Entity speed field")
        mat_ty = self.broker.result("state", path=f"{world_field}.{mats_field}.{sample_ent}", depth=0)["type"]
        mat_sample = self.broker.result("state", path=f"{world_field}.{mats_field}.{sample_ent}", depth=1)["value"]
        emissive_field = next((k for k, v in mat_sample.items() if type(v) in (int, float)), "emissive")
        transform_ty = self.broker.result("state", path=f"{ent_path}.transform", depth=0)["type"]
        mesh_ty = self.broker.result("state", path=f"{ent_path}.mesh", depth=0)["type"]
        mat_id_ty = self.broker.result("state", path=f"{ent_path}.material", depth=0)["type"]
        path_ty = self.broker.result("state", path=f"{ent_path}.path", depth=0)["type"]

        init_src = self.code.function(f"{cell}.init")
        step_src = self.code.function(f"{cell}.step")
        _, step_params = fn_params(step_src)
        s_var = step_params[0][0]
        dt_match = re.search(r"let\s+(\w+)\s*=\s*cast<f32>\(", step_src)
        if not dt_match:
            raise unsupported("could not locate f32 dt local in step")
        dt_var = dt_match.group(1)

        prep_match = re.search(rf"if\s+!(\w+)\(inout\s+{re.escape(s_var)}\)\s*\{{", step_src)
        pres_match = re.search(rf"(\w+)\(inout\s+{re.escape(s_var)}\);\s*\}}\s*$", step_src)
        if not prep_match or not pres_match:
            raise unsupported("could not locate frame prepare/present calls in step")
        prep_fn, pres_fn = prep_match.group(1), pres_match.group(1)

        prep_src = self.code.function(prep_fn)
        dw_match = re.search(rf"(\w+)\(inout\s+\w+\.pending_image,\s*in\s+\w+\.{re.escape(world_field)},", prep_src)
        if not dw_match:
            raise unsupported("could not locate draw_world call")
        dw_src = self.code.function(dw_match.group(1))
        de_match = re.search(r"(\w+)\(inout\s+image,\s*in\s+\w+\.\w+,\s*in\s+\w+\.\w+,\s*camera,\s*sun,\s*1\);", dw_src)
        if not de_match:
            raise unsupported("could not locate draw_entity call")
        draw_entity_fn = de_match.group(1)

        r, g, b = intent["rgb"]
        init_helper = f"initial_{noun}"
        upd_helper = f"update_{noun}"
        draw_helper = f"draw_{noun}"

        # Extend struct <StateType> with `<noun>: <EntityType>,`
        close_struct = state_src.rfind("}")
        new_struct = state_src[:close_struct] + f"    {noun}: {ent_ty},\n}}"

        # Extend <cell>.init return literal with `<noun>: initial_<noun>(),`
        close_ret = init_src.rfind("};")
        if close_ret == -1:
            raise unsupported("unrecognized init return literal")
        new_init = init_src[:close_ret] + f"        {noun}: {init_helper}(),\n    " + init_src[close_ret:]

        # Insert update_<noun> before prepare_frame and draw_<noun> before present_frame in <cell>.step.
        prep_pos = prep_match.start()
        pres_pos = pres_match.start()
        new_step = (
            step_src[:prep_pos]
            + f"{upd_helper}(inout {s_var}.{noun}, {dt_var});\n    "
            + step_src[prep_pos:pres_pos]
            + f"{draw_helper}(inout {s_var}.pending_image, in {s_var}.{noun}, in {s_var}.{world_field}, {s_var}.camera);\n    "
            + step_src[pres_pos:]
        )

        spin_speed = "0.9f32" if intent["spinning"] else "0.0f32"
        patch_body = (
            f"{new_struct}\n"
            f"fn {init_helper}() -> {ent_ty} {{\n"
            f"    return {ent_ty} {{\n"
            f'        name: string_from("{noun}"),\n'
            f"        transform: {transform_ty} {{\n"
            f"            position: math3d::Vec3 {{ x: 0.0f32, y: 3.0f32, z: -4.0f32 }},\n"
            f"            rotation: math3d::Vec3 {{ x: 0.0f32, y: 0.0f32, z: 0.0f32 }},\n"
            f"            scale: math3d::Vec3 {{ x: 1.8f32, y: 1.8f32, z: 1.8f32 }},\n"
            f"        }},\n"
            f"        mesh: {mesh_ty}::{intent['mesh']},\n"
            f"        material: {mat_id_ty}::Terrain,\n"
            f"        {ov_field}: Some({mat_ty} {{\n"
            f"            {bc_field}: math3d::Vec3 {{ x: {r}f32, y: {g}f32, z: {b}f32 }},\n"
            f"            {emissive_field}: 0.0f32,\n"
            f"        }}),\n"
            f"        {speed_field}: {spin_speed},\n"
            f"        path: {path_ty} {{\n"
            f"            center: math3d::Vec3 {{ x: 0.0f32, y: 3.0f32, z: -4.0f32 }},\n"
            f"            radius: 0.0f32,\n"
            f"            phase: 0.0f32,\n"
            f"        }},\n"
            f"    }};\n"
            f"}}\n"
            f"migrate {state_ty}#{state_hash} -> {state_ty} (old) {{\n"
            f"    return {state_ty} {{ {noun}: {init_helper}(), ..old }};\n"
            f"}}\n"
            f"{new_init}\n"
            f"fn {upd_helper}(inout item: {ent_ty}, dt: f32) -> void {{\n"
            f"    item.transform.rotation.y += item.{speed_field} * dt;\n"
            f"    if item.transform.rotation.y >= 6.28318530718f32 {{\n"
            f"        item.transform.rotation.y -= 6.28318530718f32;\n"
            f"    }}\n"
            f"    item.transform.rotation.x = item.transform.rotation.y * 0.6f32;\n"
            f"}}\n"
            f"fn {draw_helper}(inout image: render::Frame, in item: {ent_ty}, in w: {world_ty}, camera: Camera) -> void {{\n"
            f"    {draw_entity_fn}(inout image, in item, in w.{mats_field}, camera, w.sun.transform.position, 10u32);\n"
            f"}}\n"
            f"{new_step}\n"
        )
        self.submit("patch", "new_entity", f"patch {cell} base #{base_hash} {{\n{patch_body}}}\n")

    def submit(self, tool, scope_kind, text):
        reply = self.broker.ask(tool, scope_kind=scope_kind, text=text)
        if reply.get("ok"):
            raise Outcome("ok", f"{tool}:{scope_kind}")
        code = (reply.get("error") or {}).get("code", "")
        if code in STALE:
            raise refuse("stale_base")
        if code == "TRAP_ASSERT" or "assert" in json.dumps(reply.get("error")).lower():
            raise refuse("stale_selection")
        raise Outcome("error", f"{tool}: {code}: {(reply.get('error') or {}).get('message', '')}")

    def run(self):
        self.init_session()
        intent = parse_request(self.request.get("text", ""))
        self.ensure_code()
        handlers = {
            "recolor": self.handle_recolor,
            "brightness": self.handle_brightness,
            "speed": self.handle_speed,
            "add_entity": self.handle_add_entity,
        }
        handlers[intent["kind"]](intent)
        raise Outcome("error", "no edit submitted")


def main():
    hello = json.loads(sys.stdin.readline())
    broker = Broker()
    try:
        SandboxController(broker, hello["request"], hello["grant"]).run()
    except Outcome as done:
        outcome, reason = done.outcome, done.reason
    except (KeyError, ValueError, TypeError, IndexError) as error:
        outcome, reason = "error", f"{type(error).__name__}: {error}"
    print(json.dumps({"outcome": outcome, "reason": reason, "retries": broker.retries}), flush=True)


if __name__ == "__main__":
    main()
