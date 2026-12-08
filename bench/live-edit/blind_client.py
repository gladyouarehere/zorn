"""Deterministic, model-free client for blind Grid Runner edit requests.

The harness runs this file alone in an empty filesystem namespace. The first
stdin line is `{"request": ..., "grant": {"windows": [...], "index": bool}}`.
Every later exchange is one JSON tool request on stdout and one envelope on
stdin. The last stdout line is `{"outcome": ..., "reason": ..., "retries": N}`.

The client knows the language, the platform imports and the game's frame
classification entries `pick` and `tiles`. It knows no file, symbol, field or
task of the running program. It finds the owner of an observed property by
following ordinary program facts: the entry that classified the pixel, the
function that chose its colour, the role's branch there, the typed state that
holds that appearance, and the platform imports for input and sound. With an
index grant it reads those facts as navigation queries pinned to the observed
base; without one it searches the complete canonical source.

The vocabulary is fixed: set_color (shared appearance, state), alternate_color
(a verified rule change of the appearance producer), scale_volume (shared PCM
buffer, state), step_multiplier (a verified rule change of the movement bound)
and the refusals. It does not interpret natural language or author new
behaviour.
"""

import json
import re
import sys

TRANSIENT = {"E_CELL_BUSY", "E_TRANSPORT"}
STALE = {"E_NAVIGATION_STALE_BASE", "E_PATCH_STALE_BASE", "E_UNIT_STALE_BASE"}
INTEGERS = {"u8", "i8", "u16", "i16", "u32", "i32", "u64", "i64", "usize"}


class Outcome(Exception):
    def __init__(self, outcome, reason):
        super().__init__(reason)
        self.outcome, self.reason = outcome, reason


def refuse(reason):
    return Outcome("refused", reason)


def unsupported(reason):
    return Outcome("unsupported", reason)


class Broker:
    def __init__(self):
        self.retries = 0

    def ask(self, tool, **params):
        for attempt in range(3):
            print(json.dumps(dict(tool=tool, **params)), flush=True)
            reply = json.loads(sys.stdin.readline())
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


def block(text, start):
    """The balanced `{...}` block whose opening brace is at or after `start`."""
    open_at = text.index("{", start)
    depth = 0
    for index in range(open_at, len(text)):
        depth += {"{": 1, "}": -1}.get(text[index], 0)
        if depth == 0:
            return text[open_at + 1:index]
    raise unsupported("unbalanced declaration")


def signature(text):
    match = re.match(r"fn ([\w.]+)\(([^)]*)\)(?: caps \[[^\]]*\])? -> (\w+)", text)
    if not match:
        raise unsupported("unrecognized function declaration")
    params = []
    for part in filter(None, (p.strip() for p in match[2].split(","))):
        words = part.replace(":", " ").split()
        params.append((words[-2], words[-1]))
    return match[1], params, match[3]


def fields(text):
    return re.findall(r"(?m)^\s*(\w+): ([^,\n]+),?$", block(text, 0)) if "{" in text else []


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

    def cell(self, name):
        return self.snippet("cell", name)

    def entry(self, leaf):
        response = self.query("symbols", leaf, "--def-kind", "function")
        names = [row["def"]["name"] for row in response["items"] if "." in row["def"]["name"]]
        if len(names) != 1:
            raise unsupported(f"no unique frame entry {leaf}")
        return names[0]

    def callers(self, name):
        return sorted({row["caller"]["name"] for row in self.query("calls", name, "--incoming")["items"]})

    def callees(self, name):
        return sorted({row["callee"]["name"] for row in self.query("calls", name, "--outgoing")["items"]})

    def readers(self, field):
        return sorted({row["function"]["name"] for row in self.query("accesses", field, "--read")["items"]})


