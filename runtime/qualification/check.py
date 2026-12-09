"""Bound the native-service stack of a linked zorn-host from machine code.

Usage:
  check.py --host BUILD/zorn-host --record BUILD/zorn-host.profile
      Qualify one linked production host. Print the evidence as JSON. Write
      the admission record only if every service is bounded within its limit;
      otherwise remove any stale record and exit 1.
  check.py
      Make clean GCC/Clang release and ASan+UBSan builds and print the evidence
      for each of them. Exit 1 if any profile is unsupported.

The bound comes from an abstract interpretation of %rsp over the final
machine code of the executable and of the shared objects it binds to (see
README.md). Compiler stack-usage reports are not trusted or needed.
"""

import argparse
import bisect
import json
from pathlib import Path
import re
import subprocess
import sys
import tempfile

RUNTIME = Path(__file__).resolve().parents[1]
LIMIT = 256 * 1024        # H: every native service (DESIGN §6)
FRAME_LIMIT = 256 * 1024  # F: the guard's dispatch counts as a checked call
RED_ZONE = 128            # SysV AMD64: charged below the deepest %rsp of every function
STATES_PER_ADDRESS = 8
FORMAT = 'zorn-host-profile 1'
# The generated object may call these directly, not just through ctx->api.
NATIVE = ('memcpy', 'memmove', 'memset', 'memcmp', '__stack_chk_fail')
# Each function the host passes to zorn_host_run_guarded.
DISPATCH = ('call_init', 'call_step', 'call_inv', 'call_migrate', 'call_destroy', 'call_eval', 'call_exec',
            'store_call_init', 'callback_invoke')
# Entry points through which a frame registers a cancellation cleanup handler.
CLEANUP = {'__pthread_register_cancel', '__pthread_register_cancel_defer', '_pthread_cleanup_push',
           '_pthread_cleanup_push_defer', '__pthread_cleanup_push', '__libc_cleanup_push_defer'}
# The guard's functions that take the landing armed by zorn_guard_run with
# __builtin_longjmp (include/zorn_native.h): a load of %rsp from memory,
# which ends the path like glibc's __longjmp without entering libc.
LANDING_JUMPS = ('zorn_guard_trap', 'zorn_guard_stack_smash')
# Entry points of sanitizer runtimes. The dispatcher's frame must not call
# them: such a call (for example __asan_handle_no_return before its trap) runs
# on the cell stack outside every bound.
SANITIZER = ('__asan_', '__ubsan_', '__sanitizer_', '__lsan_', '__msan_', '__tsan_', '__hwasan_')
# Used only where callees are not followed, to stop after a call.
NORETURN = {'zorn_guard_trap', 'siglongjmp', 'longjmp', '_longjmp', 'abort', '_exit', '_Exit', 'exit',
            '__stack_chk_fail', '__assert_fail', 'pthread_exit'}
SAN = '-fsanitize=address,undefined -fno-omit-frame-pointer -g -O1'

# Machine-code facts that the interpretation cannot derive, each reviewed for
# exactly one shared-object build. Another build has no entry here, so its
# edge stays unresolved and the profile is rejected.
LIBC_2_44_ARCH = 'd320029ad1a23be2f4bce117fd321cbd23a2014b'
REVIEWED = {
    (LIBC_2_44_ARCH, 0x96a89): (
        'dead-call',
        'glibc __pthread_cleanup_upto (tail call of _longjmp_unwind in siglongjmp) calls the '
        'cleanup handlers of the frames that the jump discards. The only jumps in the closure '
        'are zorn_guard_trap and zorn_guard_stack_smash to the landing of zorn_guard_run. The frames '
        'they discard are cell code (no libc access, DESIGN §6) and services of this closure, '
        'which the checker verifies reach no cleanup registration entry point (CLEANUP).'),
    (LIBC_2_44_ARCH, 0x3e30d): (
        'not-taken',
        'glibc siglongjmp: the branch to sigprocmask is taken only if the jmp_buf saved the '
        'signal mask. zorn_guard_run arms its landing with sigsetjmp(landing, 0), the only '
        'buffer that the closure jumps to, so __mask_was_saved is 0.'),
    (LIBC_2_44_ARCH, 0x3e44c): (
        'nonlocal-exit',
        'glibc __longjmp: loads the %rsp saved by sigsetjmp in zorn_guard_run and jumps to the '
        'landing. The landing frame is shallower than every frame of a running service, so '
        'nothing below the current %rsp is used after this instruction.'),
}

