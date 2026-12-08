"""Small, model-free editor for typed scene requests.

It gets one request on stdin and may read the entire live source and submit one
verified edit through the broker. Its filesystem has no checkout or grader.
"""

import json
import re
import sys


class Unsupported(Exception):
    pass


def one(candidates):
    if len(candidates) != 1:
        raise Unsupported(f"source search found {len(candidates)} matching sites")
    return candidates[0]


def exchange(**request):
    print(json.dumps(request), flush=True)
    return json.loads(sys.stdin.readline())


def functions(source):
    return {match[1]: match[0] for match in re.finditer(
        r"^fn ([\w.:]+)\([^\n]*\{\n[\s\S]*?^\}", source, re.M)}


def appearance(definitions, change):
    # Recover RGB channel variables from a packed pixel write. Find an exclusive
    # arm that assigns the observed colour, using the zero component defaults.
    candidates = []
    observed = tuple(bytes.fromhex(change["from"]))
    shades = [tuple(bytes.fromhex(change[key])) for key in ("even", "odd") if key in change]
    for name, body in definitions.items():
        writes = re.search(
            r"bytes_set\(inout (\w+\.\w+), ([^,]+), (\w+)\);\n"
            r"\s*bytes_set\(inout \1, \2 \+ 1(?:usize)?, (\w+)\);\n"
            r"\s*bytes_set\(inout \1, \2 \+ 2(?:usize)?, (\w+)\);", body)
        if not writes:
            continue
        channels = writes.groups()[2:]
        if not all(re.search(rf"let mut {c}(?:: u8)? = 0(?:u8)?;", body) for c in channels):
            continue
        for arm in re.finditer(r"(?m)^( +)\} else if [^\n]+ \{\n((?: +\w+ = \d+(?:u8)?;\n)+)", body):
            values = {var: int(value) for var, value in re.findall(r"(\w+) = (\d+)(?:u8)?;", arm[2])}
            if values.keys() <= set(channels) and tuple(values.get(c, 0) for c in channels) == observed:
                candidates.append((name, body, arm, channels))
    name, body, arm, channels = one(candidates)
    indent = arm[1] + "    "

    def assignments(rgb, prefix):
        return "".join(f"{prefix}{channel} = {value}u8;\n" for channel, value in zip(channels, rgb))

    replacement = assignments(shades[0], indent)
    if len(shades) == 2:
        # The score strip compares its tile coordinate to a numeric field on the
        # same state used for pixels. Resolve that field from the strip branch.
        score = one(re.findall(r"<= cast<usize>\((\w+\.\w+)\)", body))
        replacement = (f"{indent}if {score} % 2 == 0 {{\n" + assignments(shades[0], indent + "    ")
                       + f"{indent}}} else {{\n" + assignments(shades[1], indent + "    ")
                       + f"{indent}}}\n")
    return body[:arm.start(2)] + replacement + body[arm.end(2):]


def movement(definitions, change):
    if not change["stop_at_walls"]:
        raise Unsupported("only the existing collision checks can be retained")
    candidates = []
    # Find a counted movement loop with a named bound and a per-iteration
    # early return. A candidate bound must be a pure constant-return helper.
    for body in definitions.values():
        for loop in re.finditer(r"for \w+ in 0(?:i64)?\.\.(\w+)\(\) \{\n([\s\S]*?)^    \}", body, re.M):
            if "return;" in loop[2] and len(re.findall(r"\w+\.\w+\.\w+ = ", loop[2])) >= 2:
                target = definitions.get(loop[1], "")
                if re.fullmatch(r"fn \w+\(\) -> i64 \{\n    return \d+(?:i64)?;\n\}", target):
                    candidates.append(target)
    target = one(candidates)
    return re.sub(r"return \d+(?:i64)?;", f"return {int(change['tiles_per_press'])}i64;", target)


def pcm_edit(source, change):
    if set(change) != {"amplitude_divisor"}:
        raise Unsupported("only volume edits of the existing PCM buffer are available")
    # The sound platform import consumes signed 16-bit little-endian stereo.
    # Derive the live buffer from the sink call, then scale each channel sample
    # in place through a verified transaction.
    field = one(sorted(set(re.findall(r"zorn_sound_write\([^,]+, in \w+\.(\w+),", source))))
    place = f"state.{field}"
    divisor = int(change["amplitude_divisor"])
    return f"""assert bytes_len(in {place}) % 2usize == 0usize;
for i in 0usize..(bytes_len(in {place}) / 2usize) {{
    let lo = cast<u16>(bytes_get(in {place}, i * 2usize));
    let hi = cast<u16>(bytes_get(in {place}, i * 2usize + 1usize));
    let sample = truncate<i16>(lo | (hi << 8u32));
    let scaled = truncate<u16>(sample / {divisor}i16);
    bytes_set(inout {place}, i * 2usize, truncate<u8>(scaled));
    bytes_set(inout {place}, i * 2usize + 1usize, truncate<u8>(scaled >> 8u32));
}}
"""


def main():
    request = json.loads(sys.stdin.readline())
    if request.get("window") == "outside_scene":
        return "refused"
    selection = request.get("appearance", {}).get("sample", [])
    if selection and isinstance(selection[0], list):
        return "ambiguous"
    live = exchange(tool="source")["result"]
    try:
        source = live["text"]
        if "pickup_sound" in request:
            operation = "exec"
            edit = pcm_edit(source, request["pickup_sound"])
        else:
            operation = "patch"
            cell = one(re.findall(r"(?m)^cell (\w+) \{", source))
            definitions = functions(source)
            if "appearance" in request:
                replacement = appearance(definitions, request["appearance"])
            elif "movement" in request:
                replacement = movement(definitions, request["movement"])
            else:
                raise Unsupported("no editor for this requested behavior")
            edit = f"patch {cell} base #{live['ir_hash']} {{\n{replacement}\n}}\n"
        return exchange(tool=operation, text=edit)["outcome"]
    except Unsupported as exc:
        exchange(tool="unsupported", reason=str(exc))
        return "unsupported"


if __name__ == "__main__":
    print(json.dumps({"outcome": main()}), flush=True)
