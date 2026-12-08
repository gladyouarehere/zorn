"""Deterministic generator and oracle for identical small (50 LOC) and medium (2,000 LOC) programs."""

from dataclasses import dataclass
import hashlib
import json
from pathlib import Path

MASK64 = (1 << 64) - 1
DEFAULT_SEED = 42


@dataclass(frozen=True)
class ProgramSpec:
    name: str
    target_loc: int
    counts: tuple[int, ...]
    extra: int
    edited_module: int
    edited_function: int

    @property
    def multi_module(self) -> bool:
        return len(self.counts) > 1

    @property
    def function_count(self) -> int:
        return sum(self.counts)

    @property
    def step_count(self) -> int:
        return sum(self.counts) + (len(self.counts) - 1 if self.multi_module else 0)


def params(module_idx: int, fn_idx: int) -> tuple[int, int, int, int, int]:
    k = module_idx * 31 + fn_idx
    add = 3 + (k % 17)
    factor = 5 + 2 * (k % 11)
    mask = 1 << (k % 5)
    yes = 7 + (k % 13)
    no = 11 + (k % 19)
    return add, factor, mask, yes, no


def _apply_step(v: int, module_idx: int, fn_idx: int, extra: int, edited: bool) -> int:
    add, factor, mask, yes, no = params(module_idx, fn_idx)
    if edited:
        add += 1
    v = (v + add) & MASK64
    v = (v * factor) & MASK64
    if extra:
        v = (v + extra) & MASK64
    if (v & mask) == 0:
        return (v + yes) & MASK64
    return v ^ no


def expected_value(spec: ProgramSpec, seed: int = DEFAULT_SEED, edited: bool = False) -> int:
    """Independent reference oracle for any ProgramSpec, seed, and edit state."""
    v = seed & MASK64
    if not spec.multi_module:
        for j in range(spec.counts[0]):
            is_edited = edited and (0, j) == (spec.edited_module, spec.edited_function)
            v = _apply_step(v, 0, j, spec.extra if j == 0 else 0, is_edited)
    else:
        for i, count in enumerate(spec.counts):
            if i > 0:
                prev_edited = edited and (i - 1, 0) == (spec.edited_module, spec.edited_function)
                prev_extra = spec.extra if (i - 1) == 0 else 0
                v = _apply_step(v, i - 1, 0, prev_extra, prev_edited)
            for j in range(count):
                is_edited = edited and (i, j) == (spec.edited_module, spec.edited_function)
                extra = spec.extra if (i, j) == (0, 0) else 0
                v = _apply_step(v, i, j, extra, is_edited)
    return (v + spec.step_count) & MASK64


def _zorn_small_sources(counts: tuple[int, ...], edited: bool) -> dict[str, list[str]]:
    lines = [
        "struct State { value: u64, steps: u64 }",
        "fn parse_u64(in raw: Bytes) -> u64 {",
        "    let mut acc = 0u64;",
        "    for i in 0..bytes_len(in raw) {",
        "        let b = bytes_get(in raw, i);",
        "        if b >= 48u8 && b <= 57u8 { acc = wrapping_add(wrapping_mul(acc, 10u64), cast<u64>(b - 48u8)); }",
        "    }",
        "    return acc;",
        "}",
        "fn format_u64(n: u64) -> String {",
        '    if n == 0u64 { return string_from("0"); }',
        "    let mut digits = [0u32; 20];",
        "    let mut len = 0usize;",
        "    let mut v = n;",
        "    while v > 0u64 { digits[len] = cast<u32>(v % 10u64) + 48u32; len += 1usize; v /= 10u64; }",
        "    let mut s = string_new();",
        "    while len > 0usize { len -= 1usize; string_push_char(inout s, digits[len]); }",
        "    return move s;",
        "}",
    ]
    for j in range(counts[0]):
        add, factor, mask, yes, no = params(0, j)
        if edited and j == 0:
            add += 1
        lines += [
            f"fn work_{j}(x: u64) -> u64 {{",
            f"    let mut v = wrapping_add(x, {add}u64);",
            f"    v = wrapping_mul(v, {factor}u64);",
            f"    if (v & {mask}u64) == 0u64 {{ v = wrapping_add(v, {yes}u64); }} else {{ v = v ^ {no}u64; }}",
            "    return v;",
            "}",
        ]
    call_chain = "st.value"
    for j in range(counts[0]):
        call_chain = f"work_{j}({call_chain})"
    lines += [
        f"let mut seed = {DEFAULT_SEED}u64;",
        "if arg_count() > 0usize { let raw = arg(0usize); seed = parse_u64(in raw); }",
        "let mut st = State { value: seed, steps: 0u64 };",
        f"st.value = {call_chain};",
        f"st.steps = wrapping_add(st.steps, {counts[0]}u64);",
        "let out = format_u64(wrapping_add(st.value, st.steps));",
        "println(in out);",
    ]
    return {"main.zorn": lines}