PREFIXES = {'lock', 'rep', 'repz', 'repnz', 'repe', 'repne', 'notrack', 'bnd', 'data16', 'cs',
            'ds', 'ss', 'es', 'fs', 'gs', 'addr32', 'xacquire', 'xrelease'}
# Register aliases share provenance. Only a full-width value has an exact depth.
REG_FAMILIES = (
    ('rax', 'eax', 'ax', 'zorn', 'ah'), ('rbx', 'ebx', 'bx', 'bl', 'bh'),
    ('rcx', 'ecx', 'cx', 'cl', 'ch'), ('rdx', 'edx', 'dx', 'dl', 'dh'),
    ('rsi', 'esi', 'si', 'sil'), ('rdi', 'edi', 'di', 'dil'),
    ('rsp', 'esp', 'sp', 'spl'), ('rbp', 'ebp', 'bp', 'bpl'),
    *((f'r{i}', f'r{i}d', f'r{i}w', f'r{i}b') for i in range(8, 16)),
)
GPRS = {f'%{reg}': f'%{family[0]}' for family in REG_FAMILIES for reg in family}
DWORD = {f'%{family[1]}' for family in REG_FAMILIES}
SAVED = {'%rbx', '%rbp', '%r12', '%r13', '%r14', '%r15'}
RSP = {alias for alias, reg in GPRS.items() if reg == '%rsp'}
LEA = {'lea', 'leaq', 'leal', 'leaw'}
# Exact depths are relative to the entry %rsp. STACK means derived but unknown.
STACK = 'stack'
# A memory operand in AT&T syntax: [seg:]disp(base[,index[,scale]]).
MEMORY = re.compile(r'(?:%\w+:)?(-?0x[0-9a-f]+|-?\d+)?\((%\w+)?(?:,(%\w+)(?:,\d+)?)?\)')
# Instructions that overwrite their destination with a value of their source.
OVERWRITE = re.compile(r'(?:mov[bwlq]?|movabs[bwlq]?|movz[bwlq]*|movs[bwlq]+|movsxd)$')
# Zeroing idioms: the result does not depend on the old value.
ZEROING = re.compile(r'(?:xor|sub)[bwlq]?$')
TERMINAL = {'hlt', 'ud2', 'int3'}
# Instructions that use the stack implicitly in ways this interpretation does
# not model.
IMPLICIT = re.compile(r'(?:enter\w*|int|into|iret\w*|sysenter|sysexit|sysret\w*|lcall\w*|ljmp\w*|'
                      r'lret\w*|retf\w*|pusha\w*|popa\w*|\(bad\)|\.byte|\.word)$')
# Two-operand instructions that only read their last operand.
READ_ONLY = re.compile(r'(?:cmp[bwlq]?|test[bwlq]?|bt[wlq]?|u?comis[sd]|v?u?comis[sd])$')


class Unbounded(Exception):
    pass


def run(*args, cwd=RUNTIME):
    return subprocess.check_output(args, cwd=cwd, text=True)


def identity(path):
    note = re.search(r'Build ID: (\w+)', run('readelf', '-n', str(path)))
    if not note:
        raise ValueError(f'no ELF build ID: {path}')
    return note[1]


def signed(text):
    value = int(text, 16)
    return value - (1 << 64) if value >= 1 << 63 else value