class ScanCode:
    """The same facts from one read of the complete canonical source."""

    def __init__(self, broker, ir_hash):
        live = broker.result("source")
        if live["ir_hash"] != ir_hash:
            raise refuse("stale_base")
        self.decls = {}
        text = live["text"]
        for match in re.finditer(r'(?m)^(?:extern "C" )?(fn|struct|enum|cell) ([\w.]+)', text):
            kind = {"struct": "type", "enum": "type", "fn": "function"}.get(match[1], match[1])
            end = text.find("\n}\n", match.start())
            stop = text.find(";\n", match.start())
            if kind == "function" and (stop != -1 and (end == -1 or stop < text.find("{", match.start()))):
                end = stop
            self.decls[(kind, match[2])] = text[match.start():end + 2]

    def snippet(self, kind, name):
        if (kind, name) not in self.decls:
            raise unsupported(f"no declaration {kind} {name}")
        return self.decls[(kind, name)]

    def function(self, name):
        return self.snippet("function", name)

    def type(self, name):
        return self.snippet("type", name)

    def cell(self, name):
        return self.snippet("cell", name)

    def functions(self):
        return {name: text for (kind, name), text in self.decls.items() if kind == "function"}

    def entry(self, leaf):
        names = [name for name in self.functions() if name.endswith("." + leaf)]
        if len(names) != 1:
            raise unsupported(f"no unique frame entry {leaf}")
        return names[0]

    def callers(self, name):
        pattern = re.compile(rf"(?<![\w.]){re.escape(name)}\(")
        return sorted(other for other, text in self.functions().items()
                      if other != name and pattern.search(text.split("{", 1)[-1]))

    def callees(self, name):
        body = self.function(name).split("{", 1)[-1]
        known = self.functions()
        return sorted({callee for callee in re.findall(r"(?<![\w.])([\w.]+)\(", body) if callee in known})

    def readers(self, field):
        member = field.rsplit(".", 1)[1]
        pattern = re.compile(rf"\.{re.escape(member)}\b")
        return sorted(name for name, text in self.functions().items() if pattern.search(text))