def _zorn_medium_sources(counts: tuple[int, ...], extra: int, edited: bool) -> dict[str, list[str]]:
    edited_mod = len(counts) - 1
    total_steps = sum(counts) + len(counts) - 1
    root = [*(f"import m{i};" for i in range(len(counts)))]
    root += [
        "struct State { value: u64, steps: u64 }",
        "fn parse_u64(in raw: Bytes) -> u64 {",
        "    let mut acc = 0u64;",
        "    for i in 0..bytes_len(in raw) {",
        "        let b = bytes_get(in raw, i);",
        "        if b >= 48u8 && b <= 57u8 {",
        "            acc = wrapping_add(wrapping_mul(acc, 10u64), cast<u64>(b - 48u8));",
        "        }",
        "    }",
        "    return acc;",
        "}",
        "fn format_u64(n: u64) -> String {",
        '    if n == 0u64 { return string_from("0"); }',
        "    let mut digits = [0u32; 20];",
        "    let mut len = 0usize;",
        "    let mut v = n;",
        "    while v > 0u64 {",
        "        digits[len] = cast<u32>(v % 10u64) + 48u32;",
        "        len += 1usize;",
        "        v /= 10u64;",
        "    }",
        "    let mut s = string_new();",
        "    while len > 0usize {",
        "        len -= 1usize;",
        "        string_push_char(inout s, digits[len]);",
        "    }",
        "    return move s;",
        "}",
        f"let mut seed = {DEFAULT_SEED}u64;",
        "if arg_count() > 0usize {",
        "    let raw = arg(0usize);",
        "    seed = parse_u64(in raw);",
        "}",
        "let mut st = State { value: seed, steps: 0u64 };",
    ]
    root += [f"st.value = m{i}::run(st.value);" for i in range(len(counts))]
    root += [
        f"st.steps = wrapping_add(st.steps, {total_steps}u64);",
        "let out = format_u64(wrapping_add(st.value, st.steps));",
        "println(in out);",
    ]
    files: dict[str, list[str]] = {"root.zorn": root}
    for i, count in enumerate(counts):
        lines = [f"import m{i - 1};"] if i > 0 else []
        for j in range(count):
            add, factor, mask, yes, no = params(i, j)
            if edited and (i, j) == (edited_mod, 0):
                add += 1
            e = extra if (i, j) == (0, 0) else 0
            lines += [
                f"pub fn work_{j}(x: u64) -> u64 {{",
                "    let mut v = x;",
                f"    v = wrapping_add(v, {add}u64);",
                f"    v = wrapping_mul(v, {factor}u64);",
                *(["    v = wrapping_add(v, 1u64);"] * e),
                f"    if (v & {mask}u64) == 0u64 {{",
                f"        v = wrapping_add(v, {yes}u64);",
                "    } else {",
                f"        v = v ^ {no}u64;",
                "    }",
                "    return v;",
                "}",
            ]
        lines += ["pub fn run(x: u64) -> u64 {", "    let mut v = x;"]
        if i > 0:
            lines.append(f"    v = m{i - 1}::work_0(v);")
        lines += [f"    v = work_{j}(v);" for j in range(count)]
        lines += ["    return v;", "}"]
        files[f"m{i}.zorn"] = lines
    return files