def operands(text):
    out, depth, cur = [], 0, ''
    for ch in text:
        if ch == ',' and depth == 0:
            out.append(cur.strip())
            cur = ''
            continue
        depth += ch == '('
        depth -= ch == ')'
        cur += ch
    if cur.strip():
        out.append(cur.strip())
    return out


def decode(text):
    words = text.split('#', 1)[0].split()
    while words and words[0] in PREFIXES:
        words.pop(0)
    if not words:
        return 'nop', []
    return words[0], operands(' '.join(words[1:]))


class Image:
    """The disassembly and dynamic symbols of one ELF object."""

    def __init__(self, path, text=None):
        self.path = Path(path)
        self.name = self.path.name
        self.build_id = identity(path) if text is None else 'test'
        self.insns, self.next, self.starts = {}, {}, {}
        prev = None
        if text is None:
            text = run('objdump', '-dw', '--no-show-raw-insn', str(path))
        for line in text.splitlines():
            if line.startswith('Disassembly of section'):
                prev = None
            elif head := re.fullmatch(r'([0-9a-f]+) <(.+)>:', line):
                self.starts[int(head[1], 16)] = head[2]
            elif inst := re.match(r'\s*([0-9a-f]+):\s+(.*\S)', line):
                addr = int(inst[1], 16)
                self.insns[addr] = inst[2]
                if prev is not None:
                    self.next[prev] = addr
                prev = addr
        self.sorted_starts = sorted(self.starts)
        self.symbols = {name: addr for addr, name in self.starts.items()}
        # defined: (name, version) -> (address, type), where version None
        # stands for the default (or only) definition. unversioned: the
        # definitions without a version, which also satisfy a versioned
        # reference (this is how interposers such as sanitizer runtimes bind).
        self.defined, self.unversioned, self.wanted = {}, {}, {}
        if self.build_id == 'test':
            return
        self.symbols_from(run('readelf', '-W', '--dyn-syms', str(path)))

    def symbols_from(self, text):
        for line in text.splitlines():
            f = line.split()
            if len(f) < 8 or not f[0].endswith(':') or f[3] not in ('FUNC', 'IFUNC', 'OBJECT', 'NOTYPE'):
                continue
            name, _, version = f[7].partition('@')
            default = version.startswith('@')
            version = version.lstrip('@') or None
            if f[6] == 'UND':
                self.wanted[name] = version
            elif f[4] in ('GLOBAL', 'WEAK'):
                hit = (int(f[1], 16), f[3])
                self.defined[(name, version)] = hit
                if version is None:
                    self.unversioned[name] = hit
                if default or version is None:
                    self.defined.setdefault((name, None), hit)

    def definition(self, name, version):
        """What this object binds a reference to name@version to, as ld.so
        does: the exact version, or a definition without a version."""
        return self.defined.get((name, version)) or self.unversioned.get(name)

    def where(self, addr):
        i = bisect.bisect_right(self.sorted_starts, addr) - 1
        if i < 0:
            return f'{self.name}:{addr:#x}'
        base = self.sorted_starts[i]
        return f'{self.name}:{addr:#x} <{self.starts[base]}+{addr - base:#x}>'

    def function(self, addr):
        i = bisect.bisect_right(self.sorted_starts, addr) - 1
        return self.sorted_starts[i] if i >= 0 else None

    def addr(self, name):
        if name not in self.symbols:
            raise Unbounded(f'no symbol {name} in {self.name}')
        return self.symbols[name]