class Resolver:
    def __init__(self, broker, request, grant):
        self.broker, self.request, self.grant = broker, request, grant

    # --- Base, window and selection.

    def pinned(self):
        frame = self.request["frame"]
        if frame["window"] not in self.grant["windows"]:
            raise refuse("window_not_authorized")
        live = self.broker.result("inspect")
        if (live["generation"], live["ir_hash"]) != (frame["base"]["generation"], frame["base"]["ir_hash"]):
            raise refuse("stale_base")
        cls = IndexCode if self.grant["index"] else ScanCode
        self.code = cls(self.broker, frame["base"]["ir_hash"])

    def color_type(self):
        pick = self.code.type("Pick")
        name = dict(fields(pick)).get("color")
        if not name:
            raise unsupported("frame entry reports no colour")
        channels = fields(self.code.type(name))
        if len(channels) != 3 or any(ty not in INTEGERS for _, ty in channels):
            raise unsupported("colour is not three integer channels")
        return name, channels

    def rgb(self, value):
        _, channels = self.color_type()
        return "".join(f"{value[name]:02x}" for name, _ in channels)

    def pick(self, at):
        entry = self.code.entry("pick")
        value = self.broker.result("call", fn=entry, args=[at["x"], at["y"]])["value"]
        if not value["inside"]:
            raise refuse("no_match")
        return value

    def selected(self, select):
        """The single role shown at the selection, revalidated on the current frame."""
        present = self.request["frame"]["present"]
        if "at" in select:
            shown = self.pick(select["at"])
            # The frame may have advanced. The observed pixel must still show the
            # same colour; otherwise the selected object moved or was recycled.
            if self.rgb(shown["color"]) != select["rgb"]:
                raise refuse("stale_selection")
            return shown["role"], select["at"]["x"]
        if "region" in select:
            area = select["region"]
            entry = self.code.entry("tiles")
            tiles = self.broker.result("call", fn=entry, args=[])["value"]
            if tiles["frame"] != present:
                raise refuse(f"stale_selection: frame {tiles['frame']}, observed {present}")
            found = {}
            for y in range(area["y"], area["y"] + area["height"]):
                for x in range(area["x"], area["x"] + area["width"]):
                    if 0 <= y < len(tiles["roles"]) and 0 <= x < len(tiles["roles"][y]):
                        found.setdefault(tiles["roles"][y][x], x)
            if len(found) > 1:
                raise Outcome("ambiguous", f"{len(found)} roles in the selected region")
            if not found:
                raise refuse("no_match")
            return next(iter(found.items()))
        raise unsupported("selection kind")

    # --- Colour owner: role branch -> appearance member -> typed state place.

    def painter(self):
        pick = self.code.function(self.code.entry("pick"))
        literal = re.search(r"return Pick \{[^}]*\bcolor: (\w+)", pick)
        # The drawn colour is reassigned once the pixel is known to be inside;
        # the declaration only holds the default for an outside point.
        assigned = set(re.findall(rf"(?m)^\s+{literal[1]} = ([\w.]+)\(", pick)) if literal else set()
        if len(assigned) != 1:
            raise unsupported("no unique colour producer")
        return assigned.pop()

    def branch_returns(self, role):
        text = self.code.function(self.painter())
        _, params, _ = signature(text)
        enum = dict(fields(self.code.type("Pick")))["role"]
        scene_param, scene_type = params[0]
        role_param = next((name for name, ty in params if ty == enum), None)
        body = block(text, text.index("{"))
        match = re.search(rf"\bif {role_param} == {enum}::{role} \{{", body)
        if match:
            branch = block(body, match.start())
        else:
            # No branch: the role takes the final, unconditional return.
            tail = [m for m in re.finditer(r"(?m)^    return ([^;]+);$", body)]
            if not tail:
                raise unsupported("role has no colour branch")
            branch = tail[-1][0]
        returns = re.findall(rf"return {scene_param}\.(\w+)\.(\w+);", branch)
        return branch, scene_param, scene_type, returns

    def member(self, role):
        _, _, scene_type, returns = self.branch_returns(role)
        if len(set(returns)) != 1:
            raise Outcome("ambiguous", "the role's colour depends on more than its appearance member")
        look_field, member = returns[0]
        look_type = dict(fields(self.code.type(scene_type))).get(look_field)
        return scene_type, look_field, look_type, member

    def state_type(self):
        cell = self.code.entry("pick").split(".")[0]
        match = re.search(r"state: (\w+);", self.code.cell(cell))
        return cell, match[1]

    def material(self, look_type):
        cell, state = self.state_type()
        places = [name for name, ty in fields(self.code.type(state)) if ty == look_type]
        if len(places) != 1:
            raise unsupported("no unique live appearance")
        return cell, state, places[0]

    def literal(self, value, ty):
        return f"{value}{ty}"

    def set_color(self, op):
        role, _ = self.selected(self.request["select"])
        scope = self.request["scope"]
        _, _, look_type, member = self.member(role)
        cell, _, place = self.material(look_type)
        if scope != "shared":
            # Every tile of this role draws one shared appearance member.
            raise refuse("scope_mismatch")
        path = f"{place}.{member}"
        current = self.broker.result("state", path=path)["value"]
        observed = self.request["select"].get("rgb")
        if observed and self.rgb(current) != observed:
            raise refuse("stale_selection")
        _, channels = self.color_type()
        old, new = bytes.fromhex(self.rgb(current)), bytes.fromhex(op["rgb"])
        guard = " && ".join(f"state.{path}.{name} == {self.literal(old[i], ty)}"
                            for i, (name, ty) in enumerate(channels))
        writes = "".join(f"state.{path}.{name} = {self.literal(new[i], ty)};\n"
                         for i, (name, ty) in enumerate(channels))
        self.submit("exec", f"assert {guard};\n{writes}")

    def alternate_color(self, op):
        role, _ = self.selected(self.request["select"])
        if self.request["scope"] != "rule":
            raise refuse("scope_mismatch")
        scene_type, look_field, look_type, member = self.member(role)
        cell, state, place = self.material(look_type)
        producer = [name for name in self.code.readers(f"{state}.{place}")
                    if signature(self.code.function(name))[2] == look_type
                    and [ty for _, ty in signature(self.code.function(name))[1]] == [state]]
        if len(producer) != 1:
            raise unsupported("no unique appearance producer")
        producer = producer[0]
        # Parity source: the scene field the selected HUD branch compares with x.
        counter_role = self.pick(op["parity_of"]["at"])["role"]
        branch, scene_param, _, _ = self.branch_returns(counter_role)
        counters = sorted(set(re.findall(rf"\b{scene_param}\.(\w+)\b(?!\.)", branch)) - {look_field})
        scene_fields = dict(fields(self.code.type(scene_type)))
        counters = [name for name in counters if scene_fields.get(name) in INTEGERS]
        if len(counters) != 1:
            raise unsupported("no unique counter shown at the parity source")
        builders = [name for name in self.code.callers(producer)
                    if re.search(rf"\b{scene_type} \{{", self.code.function(name))]
        sources = set()
        for name in builders:
            sources |= set(re.findall(rf"\b{counters[0]}: \w+\.(\w+)\b", self.code.function(name)))
        if len(sources) != 1:
            raise unsupported("counter is not one live state field")
        counter = sources.pop()
        text = self.code.function(producer)
        _, params, _ = signature(text)
        expression = re.fullmatch(r"\s*return ([^;]+);\s*", block(text, text.index("{")))
        if not expression:
            raise unsupported("appearance producer is not a single expression")
        color, channels = self.color_type()
        local = "chosen"
        while re.search(rf"\b{local}\b", text):
            local += "_look"

        def paint(hex_rgb):
            values = bytes.fromhex(hex_rgb)
            inner = ", ".join(f"{name}: {self.literal(values[i], ty)}" for i, (name, ty) in enumerate(channels))
            return f"{color} {{ {inner} }}"

        s = params[0][0]
        replacement = (f"fn {producer}(in {s}: {state}) -> {look_type} {{\n"
                       f"    let mut {local} = {expression[1]};\n"
                       f"    if {s}.{counter} % 2 == 0 {{\n"
                       f"        {local}.{member} = {paint(op['even'])};\n"
                       f"    }} else {{\n"
                       f"        {local}.{member} = {paint(op['odd'])};\n"
                       f"    }}\n"
                       f"    return {local};\n"
                       f"}}\n")
        base = self.request["frame"]["base"]["ir_hash"]
        self.submit("patch", f"patch {cell} base #{base} {{\n{replacement}}}\n")

    def scale_volume(self, op):
        if self.request["scope"] != "shared":
            raise refuse("scope_mismatch")
        divisor = op["divisor"]
        if not isinstance(divisor, int) or divisor < 1 or divisor > 32767:
            raise unsupported("divisor")
        writers = [name for name in self.code.callers("zorn_sound_write")]
        places = set()
        for name in writers:
            text = self.code.function(name)
            _, params, _ = signature(text)
            types = dict(params)
            for param, field in re.findall(r"zorn_sound_write\([^,]+, in (\w+)\.(\w+),", text):
                places.add((types.get(param), field))
        _, state = self.state_type()
        if len(places) != 1 or next(iter(places))[0] != state:
            raise unsupported("no unique live PCM buffer")
        place = f"state.{next(iter(places))[1]}"
        if self.broker.result("state", path=place[6:], limit=0)["type"] != "Bytes":
            raise unsupported("PCM buffer is not bytes")
        # The sound import consumes signed 16-bit little-endian samples.
        self.submit("exec", f"""assert bytes_len(in {place}) % 2usize == 0usize;
for i in 0usize..(bytes_len(in {place}) / 2usize) {{
    let lo = cast<u16>(bytes_get(in {place}, i * 2usize));
    let hi = cast<u16>(bytes_get(in {place}, i * 2usize + 1usize));
    let sample = truncate<i16>(lo | (hi << 8u32));
    let scaled = truncate<u16>(sample / {divisor}i16);
    bytes_set(inout {place}, i * 2usize, truncate<u8>(scaled));
    bytes_set(inout {place}, i * 2usize + 1usize, truncate<u8>(scaled >> 8u32));
}}
""")

    def step_multiplier(self, op):
        if self.request["scope"] != "rule":
            raise refuse("scope_mismatch")
        tiles = op["tiles"]
        if not isinstance(tiles, int) or not 1 <= tiles <= 16 or op.get("stop_at_walls") is not True:
            raise unsupported("only whole tiles with the existing per-tile checks")
        handlers = self.code.callers("zorn_window_next")
        bounds = set()
        for handler in handlers:
            for callee in self.code.callees(handler):
                text = self.code.function(callee)
                for loop in re.finditer(r"for \w+ in 0i64\.\.([\w.]+)\(\) \{", text):
                    body = block(text, loop.start())
                    # One tile per iteration, with an early stop before each move.
                    if re.search(r"\+ dx\b", body) and re.search(r"\+ dy\b", body) and "return;" in body:
                        bounds.add(loop[1])
        if len(bounds) != 1:
            raise unsupported("no unique per-press movement bound")
        bound = bounds.pop()
        text = self.code.function(bound)
        if not re.fullmatch(rf"fn {re.escape(bound)}\(\) -> i64 \{{\s*return \d+(?:i64)?;\s*\}}\s*", text):
            raise unsupported("movement bound is not a constant")
        cell, _ = self.state_type()
        base = self.request["frame"]["base"]["ir_hash"]
        replacement = f"fn {bound}() -> i64 {{\n    return {tiles};\n}}\n"
        self.submit("patch", f"patch {cell} base #{base} {{\n{replacement}}}\n")

    def submit(self, tool, text):
        reply = self.broker.ask(tool, text=text)
        if reply.get("ok"):
            raise Outcome("ok", tool)
        code = (reply.get("error") or {}).get("code", "")
        if code in STALE:
            raise refuse("stale_base")
        if code == "TRAP_ASSERT" or "assert" in json.dumps(reply.get("error")).lower():
            raise refuse("stale_selection")
        raise Outcome("error", f"{tool}: {code}")

    def run(self):
        op = self.request["operation"]
        handler = {"set_color": self.set_color, "alternate_color": self.alternate_color,
                   "scale_volume": self.scale_volume, "step_multiplier": self.step_multiplier}.get(op["kind"])
        self.pinned()
        if handler is None:
            raise unsupported(f"no deterministic transform for {op['kind']}")
        handler(op)
        raise Outcome("error", "no edit submitted")


def main():
    hello = json.loads(sys.stdin.readline())
    broker = Broker()
    try:
        Resolver(broker, hello["request"], hello["grant"]).run()
    except Outcome as done:
        outcome, reason = done.outcome, done.reason
    except (KeyError, ValueError, TypeError, IndexError) as error:
        outcome, reason = "error", f"{type(error).__name__}: {error}"
    print(json.dumps({"outcome": outcome, "reason": reason, "retries": broker.retries}), flush=True)


if __name__ == "__main__":
    main()
