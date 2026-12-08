"""Deterministic structured documents and an AST-based serialization oracle."""

MIB = 1024 * 1024
FORMATS = ("toml", "yaml", "xml", "sexp")
DEPTH = 32


def quote(text, fmt):
    if fmt == "xml":
        return (text.replace("&", "&amp;").replace("<", "&lt;")
                .replace(">", "&gt;"))
    return ('"' + text.replace("\\", "\\\\").replace('"', '\\"')
            .replace("\n", "\\n").replace("\t", "\\t")
            .replace("\r", "\\r") + '"')


def encode(node, fmt, canonical=True):
    """Render a nested Python list/string AST, independently of the parsers."""
    if isinstance(node, str):
        text = quote(node, fmt)
        return "<string>" + text + "</string>" if fmt == "xml" else text
    children = [encode(child, fmt, canonical) for child in node]
    if fmt == "xml":
        gap = "" if canonical else " \n"
        return "<array>" + gap + gap.join(children) + gap + "</array>"
    if fmt == "sexp":
        return "(" + (" " if canonical else "  ").join(children) + ")"
    gap = "," if canonical else ", \n"
    return "[" + gap.join(children) + "]"


def document(node, fmt, canonical=True):
    body = encode(node, fmt, canonical)
    if fmt == "toml":
        body = ("value=" if canonical else "value = ") + body
    return (body + "\n").encode("ascii")


def corpus(fmt, size):
    """Return exact-size input and canonical outputs for a deeply nested AST.

    The final short string fills the remaining bytes; the bulk of the input is
    varied nested records, rather than whitespace or a single long scalar.
    """
    if fmt not in FORMATS:
        raise ValueError(fmt)
    open_token, close_token, sep = {
        "toml": ("[", "]", ", \n"),
        "yaml": ("[", "]", ", \n"),
        "xml": ("<array> \n", " \n</array>", " \n"),
        "sexp": ("(", ")", "  "),
    }[fmt]
    prefix = ("value = " if fmt == "toml" else "") + open_token * DEPTH
    suffix = close_token * DEPTH + "\n"
    filler_empty = encode("", fmt, False)
    remaining = size - len(prefix) - len(suffix) - len(filler_empty)
    if remaining < 0:
        raise ValueError("size is too small for the nesting")
    records = []
    rendered = []
    index = 0
    while True:
        # ASCII is deliberate: the supported format subset and the text bytes
        # are the same in every language, including Java and JavaScript.
        text = f"{index:08x}|<&>\\\"|" + "abcdefghijklmnopqrstuvwxyz0123456789" * 12
        item = [text, ["line\n\t" + text[::-1], "tail&<>"], []]
        chunk = encode(item, fmt, False)
        cost = len(chunk) + len(sep)
        if cost > remaining:
            break
        records.append(item)
        rendered.append(chunk)
        remaining -= cost
        index += 1
    filler = "x" * remaining
    records.append(filler)
    rendered.append(encode(filler, fmt, False))
    data = (prefix + sep.join(rendered) + suffix).encode("ascii")
    if len(data) != size:
        raise AssertionError((fmt, size, len(data)))
    root = records
    for _ in range(DEPTH - 1):
        root = [root]
    return data, document(root, fmt), document(root, "sexp")