class Checker:
    def __init__(self, images):
        self.images = images  # global lookup scope: the executable first
        self.memo, self.active = {}, set()
        self.plt_names, self.reviewed, self.landings = set(), set(), set()

    def resolve(self, image, label):
        name = label.split('@plt')[0]
        if name.startswith('*ABS*'):
            raise Unbounded(f'IRELATIVE (IFUNC) call {label} in {image.name}')
        version = image.wanted.get(name)
        for candidate in self.images:
            hit = candidate.definition(name, version)
            if hit:
                addr, kind = hit
                if kind == 'IFUNC':
                    raise Unbounded(f'{name} in {candidate.name} is an IFUNC: run-time selection')
                self.plt_names.add(name)
                return candidate, addr
        raise Unbounded(f'unresolved import {name}@{version}')

    def target(self, image, operand):
        m = re.fullmatch(r'([0-9a-f]+) <(.+)>', operand)
        if not m:
            return None, None
        if '@plt' in m[2]:
            return self.resolve(image, m[2]), m[2].split('@')[0]
        return (image, int(m[1], 16)), re.split(r'[@+]', m[2])[0]

    def bound(self, image, addr, registers=()):
        """Stack bound and caller-saved register states at each returning exit."""
        target = (image.name, addr)
        key = (*target, registers)
        if key in self.memo:
            result = self.memo[key]
            if isinstance(result, Unbounded):
                raise result
            return result
        if target in self.active:
            raise Unbounded(f'call cycle through {image.where(addr)}')
        self.active.add(target)
        try:
            out = self.interpret(image, addr, registers=registers)
            result = (out['bound'], out['returns'])
        except Unbounded as err:
            err = Unbounded(f'{err} <- {image.where(addr)}')
            self.memo[key] = err
            raise err from None
        finally:
            self.active.discard(target)
        self.memo[key] = result
        return result

    def interpret(self, image, entry, follow_calls=True, cell_edges=False, registers=()):
        """Track stack depth and register provenance. With follow_calls=False
        only dispatcher depths are wanted; with cell_edges indirect transfers
        are recorded as entries into cell code instead of being rejected."""
        seen = {}
        work = [(entry, 0, registers)]
        out = {'bound': 0, 'returns': set(), 'cell': [], 'calls': []}
        top = 0
        while work:
            addr, d, values = work.pop()
            states = seen.setdefault(addr, set())
            if (d, values) in states:
                continue
            states.add((d, values))
            if len(states) > STATES_PER_ADDRESS:
                raise Unbounded(f'stack depth does not converge at {image.where(addr)}')
            if d < 0:
                raise Unbounded(f'stack pointer above the entry at {image.where(addr)}')
            if addr not in image.insns:
                raise Unbounded(f'no instruction at {image.where(addr)}')
            top = max(top, d)
            text = image.insns[addr]
            here = image.where(addr)
            review = REVIEWED.get((image.build_id, addr))
            if review and review[0] == 'nonlocal-exit':
                self.reviewed.add((image.name, image.build_id, addr, review[0]))
                continue
            op, args = decode(text)
            nxt = image.next.get(addr)

            regs = dict(values)
            rbp = regs.get('%rbp')

            def succ(depth, registers=values, at=nxt):
                if at is None:
                    raise Unbounded(f'falls off the end of a section at {here}')
                work.append((at, depth, registers))

            if op.startswith('nop'):
                succ(d)
                continue
            dest = args[-1] if args else ''
            if op in LEA:
                # A %rsp destination adjusts the frame; other unknown addresses
                # are checked when used as memory operands.
                value = address_value(args[0], d, regs) if dest != '%rsp' else None
                accesses = (value,) if isinstance(value, int) else ()
            else:
                accesses = (address_value(arg, d, regs) for arg in args)
            for value in accesses:
                if value == STACK:
                    raise Unbounded(f'stack address that cannot be proven at {here}: {text}')
                if value is not None and value - d > RED_ZONE:
                    raise Unbounded(f'access {value - d} bytes below the stack pointer at {here}: {text}')
            if op in TERMINAL:
                continue
            if IMPLICIT.match(op):
                raise Unbounded(f'unmodelled stack use at {here}: {text}')
            if op.startswith('ret'):
                if d != 0:
                    raise Unbounded(f'return with {d} bytes left on the stack at {here}')
                out['returns'].add(tuple((reg, value) for reg, value in values if reg not in SAVED))
                continue
            if op.startswith('call'):
                if review and review[0] == 'dead-call':
                    self.reviewed.add((image.name, image.build_id, addr, review[0]))
                    succ(d)
                    continue
                saved = tuple((reg, value) for reg, value in values if reg in SAVED)
                if args and args[0].startswith('*'):
                    if not cell_edges:
                        raise Unbounded(f'indirect call at {here}: {text}')
                    out['cell'].append({'at': here, 'depth': d, 'rbp': rbp, 'kind': 'call'})
                    succ(d, saved)
                    continue
                tgt, name = self.target(image, args[0] if args else '')
                if tgt is None:
                    raise Unbounded(f'unresolved call at {here}: {text}')
                out['calls'].append({'at': here, 'depth': d, 'rbp': rbp, 'image': tgt[0], 'addr': tgt[1],
                                     'name': name})
                if follow_calls:
                    child, returns = self.bound(*tgt, rebase(values, -d - 8))
                    out['bound'] = max(out['bound'], d + 8 + child)
                    for returned in returns:
                        succ(d, tuple(sorted(saved + rebase(returned, d + 8))))
                elif name not in NORETURN:
                    succ(d, saved)
                continue
            if op.startswith('j') or op.startswith('loop'):
                if args and args[0].startswith('*'):
                    if op.startswith('jmp') and cell_edges:
                        out['cell'].append({'at': here, 'depth': d, 'rbp': rbp, 'kind': 'jmp'})
                        continue
                    raise Unbounded(f'indirect jump at {here}: {text}')
                if review and review[0] == 'not-taken' and not op.startswith('jmp'):
                    self.reviewed.add((image.name, image.build_id, addr, review[0]))
                    succ(d)
                    continue
                tgt, _ = self.target(image, args[0] if args else '')
                if tgt is None:
                    raise Unbounded(f'unresolved jump at {here}: {text}')
                if tgt[0] is image:
                    succ(d, at=tgt[1])
                else:
                    # A tail call into another object returns to our caller.
                    if d != 0:
                        raise Unbounded(f'tail call with {d} bytes on the stack at {here}')
                    child, returns = self.bound(*tgt, values)
                    out['bound'] = max(out['bound'], child)
                    out['returns'].update(returns)
                if not op.startswith('jmp'):
                    succ(d)
                continue
            if op.startswith('push'):
                succ(d + 8)
                continue
            if op.startswith('pop'):
                if dest in RSP:
                    raise Unbounded(f'pop into the stack pointer at {here}')
                set_register(regs, dest, None)
                succ(d - 8, tuple(sorted(regs.items())))
                continue
            if op.startswith('leave'):
                if not isinstance(rbp, int):
                    raise Unbounded(f'leave without a known frame pointer at {here}')
                regs.pop('%rbp')
                succ(rbp - 8, tuple(sorted(regs.items())))
                continue
            if op.startswith(('xchg', 'xadd', 'cmpxchg')) and any(a in RSP for a in args):
                raise Unbounded(f'exchange with the stack pointer at {here}: {text}')
            if READ_ONLY.match(op):
                succ(d)
                continue
            if (dest == '%rsp' and op in ('mov', 'movq') and '(' in args[0] and image is self.images[0]
                    and image.starts.get(image.function(addr)) in LANDING_JUMPS):
                # __builtin_longjmp to the landing of zorn_guard_run, whose frame
                # is shallower than every running service: nothing below the
                # current %rsp is used after this load.
                self.landings.add(here)
                continue
            if dest in RSP:
                imm = re.fullmatch(r'\$(0x[0-9a-f]+)', args[0]) if len(args) == 2 else None
                if op in ('sub', 'subq') and imm and dest == '%rsp':
                    succ(d + signed(imm[1]))
                elif op in ('add', 'addq') and imm and dest == '%rsp':
                    succ(d - signed(imm[1]))
                elif op in ('lea', 'leaq', 'mov', 'movq') and dest == '%rsp':
                    value = register_result(op, args, d, regs)
                    if not isinstance(value, int):
                        raise Unbounded(f'stack pointer from an unknown register at {here}')
                    succ(value)
                else:
                    raise Unbounded(f'unmodelled stack pointer update at {here}: {text}')
                continue
            if op.startswith(('xchg', 'xadd')) and len(args) == 2:
                other = register_value(dest, d, regs)
                value = register_value(args[0], d, regs)
                set_register(regs, args[0], other)
                if op.startswith('xadd') and (value is not None or other is not None):
                    value = STACK
                set_register(regs, dest, value)
            elif op.startswith('cmpxchg') and dest in GPRS:
                if register_value(dest, d, regs) is not None:
                    regs['%rax'] = STACK  # Failed comparison copies the old destination.
                if any(register_value(arg, d, regs) is not None for arg in args):
                    regs[GPRS[dest]] = STACK
            elif dest in GPRS:
                if op.startswith('cmov'):
                    succ(d)  # The condition can leave the destination unchanged.
                set_register(regs, dest, register_result(op, args, d, regs))
            succ(d, tuple(sorted(regs.items())))
        out['bound'] = max(out['bound'], top + RED_ZONE)
        return out