def _build_medium_spec(target_loc: int = 2000, module_count: int = 8) -> ProgramSpec:
    total_fns = max(module_count, target_loc // 10)
    while True:
        counts = tuple(total_fns // module_count + (1 if i < total_fns % module_count else 0) for i in range(module_count))
        lines = sum(len(v) for v in _zorn_medium_sources(counts, 0, False).values())
        if lines <= target_loc:
            return ProgramSpec(
                name="medium",
                target_loc=target_loc,
                counts=counts,
                extra=target_loc - lines,
                edited_module=module_count - 1,
                edited_function=0,
            )
        total_fns -= 1
        if total_fns < module_count:
            raise ValueError(f"cannot fit medium spec into {target_loc} LOC")


SMALL_SPEC = ProgramSpec(
    name="small",
    target_loc=50,
    counts=(4,),
    extra=0,
    edited_module=0,
    edited_function=0,
)
MEDIUM_SPEC = _build_medium_spec(2000, 8)
SPECS = {"small": SMALL_SPEC, "medium": MEDIUM_SPEC}


def zorn_sources(spec: ProgramSpec, edited: bool = False) -> dict[str, list[str]]:
    if not spec.multi_module:
        return _zorn_small_sources(spec.counts, edited)
    return _zorn_medium_sources(spec.counts, spec.extra, edited)


def c_sources(spec: ProgramSpec, edited: bool = False) -> dict[str, list[str]]:
    if not spec.multi_module:
        lines = [
            "#include <stdint.h>",
            "#include <stdio.h>",
            "#include <stdlib.h>",
            "typedef struct { uint64_t value; uint64_t steps; } State;",
        ]
        for j in range(spec.counts[0]):
            add, factor, mask, yes, no = params(0, j)
            if edited and j == 0:
                add += 1
            lines += [
                f"static uint64_t work_{j}(uint64_t x) {{",
                f"    uint64_t v = x + UINT64_C({add});",
                f"    v = v * UINT64_C({factor});",
                f"    if ((v & UINT64_C({mask})) == 0) {{",
                f"        v = v + UINT64_C({yes});",
                "    } else {",
                f"        v = v ^ UINT64_C({no});",
                "    }",
                "    return v;",
                "}",
            ]
        lines += [
            "int main(int argc, char **argv) {",
            f"    uint64_t seed = UINT64_C({DEFAULT_SEED});",
            "    if (argc > 1) { seed = (uint64_t)strtoull(argv[1], NULL, 10); }",
            "    State st = { seed, 0 };",
            *[f"    st.value = work_{j}(st.value);" for j in range(spec.counts[0])],
            f"    st.steps += UINT64_C({spec.step_count});",
            '    printf("%llu\\n", (unsigned long long)(st.value + st.steps));',
            "    return 0;",
            "}",
        ]
        return {"main.c": lines}

    files: dict[str, list[str]] = {
        "workload.h": [
            "#ifndef WORKLOAD_H",
            "#define WORKLOAD_H",
            "#include <stdint.h>",
            *[f"uint64_t m{i}_work_0(uint64_t x); uint64_t m{i}_run(uint64_t x);" for i in range(len(spec.counts))],
            "#endif",
        ],
    }
    for i, count in enumerate(spec.counts):
        lines = ['#include "workload.h"']
        for j in range(count):
            add, factor, mask, yes, no = params(i, j)
            if edited and (i, j) == (spec.edited_module, spec.edited_function):
                add += 1
            e = spec.extra if (i, j) == (0, 0) else 0
            qual = "" if j == 0 else "static "
            lines += [
                f"{qual}uint64_t m{i}_work_{j}(uint64_t x) {{",
                "    uint64_t v = x;",
                f"    v += UINT64_C({add});",
                f"    v *= UINT64_C({factor});",
                *(["    v += UINT64_C(1);"] * e),
                f"    if ((v & UINT64_C({mask})) == 0) {{",
                f"        v += UINT64_C({yes});",
                "    } else {",
                f"        v ^= UINT64_C({no});",
                "    }",
                "    return v;",
                "}",
            ]
        lines += [f"uint64_t m{i}_run(uint64_t x) {{", "    uint64_t v = x;"]
        if i > 0:
            lines.append(f"    v = m{i - 1}_work_0(v);")
        lines += [f"    v = m{i}_work_{j}(v);" for j in range(count)]
        lines += ["    return v;", "}"]
        files[f"m{i}.c"] = lines
    files["main.c"] = [
        "#include <stdio.h>",
        "#include <stdlib.h>",
        '#include "workload.h"',
        "typedef struct { uint64_t value; uint64_t steps; } State;",
        "int main(int argc, char **argv) {",
        f"    uint64_t seed = UINT64_C({DEFAULT_SEED});",
        "    if (argc > 1) { seed = (uint64_t)strtoull(argv[1], NULL, 10); }",
        "    State st = { seed, 0 };",
        *[f"    st.value = m{i}_run(st.value);" for i in range(len(spec.counts))],
        f"    st.steps += UINT64_C({spec.step_count});",
        '    printf("%llu\\n", (unsigned long long)(st.value + st.steps));',
        "    return 0;",
        "}",
    ]
    return files


def cpp_sources(spec: ProgramSpec, edited: bool = False) -> dict[str, list[str]]:
    if not spec.multi_module:
        lines = [
            "#include <cstdint>",
            "#include <iostream>",
            "#include <string>",
            "struct State { std::uint64_t value; std::uint64_t steps; };",
        ]
        for j in range(spec.counts[0]):
            add, factor, mask, yes, no = params(0, j)
            if edited and j == 0:
                add += 1
            lines += [
                f"static std::uint64_t work_{j}(std::uint64_t x) {{",
                f"    std::uint64_t v = x + UINT64_C({add});",
                f"    v = v * UINT64_C({factor});",
                f"    if ((v & UINT64_C({mask})) == 0) {{",
                f"        v = v + UINT64_C({yes});",
                "    } else {",
                f"        v = v ^ UINT64_C({no});",
                "    }",
                "    return v;",
                "}",
            ]
        lines += [
            "int main(int argc, char **argv) {",
            f"    std::uint64_t seed = UINT64_C({DEFAULT_SEED});",
            "    if (argc > 1) { seed = std::stoull(argv[1]); }",
            "    State st{ seed, 0 };",
            *[f"    st.value = work_{j}(st.value);" for j in range(spec.counts[0])],
            f"    st.steps += UINT64_C({spec.step_count});",
            "    std::cout << (st.value + st.steps) << '\\n';",
            "    return 0;",
            "}",
        ]
        return {"main.cpp": lines}

    files: dict[str, list[str]] = {
        "workload.hpp": [
            "#ifndef WORKLOAD_HPP",
            "#define WORKLOAD_HPP",
            "#include <cstdint>",
            *[f"std::uint64_t m{i}_work_0(std::uint64_t x); std::uint64_t m{i}_run(std::uint64_t x);" for i in range(len(spec.counts))],
            "#endif",
        ],
    }
    for i, count in enumerate(spec.counts):
        lines = ['#include "workload.hpp"']
        for j in range(count):
            add, factor, mask, yes, no = params(i, j)
            if edited and (i, j) == (spec.edited_module, spec.edited_function):
                add += 1
            e = spec.extra if (i, j) == (0, 0) else 0
            qual = "" if j == 0 else "static "
            lines += [
                f"{qual}std::uint64_t m{i}_work_{j}(std::uint64_t x) {{",
                "    std::uint64_t v = x;",
                f"    v += UINT64_C({add});",
                f"    v *= UINT64_C({factor});",
                *(["    v += UINT64_C(1);"] * e),
                f"    if ((v & UINT64_C({mask})) == 0) {{",
                f"        v += UINT64_C({yes});",
                "    } else {",
                f"        v ^= UINT64_C({no});",
                "    }",
                "    return v;",
                "}",
            ]
        lines += [f"std::uint64_t m{i}_run(std::uint64_t x) {{", "    std::uint64_t v = x;"]
        if i > 0:
            lines.append(f"    v = m{i - 1}_work_0(v);")
        lines += [f"    v = m{i}_work_{j}(v);" for j in range(count)]
        lines += ["    return v;", "}"]
        files[f"m{i}.cpp"] = lines
    files["main.cpp"] = [
        "#include <iostream>",
        "#include <string>",
        '#include "workload.hpp"',
        "struct State { std::uint64_t value; std::uint64_t steps; };",
        "int main(int argc, char **argv) {",
        f"    std::uint64_t seed = UINT64_C({DEFAULT_SEED});",
        "    if (argc > 1) { seed = std::stoull(argv[1]); }",
        "    State st{ seed, 0 };",
        *[f"    st.value = m{i}_run(st.value);" for i in range(len(spec.counts))],
        f"    st.steps += UINT64_C({spec.step_count});",
        "    std::cout << (st.value + st.steps) << '\\n';",
        "    return 0;",
        "}",
    ]
    return files


def rust_sources(spec: ProgramSpec, edited: bool = False) -> dict[str, list[str]]:
    if not spec.multi_module:
        lines = [
            "struct State { value: u64, steps: u64 }",
        ]
        for j in range(spec.counts[0]):
            add, factor, mask, yes, no = params(0, j)
            if edited and j == 0:
                add += 1
            lines += [
                f"fn work_{j}(x: u64) -> u64 {{",
                f"    let mut v = x.wrapping_add({add});",
                f"    v = v.wrapping_mul({factor});",
                f"    if (v & {mask}) == 0 {{",
                f"        v = v.wrapping_add({yes});",
                "    } else {",
                f"        v ^= {no};",
                "    }",
                "    v",
                "}",
            ]
        lines += [
            "fn main() {",
            f"    let seed = std::env::args().nth(1).map(|s| s.parse::<u64>().unwrap()).unwrap_or({DEFAULT_SEED});",
            "    let mut st = State { value: seed, steps: 0 };",
            *[f"    st.value = work_{j}(st.value);" for j in range(spec.counts[0])],
            f"    st.steps = st.steps.wrapping_add({spec.step_count});",
            '    println!("{}", st.value.wrapping_add(st.steps));',
            "}",
        ]
        return {"main.rs": lines}

    files: dict[str, list[str]] = {}
    for i, count in enumerate(spec.counts):
        lines: list[str] = []
        for j in range(count):
            add, factor, mask, yes, no = params(i, j)
            if edited and (i, j) == (spec.edited_module, spec.edited_function):
                add += 1
            e = spec.extra if (i, j) == (0, 0) else 0
            vis = "pub " if j == 0 else ""
            lines += [
                f"{vis}fn work_{j}(x: u64) -> u64 {{",
                "    let mut v = x;",
                f"    v = v.wrapping_add({add});",
                f"    v = v.wrapping_mul({factor});",
                *(["    v = v.wrapping_add(1);"] * e),
                f"    if (v & {mask}) == 0 {{",
                f"        v = v.wrapping_add({yes});",
                "    } else {",
                f"        v ^= {no};",
                "    }",
                "    v",
                "}",
            ]
        lines += ["pub fn run(x: u64) -> u64 {", "    let mut v = x;"]
        if i > 0:
            lines.append(f"    v = crate::m{i - 1}::work_0(v);")
        lines += [f"    v = work_{j}(v);" for j in range(count)]
        lines += ["    v", "}"]
        files[f"m{i}.rs"] = lines
    files["main.rs"] = [
        *[f"mod m{i};" for i in range(len(spec.counts))],
        "struct State { value: u64, steps: u64 }",
        "fn main() {",
        f"    let seed = std::env::args().nth(1).map(|s| s.parse::<u64>().unwrap()).unwrap_or({DEFAULT_SEED});",
        "    let mut st = State { value: seed, steps: 0 };",
        *[f"    st.value = m{i}::run(st.value);" for i in range(len(spec.counts))],
        f"    st.steps = st.steps.wrapping_add({spec.step_count});",
        '    println!("{}", st.value.wrapping_add(st.steps));',
        "}",
    ]
    return files


def go_sources(spec: ProgramSpec, edited: bool = False, module_name: str = "bench/workload") -> dict[str, list[str]]:
    files: dict[str, list[str]] = {"go.mod": [f"module {module_name}", "go 1.21"]}
    if not spec.multi_module:
        lines = [
            "package main",
            'import ("fmt"; "os"; "strconv")',
            "type State struct { value uint64; steps uint64 }",
        ]
        for j in range(spec.counts[0]):
            add, factor, mask, yes, no = params(0, j)
            if edited and j == 0:
                add += 1
            lines += [
                f"func work_{j}(x uint64) uint64 {{",
                f"    v := x + {add}",
                f"    v = v * {factor}",
                f"    if (v & {mask}) == 0 {{",
                f"        v = v + {yes}",
                "    } else {",
                f"        v = v ^ {no}",
                "    }",
                "    return v",
                "}",
            ]
        lines += [
            "func main() {",
            f"    var seed uint64 = {DEFAULT_SEED}",
            "    if len(os.Args) > 1 {",
            "        parsed, err := strconv.ParseUint(os.Args[1], 10, 64)",
            "        if err != nil { panic(err) }",
            "        seed = parsed",
            "    }",
            "    st := State{value: seed, steps: 0}",
            *[f"    st.value = work_{j}(st.value)" for j in range(spec.counts[0])],
            f"    st.steps += {spec.step_count}",
            "    fmt.Println(st.value + st.steps)",
            "}",
        ]
        files["main.go"] = lines
        return files

    for i, count in enumerate(spec.counts):
        lines = [f"package m{i}"]
        if i > 0:
            lines.append(f'import "{module_name}/m{i - 1}"')
        for j in range(count):
            add, factor, mask, yes, no = params(i, j)
            if edited and (i, j) == (spec.edited_module, spec.edited_function):
                add += 1
            e = spec.extra if (i, j) == (0, 0) else 0
            name = "Work0" if j == 0 else f"work_{j}"
            lines += [
                f"func {name}(x uint64) uint64 {{",
                "    v := x",
                f"    v += {add}",
                f"    v *= {factor}",
                *(["    v += 1"] * e),
                f"    if (v & {mask}) == 0 {{",
                f"        v += {yes}",
                "    } else {",
                f"        v ^= {no}",
                "    }",
                "    return v",
                "}",
            ]
        lines += ["func Run(x uint64) uint64 {", "    v := x"]
        if i > 0:
            lines.append(f"    v = m{i - 1}.Work0(v)")
        for j in range(count):
            name = "Work0" if j == 0 else f"work_{j}"
            lines.append(f"    v = {name}(v)")
        lines += ["    return v", "}"]
        files[f"m{i}/m{i}.go"] = lines
    files["main.go"] = [
        "package main",
        "import (",
        '    "fmt"',
        '    "os"',
        '    "strconv"',
        *[f'    "{module_name}/m{i}"' for i in range(len(spec.counts))],
        ")",
        "type State struct { value uint64; steps uint64 }",
        "func main() {",
        f"    var seed uint64 = {DEFAULT_SEED}",
        "    if len(os.Args) > 1 {",
        "        parsed, err := strconv.ParseUint(os.Args[1], 10, 64)",
        "        if err != nil { panic(err) }",
        "        seed = parsed",
        "    }",
        "    st := State{value: seed, steps: 0}",
        *[f"    st.value = m{i}.Run(st.value)" for i in range(len(spec.counts))],
        f"    st.steps += {spec.step_count}",
        "    fmt.Println(st.value + st.steps)",
        "}",
    ]
    return files


def java_sources(spec: ProgramSpec, edited: bool = False) -> dict[str, list[str]]:
    if not spec.multi_module:
        lines = [
            "public final class Main {",
            "    static final class State { long value; long steps; State(long v, long s) { value = v; steps = s; } }",
        ]
        for j in range(spec.counts[0]):
            add, factor, mask, yes, no = params(0, j)
            if edited and j == 0:
                add += 1
            lines += [
                f"    static long work_{j}(long x) {{",
                f"        long v = x + {add}L;",
                f"        v = v * {factor}L;",
                f"        if ((v & {mask}L) == 0L) {{",
                f"            v = v + {yes}L;",
                "        } else {",
                f"            v = v ^ {no}L;",
                "        }",
                "        return v;",
                "    }",
            ]
        lines += [
            "    public static void main(String[] args) {",
            f"        long seed = args.length > 0 ? Long.parseUnsignedLong(args[0]) : {DEFAULT_SEED}L;",
            "        State st = new State(seed, 0L);",
            *[f"        st.value = work_{j}(st.value);" for j in range(spec.counts[0])],
            f"        st.steps += {spec.step_count}L;",
            "        System.out.println(Long.toUnsignedString(st.value + st.steps));",
            "    }",
            "}",
        ]
        return {"Main.java": lines}

    files: dict[str, list[str]] = {}
    for i, count in enumerate(spec.counts):
        lines = [f"final class Module{i} {{"]
        for j in range(count):
            add, factor, mask, yes, no = params(i, j)
            if edited and (i, j) == (spec.edited_module, spec.edited_function):
                add += 1
            e = spec.extra if (i, j) == (0, 0) else 0
            lines += [
                f"    static long work_{j}(long x) {{",
                "        long v = x;",
                f"        v += {add}L;",
                f"        v *= {factor}L;",
                *(["        v += 1L;"] * e),
                f"        if ((v & {mask}L) == 0L) {{",
                f"            v += {yes}L;",
                "        } else {",
                f"            v ^= {no}L;",
                "        }",
                "        return v;",
                "    }",
            ]
        lines += ["    static long run(long x) {", "        long v = x;"]
        if i > 0:
            lines.append(f"        v = Module{i - 1}.work_0(v);")
        lines += [f"        v = work_{j}(v);" for j in range(count)]
        lines += ["        return v;", "    }", "}"]
        files[f"Module{i}.java"] = lines
    files["Main.java"] = [
        "public final class Main {",
        "    static final class State { long value; long steps; State(long v, long s) { value = v; steps = s; } }",
        "    public static void main(String[] args) {",
        f"        long seed = args.length > 0 ? Long.parseUnsignedLong(args[0]) : {DEFAULT_SEED}L;",
        "        State st = new State(seed, 0L);",
        *[f"        st.value = Module{i}.run(st.value);" for i in range(len(spec.counts))],
        f"        st.steps += {spec.step_count}L;",
        "        System.out.println(Long.toUnsignedString(st.value + st.steps));",
        "    }",
        "}",
    ]
    return files


def zig_sources(spec: ProgramSpec, edited: bool = False) -> dict[str, list[str]]:
    if not spec.multi_module:
        lines = [
            'const std = @import("std");',
            "const State = struct { value: u64, steps: u64 };",
        ]
        for j in range(spec.counts[0]):
            add, factor, mask, yes, no = params(0, j)
            if edited and j == 0:
                add += 1
            lines += [
                f"fn work_{j}(x: u64) u64 {{",
                f"    var v: u64 = x +% {add};",
                f"    v = v *% {factor};",
                f"    if ((v & {mask}) == 0) {{",
                f"        v = v +% {yes};",
                "    } else {",
                f"        v = v ^ {no};",
                "    }",
                "    return v;",
                "}",
            ]
        lines += [
            "pub fn main(init: std.process.Init) !void {",
            "    var it = try init.minimal.args.iterateAllocator(init.gpa);",
            "    defer it.deinit();",
            "    _ = it.next();",
            f'    const arg = it.next() orelse "{DEFAULT_SEED}";',
            "    const seed = try std.fmt.parseInt(u64, arg, 10);",
            "    var st = State{ .value = seed, .steps = 0 };",
            *[f"    st.value = work_{j}(st.value);" for j in range(spec.counts[0])],
            f"    st.steps +%= {spec.step_count};",
            "    var buf: [64]u8 = undefined;",
            "    var w = std.Io.File.stdout().writer(init.io, &buf);",
            '    try w.interface.print("{d}\\n", .{st.value +% st.steps});',
            "    try w.interface.flush();",
            "}",
        ]
        return {"main.zig": lines}

    files: dict[str, list[str]] = {}
    for i, count in enumerate(spec.counts):
        lines = [f'const prev = @import("m{i - 1}.zig");'] if i > 0 else []
        for j in range(count):
            add, factor, mask, yes, no = params(i, j)
            if edited and (i, j) == (spec.edited_module, spec.edited_function):
                add += 1
            e = spec.extra if (i, j) == (0, 0) else 0
            pub = "pub " if j == 0 else ""
            lines += [
                f"{pub}fn work_{j}(x: u64) u64 {{",
                "    var v: u64 = x;",
                f"    v +%= {add};",
                f"    v *%= {factor};",
                *(["    v +%= 1;"] * e),
                f"    if ((v & {mask}) == 0) {{",
                f"        v +%= {yes};",
                "    } else {",
                f"        v ^= {no};",
                "    }",
                "    return v;",
                "}",
            ]
        lines += ["pub fn run(x: u64) u64 {", "    var v: u64 = x;"]
        if i > 0:
            lines.append("    v = prev.work_0(v);")
        lines += [f"    v = work_{j}(v);" for j in range(count)]
        lines += ["    return v;", "}"]
        files[f"m{i}.zig"] = lines
    files["main.zig"] = [
        'const std = @import("std");',
        *[f'const m{i} = @import("m{i}.zig");' for i in range(len(spec.counts))],
        "const State = struct { value: u64, steps: u64 };",
        "pub fn main(init: std.process.Init) !void {",
        "    var it = try init.minimal.args.iterateAllocator(init.gpa);",
        "    defer it.deinit();",
        "    _ = it.next();",
        f'    const arg = it.next() orelse "{DEFAULT_SEED}";',
        "    const seed = try std.fmt.parseInt(u64, arg, 10);",
        "    var st = State{ .value = seed, .steps = 0 };",
        *[f"    st.value = m{i}.run(st.value);" for i in range(len(spec.counts))],
        f"    st.steps +%= {spec.step_count};",
        "    var buf: [64]u8 = undefined;",
        "    var w = std.Io.File.stdout().writer(init.io, &buf);",
        '    try w.interface.print("{d}\\n", .{st.value +% st.steps});',
        "    try w.interface.flush();",
        "}",
    ]
    return files


def node_sources(spec: ProgramSpec, edited: bool = False) -> dict[str, list[str]]:
    if not spec.multi_module:
        lines = [
            "'use strict';",
            "const MASK = 0xffffffffffffffffn;",
        ]
        for j in range(spec.counts[0]):
            add, factor, mask, yes, no = params(0, j)
            if edited and j == 0:
                add += 1
            lines += [
                f"function work_{j}(x) {{",
                f"    let v = (x + {add}n) & MASK;",
                f"    v = (v * {factor}n) & MASK;",
                f"    if ((v & {mask}n) === 0n) {{",
                f"        v = (v + {yes}n) & MASK;",
                "    } else {",
                f"        v = v ^ {no}n;",
                "    }",
                "    return v;",
                "}",
            ]
        lines += [
            f"const seed = process.argv.length > 2 ? (BigInt(process.argv[2]) & MASK) : {DEFAULT_SEED}n;",
            "const st = { value: seed, steps: 0n };",
            *[f"st.value = work_{j}(st.value);" for j in range(spec.counts[0])],
            f"st.steps = (st.steps + {spec.step_count}n) & MASK;",
            "console.log(((st.value + st.steps) & MASK).toString());",
        ]
        return {"main.js": lines}

    files: dict[str, list[str]] = {}
    for i, count in enumerate(spec.counts):
        lines = ["'use strict';", "const MASK = 0xffffffffffffffffn;"]
        if i > 0:
            lines.append(f"const prev = require('./m{i - 1}.js');")
        for j in range(count):
            add, factor, mask, yes, no = params(i, j)
            if edited and (i, j) == (spec.edited_module, spec.edited_function):
                add += 1
            e = spec.extra if (i, j) == (0, 0) else 0
            lines += [
                f"function work_{j}(x) {{",
                "    let v = x;",
                f"    v = (v + {add}n) & MASK;",
                f"    v = (v * {factor}n) & MASK;",
                *(["    v = (v + 1n) & MASK;"] * e),
                f"    if ((v & {mask}n) === 0n) {{",
                f"        v = (v + {yes}n) & MASK;",
                "    } else {",
                f"        v = v ^ {no}n;",
                "    }",
                "    return v;",
                "}",
            ]
        lines += ["function run(x) {", "    let v = x;"]
        if i > 0:
            lines.append("    v = prev.work_0(v);")
        lines += [f"    v = work_{j}(v);" for j in range(count)]
        lines += ["    return v;", "}", "module.exports = { work_0, run };"]
        files[f"m{i}.js"] = lines
    files["main.js"] = [
        "'use strict';",
        "const MASK = 0xffffffffffffffffn;",
        *[f"const m{i} = require('./m{i}.js');" for i in range(len(spec.counts))],
        f"const seed = process.argv.length > 2 ? (BigInt(process.argv[2]) & MASK) : {DEFAULT_SEED}n;",
        "const st = { value: seed, steps: 0n };",
        *[f"st.value = m{i}.run(st.value);" for i in range(len(spec.counts))],
        f"st.steps = (st.steps + {spec.step_count}n) & MASK;",
        "console.log(((st.value + st.steps) & MASK).toString());",
    ]
    return files


def python_sources(spec: ProgramSpec, edited: bool = False) -> dict[str, list[str]]:
    if not spec.multi_module:
        lines = [
            "import sys",
            "MASK = 0xFFFFFFFFFFFFFFFF",
            "class State:",
            "    def __init__(self, value, steps):",
            "        self.value = value",
            "        self.steps = steps",
        ]
        for j in range(spec.counts[0]):
            add, factor, mask, yes, no = params(0, j)
            if edited and j == 0:
                add += 1
            lines += [
                f"def work_{j}(x):",
                f"    v = (x + {add}) & MASK",
                f"    v = (v * {factor}) & MASK",
                f"    if (v & {mask}) == 0:",
                f"        v = (v + {yes}) & MASK",
                "    else:",
                f"        v = v ^ {no}",
                "    return v",
            ]
        lines += [
            f"seed = (int(sys.argv[1]) & MASK) if len(sys.argv) > 1 else {DEFAULT_SEED}",
            "st = State(seed, 0)",
            *[f"st.value = work_{j}(st.value)" for j in range(spec.counts[0])],
            f"st.steps = (st.steps + {spec.step_count}) & MASK",
            "print((st.value + st.steps) & MASK)",
        ]
        return {"main.py": lines}

    files: dict[str, list[str]] = {}
    for i, count in enumerate(spec.counts):
        lines = ["MASK = 0xFFFFFFFFFFFFFFFF"]
        if i > 0:
            lines.append(f"import m{i - 1} as prev")
        for j in range(count):
            add, factor, mask, yes, no = params(i, j)
            if edited and (i, j) == (spec.edited_module, spec.edited_function):
                add += 1
            e = spec.extra if (i, j) == (0, 0) else 0
            lines += [
                f"def work_{j}(x):",
                "    v = x",
                f"    v = (v + {add}) & MASK",
                f"    v = (v * {factor}) & MASK",
                *(["    v = (v + 1) & MASK"] * e),
                f"    if (v & {mask}) == 0:",
                f"        v = (v + {yes}) & MASK",
                "    else:",
                f"        v = v ^ {no}",
                "    return v",
            ]
        lines += ["def run(x):", "    v = x"]
        if i > 0:
            lines.append("    v = prev.work_0(v)")
        lines += [f"    v = work_{j}(v)" for j in range(count)]
        lines += ["    return v"]
        files[f"m{i}.py"] = lines
    files["main.py"] = [
        "import sys",
        *[f"import m{i}" for i in range(len(spec.counts))],
        "MASK = 0xFFFFFFFFFFFFFFFF",
        "class State:",
        "    def __init__(self, value, steps):",
        "        self.value = value",
        "        self.steps = steps",
        f"seed = (int(sys.argv[1]) & MASK) if len(sys.argv) > 1 else {DEFAULT_SEED}",
        "st = State(seed, 0)",
        *[f"st.value = m{i}.run(st.value)" for i in range(len(spec.counts))],
        f"st.steps = (st.steps + {spec.step_count}) & MASK",
        "print((st.value + st.steps) & MASK)",
    ]
    return files


def write_files(directory: Path, files: dict[str, list[str]]) -> dict:
    """Write generated source files and return physical LOC, bytes, file count, and SHA-256."""
    directory.mkdir(parents=True, exist_ok=True)
    digest = hashlib.sha256()
    total_loc = 0
    total_bytes = 0
    code_files = 0
    for rel in sorted(files):
        text = "\n".join(files[rel]) + "\n"
        path = directory / rel
        path.parent.mkdir(parents=True, exist_ok=True)
        raw = text.encode("utf-8")
        path.write_bytes(raw)
        digest.update(rel.encode("utf-8") + b"\0" + raw)
        if not rel.endswith((".zornproj", "go.mod")):
            total_loc += len(files[rel])
            total_bytes += len(raw)
            code_files += 1
    return {
        "source_loc": total_loc,
        "source_bytes": total_bytes,
        "source_files": code_files,
        "source_sha256": digest.hexdigest(),
    }


def write_zorn(directory: Path, spec: ProgramSpec, edited: bool = False) -> tuple[Path, dict]:
    sources = zorn_sources(spec, edited=edited)
    meta = write_files(directory, sources)
    if not spec.multi_module:
        return directory / "main.zorn", meta
    manifests = []
    for i in range(len(spec.counts)):
        manifest: dict = {"format": "zorn.project/v2", "name": f"m{i}", "sources": [f"m{i}.zorn"]}
        if i > 0:
            manifest["libraries"] = [f"m{i - 1}.zornproj"]
        (directory / f"m{i}.zornproj").write_text(json.dumps(manifest) + "\n", encoding="utf-8")
        manifests.append(f"m{i}.zornproj")
    project = directory / "project.zornproj"
    project.write_text(
        json.dumps({"format": "zorn.project/v2", "sources": ["root.zorn"], "libraries": manifests}) + "\n",
        encoding="utf-8",
    )
    return project, meta


def edited_relpath(family: str, spec: ProgramSpec) -> str:
    m = spec.edited_module
    if not spec.multi_module:
        return {
            "zorn": "main.zorn",
            "c": "main.c",
            "cpp": "main.cpp",
            "rust": "main.rs",
            "go": "main.go",
            "java": "Main.java",
            "zig": "main.zig",
            "node": "main.js",
            "python": "main.py",
        }[family]
    return {
        "zorn": f"m{m}.zorn",
        "c": f"m{m}.c",
        "cpp": f"m{m}.cpp",
        "rust": f"m{m}.rs",
        "go": f"m{m}/m{m}.go",
        "java": f"Module{m}.java",
        "zig": f"m{m}.zig",
        "node": f"m{m}.js",
        "python": f"m{m}.py",
    }[family]