def displacement(text):
    if not text:
        return 0
    return int(text, 16) if 'x' in text else int(text)


def register_value(arg, d, regs):
    reg = GPRS.get(arg)
    value = d if reg == '%rsp' else regs.get(reg)
    return STACK if value is not None and arg != reg else value


def address_value(arg, d, regs):
    """Depth of an effective address, or STACK if derived but not known."""
    m = MEMORY.search(arg)
    if not m:
        return None
    _, base, index = m.groups()
    value = register_value(base, d, regs)
    if register_value(index, d, regs) is not None or (value is not None and index):
        return STACK
    return value - displacement(m[1]) if isinstance(value, int) else value


def rebase(values, offset):
    return tuple((reg, value + offset if isinstance(value, int) else value) for reg, value in values)


def set_register(regs, arg, value):
    reg = GPRS.get(arg)
    if not reg:
        return
    if value is not None:
        regs[reg] = value if arg == reg else STACK
    elif arg == reg or arg in DWORD:
        regs.pop(reg, None)
    elif reg in regs:
        regs[reg] = STACK


def register_result(op, args, d, regs):
    src = args[0] if len(args) == 2 else None
    dest = args[-1]
    if op in LEA:
        return address_value(src, d, regs)
    if ZEROING.match(op) and src == dest:
        return None
    if OVERWRITE.match(op) or op.startswith('cmov'):
        return register_value(src, d, regs)
    old = register_value(dest, d, regs)
    if op in ('add', 'addq', 'sub', 'subq') and isinstance(old, int):
        imm = re.fullmatch(r'\$(0x[0-9a-f]+)', src or '')
        if imm:
            return old - signed(imm[1]) if op.startswith('add') else old + signed(imm[1])
        if op.startswith('sub') and isinstance(register_value(src, d, regs), int):
            return None  # The entry address cancels, leaving a scalar difference.
    return STACK if any(register_value(a, d, regs) is not None for a in args) else None


def api_table():
    table = (RUNTIME / 'src/host.c').read_text().split('h->api = (zorn_host_api_t){', 1)[1].split('};', 1)[0]
    api = {}
    for item in table.strip().rstrip(',').split(','):
        field, target = item.strip().split('=')
        api[field.strip().removeprefix('.')] = target.strip()
    for field in ('api_size', 'abi_version'):
        del api[field]
    return api


def dispatch_sites():
    """Every guard entry that the runtime sources pass. An entry missing from
    DISPATCH is an unknown edge."""
    found = set()
    for path in sorted((RUNTIME / 'src').glob('*.c')):
        text = path.read_text()
        for m in re.finditer(r'\bzorn_host_run_guarded\(([^;{]*?)\);', text):
            found.add(operands(m[1])[3])
        for m in re.finditer(r'\binvoke\(([^;{]*?)\);', text):
            found.add(operands(m[1])[3])
        for m in re.finditer(r'\bzorn_guard_run\(([^;{]*?)\);', text):
            found.add(operands(m[1])[1])
    found.discard('fn')     # zorn_host_run_guarded forwards its own argument
    found.discard('entry')  # invoke forwards its own argument
    return found


def dispatch(checker, exe):
    """From zorn_guard_run's sampled frame (%rbp, its __builtin_frame_address)
    to the entry of the cell's wrapper, and to the end of the trap that its own
    stack check may take."""
    unknown = dispatch_sites() - set(DISPATCH)
    if unknown:
        raise Unbounded(f'unqualified guard entries: {sorted(unknown)}')
    guard = checker.interpret(exe, exe.addr('zorn_guard_run'), follow_calls=False, cell_edges=True)
    instrumented = sorted({c['name'] for c in guard['calls'] if c['name'].startswith(SANITIZER)})
    if instrumented:
        raise Unbounded(f'zorn_guard_run calls the sanitizer runtime: {instrumented}')
    calls = [c for c in guard['cell'] if c['kind'] == 'call']
    if not calls or any(not isinstance(c['rbp'], int) for c in calls) or len(calls) != len(guard['cell']):
        raise Unbounded('zorn_guard_run must call its entry indirectly below an established frame pointer')
    to_entry = max(c['depth'] - c['rbp'] for c in calls) + 8
    reach = 0
    for symbol in DISPATCH:
        entry = checker.interpret(exe, exe.addr(symbol), cell_edges=True)
        if not entry['cell']:
            raise Unbounded(f'{symbol} does not call into the cell')
        reach = max(reach, entry['bound'],
                    *(c['depth'] + (8 if c['kind'] == 'call' else 0) for c in entry['cell']))
    trap = exe.addr('zorn_guard_trap')
    traps = [c for c in guard['calls'] if c['image'] is exe and c['addr'] == trap]
    if not traps or any(not isinstance(c['rbp'], int) for c in traps):
        raise Unbounded('no direct trap edge of the dispatcher stack check')
    child, _ = checker.bound(exe, trap)
    return to_entry + reach, max(c['depth'] - c['rbp'] for c in traps) + 8 + child


def qualify(host):
    host = Path(host).resolve()
    if 'Advanced Micro Devices X86-64' not in run('readelf', '-h', str(host)):
        raise ValueError('unsupported host ISA')
    deps = run('ldd', str(host))
    if 'not found' in deps:
        raise ValueError('unresolved dynamic library')
    exe = Image(host)
    libs = [Image(p) for p in re.findall(r'(/\S+) \(0x[0-9a-f]+\)', deps)]
    checker = Checker([exe] + libs)
    now = bool(re.search(r'\b(?:BIND_NOW|NOW)\b', run('readelf', '-d', str(host))))
    imports = json.loads(run(str(host), '--print-platform'))['imports']
    roots = dict(api_table())
    roots.update({i['name']: i['name'] for i in imports})
    roots.update({n: n for n in NATIVE})

    services, reasons = {}, {}
    for name, symbol in sorted(roots.items()):
        try:
            if name in NATIVE and (symbol, None) not in exe.defined:
                raise Unbounded(f'the host does not export {symbol}: bundles would bind to another object')
            child, _ = checker.bound(exe, exe.addr(symbol))
            services[name] = 8 + child
        except Unbounded as err:
            services[name], reasons[name] = None, str(err)
    try:
        services['dispatch'], services['dispatch_trap'] = dispatch(checker, exe)
    except Unbounded as err:
        services['dispatch'] = services['dispatch_trap'] = None
        reasons['dispatch'] = reasons['dispatch_trap'] = str(err)

    if any(review[3] == 'dead-call' for review in checker.reviewed):
        bad = checker.plt_names & CLEANUP
        if bad:
            for name in services:
                services[name], reasons[name] = None, f'closure registers cleanup handlers: {sorted(bad)}'

    over = sorted(n for n, b in services.items()
                  if b is not None and b > (FRAME_LIMIT if n == 'dispatch' else LIMIT))
    admitted = now and not reasons and not over
    return {
        'host': str(host), 'host_build_id': exe.build_id, 'bind_now': now,
        'loaded_build_ids': {lib.name: lib.build_id for lib in libs},
        'limit_bytes': LIMIT, 'dispatch_limit_bytes': FRAME_LIMIT,
        'services_bytes': services, 'unbounded': reasons, 'over_budget': over,
        'reviewed_edges': [{'object': o, 'build_id': b, 'address': hex(a), 'kind': k,
                            'reason': REVIEWED[(b, a)][1]} for o, b, a, k in sorted(checker.reviewed)],
        'landing_jumps': sorted(checker.landings),
        'imports_bound': sorted(checker.plt_names),
        'code': None if admitted else 'E_TARGET_UNSUPPORTED',
    }


def record(evidence):
    lines = [FORMAT, f"host {evidence['host_build_id']}"]
    lines += [f'object {n} {b}' for n, b in sorted(evidence['loaded_build_ids'].items())]
    lines += [f"limit {evidence['limit_bytes']}"]
    lines += [f'service {n} {b}' for n, b in sorted(evidence['services_bytes'].items())]
    return '\n'.join(lines) + '\n'


def build(directory, cc, sanitize):
    host = directory / 'zorn-host'
    commands = run('make', '--no-print-directory', '-j4', 'CC=' + cc, 'CFLAGS=-O2',
                   'SANITIZE=' + sanitize, f'BUILD={directory}', str(host))
    return host, [s.replace(str(directory), '$BUILD') for s in commands.splitlines() if s.startswith(cc + ' ')]


def evidence_all():
    result = {}
    with tempfile.TemporaryDirectory() as tmp:
        for cc in ('gcc', 'clang'):
            for name, flags in [('release', ''), ('asan-ubsan', SAN)]:
                key = f'{cc}-{name}'
                try:
                    host, commands = build(Path(tmp) / key, cc, flags)
                    result[key] = qualify(host)
                    result[key]['host'] = '$BUILD/zorn-host'
                    result[key]['compiler'] = run(cc, '--version').splitlines()[0]
                    result[key]['compile_and_link'] = commands
                except (OSError, ValueError, IndexError, KeyError, subprocess.CalledProcessError) as err:
                    result[key] = {'code': 'E_TARGET_UNSUPPORTED', 'error': str(err)}
    print(json.dumps(result, indent=2, sort_keys=True))
    return int(any(p['code'] for p in result.values()))


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument('--host', help='the linked production host to qualify')
    parser.add_argument('--record', help='where to write the admission record')
    args = parser.parse_args()
    if not args.host:
        return evidence_all()
    out = Path(args.record) if args.record else None
    if out and out.exists():
        out.unlink()
    try:
        evidence = qualify(args.host)
    except (OSError, ValueError, IndexError, KeyError, subprocess.CalledProcessError) as err:
        evidence = {'code': 'E_TARGET_UNSUPPORTED', 'error': str(err)}
    print(json.dumps(evidence, indent=2, sort_keys=True))
    if evidence['code']:
        return 1
    if out:
        tmp = out.with_name(out.name + '.tmp')
        tmp.write_text(record(evidence))
        tmp.replace(out)
    return 0


if __name__ == '__main__':
    sys.exit(main())
