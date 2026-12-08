import json
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest

import check
from check import LIMIT, RED_ZONE, Checker, Image, Unbounded, record


def image(functions, build_id='test'):
    """An Image of {name: [instructions]} (see listing)."""
    img = Image('test', text=listing(functions))
    img.build_id = build_id
    return img


def listing(functions):
    """objdump-style text for {name: [instructions]}. '<callee>' names a
    function of the same image; 'jmp .N' jumps to instruction N."""
    addr, layout = 0x1000, {}
    for name, body in functions.items():
        layout[name] = addr
        addr += 4 * len(body) + 0x100
    lines = []
    for name, body in functions.items():
        lines.append(f'{layout[name]:016x} <{name}>:')
        for i, inst in enumerate(body):
            for callee, at in layout.items():
                inst = inst.replace(f'<{callee}>', f'{at:x} <{callee}>')
            if inst.startswith('jmp .'):
                at = layout[name] + 4 * int(inst[5:])
                inst = f'jmp    {at:x} <{name}+{at - layout[name]:#x}>'
            lines.append(f'    {layout[name] + 4 * i:x}:\t{inst}')
    return '\n'.join(lines)


def dynsym(*rows):
    """readelf -W --dyn-syms rows of (address, binding, section index, name)."""
    return '\n'.join(f'{i}: {addr:016x} 0 FUNC {bind} DEFAULT {ndx} {name}'
                     for i, (addr, bind, ndx, name) in enumerate(rows, 1))


def bound(functions, root='entry', build_id='test'):
    img = image(functions, build_id)
    return Checker([img]).bound(img, img.addr(root))[0]


class InterpretationTest(unittest.TestCase):
    def test_frame_depth_from_machine_code(self):
        self.assertEqual(bound({'entry': ['ret']}), RED_ZONE)
        body = ['push   %rbp', 'mov    %rsp,%rbp', 'sub    $0x40,%rsp', 'mov    %rax,-0x8(%rbp)',
                'leave', 'ret']
        self.assertEqual(bound({'entry': body}), 8 + 0x40 + RED_ZONE)
        body = ['push   %rbx', 'sub    $0x20,%rsp', 'add    $0x20,%rsp', 'pop    %rbx', 'ret']
        self.assertEqual(bound({'entry': body}), 8 + 0x20 + RED_ZONE)

    def test_lea_stack_pointer_frame_allocation(self):
        adjustments = (
            ('lea    -0x90(%rsp),%rsp', 'lea    0x90(%rsp),%rsp'),
            ('lea    -0x90(%rbp),%rsp', 'lea    (%rbp),%rsp'),
        )
        for allocate, restore in adjustments:
            with self.subTest(allocate=allocate):
                body = ['push   %rbp', 'mov    %rsp,%rbp', allocate, 'mov    %rax,-0x80(%rsp)',
                        'call   <leaf>', restore, 'pop    %rbp', 'ret']
                functions = {'entry': body, 'leaf': ['ret']}
                self.assertEqual(bound(functions), 8 + 0x90 + 8 + RED_ZONE)
                body[3] = 'mov    %rax,-0x81(%rsp)'
                with self.assertRaisesRegex(Unbounded, 'below the stack pointer'):
                    bound(functions)

        body = ['push   %rbp', 'mov    %rsp,%rbp', adjustments[0][0], adjustments[0][1],
                'mov    -0x90(%rbp),%rax', 'pop    %rbp', 'ret']
        with self.assertRaisesRegex(Unbounded, 'below the stack pointer'):
            bound({'entry': body})

    def test_lea_stack_pointer_requires_a_proven_depth(self):
        cases = {
            'lea    -0x100(%rsp,%rax,8),%rsp': 'stack pointer from an unknown register',
            'lea    (%rax),%rsp': 'stack pointer from an unknown register',
            'addr32 lea -0x10(%esp),%rsp': 'stack pointer from an unknown register',
            'lea    -0x10(%rsp),%esp': 'unmodelled stack pointer update',
            'lea    0x8(%rsp),%rsp': 'stack pointer above the entry',
            'lea    -0x90(%rsp),%rsp': 'bytes left on the stack',
        }
        for instruction, error in cases.items():
            with self.subTest(instruction=instruction):
                with self.assertRaisesRegex(Unbounded, error):
                    bound({'entry': [instruction, 'ret']})

        for register in ('%rax', '%rbp'):
            with self.subTest(register=register):
                self.assertEqual(bound({'entry': [f'lea    -0x80(%rsp),{register}', 'ret']}), RED_ZONE)
                with self.assertRaisesRegex(Unbounded, 'below the stack pointer'):
                    bound({'entry': [f'lea    -0x81(%rsp),{register}', 'ret']})

    def test_frame_and_stack_accesses_share_one_physical_bound(self):
        # %rbp = entry - 8, %rsp = entry - 8 - 0x40: -0xc0(%rbp) and -0x80(%rsp)
        # name the same byte, the last one of the red zone.
        frame = ['push   %rbp', 'mov    %rsp,%rbp', 'sub    $0x40,%rsp']
        tail = ['leave', 'ret']
        for access in ('mov    %rax,-0xc0(%rbp)', 'mov    %rax,-0x80(%rsp)'):
            with self.subTest(access):
                self.assertEqual(bound({'entry': frame + [access] + tail}), 8 + 0x40 + RED_ZONE)
        # One byte further down is outside the bound either way.
        for access in ('mov    %rax,-0xc1(%rbp)', 'mov    %rax,-0x81(%rsp)'):
            with self.subTest(access):
                with self.assertRaisesRegex(Unbounded, 'below the stack pointer'):
                    bound({'entry': frame + [access] + tail})
        # A frame pointer set from %rsp by lea, or moved by add/sub, keeps its depth.
        body = ['sub    $0x60,%rsp', 'lea    0x20(%rsp),%rbp', 'sub    $0x10,%rbp',
                'mov    %rax,-0x90(%rbp)', 'add    $0x60,%rsp', 'ret']
        self.assertEqual(bound({'entry': body}), 0x60 + RED_ZONE)
        body[3] = 'mov    %rax,-0x91(%rbp)'
        with self.assertRaises(Unbounded):
            bound({'entry': body})

    def test_frame_access_after_the_frame_is_released(self):
        # The frame pointer still names the released locals, now beyond the red zone.
        body = ['push   %rbp', 'mov    %rsp,%rbp', 'sub    $0x100,%rsp', 'add    $0x100,%rsp',
                'mov    -0x90(%rbp),%rax', 'pop    %rbp', 'ret']
        with self.assertRaisesRegex(Unbounded, 'below the stack pointer'):
            bound({'entry': body})

    def test_ordinary_frame_references_stay_bounded(self):
        # Locals, saved registers, the return address and stack arguments.
        body = ['push   %rbp', 'mov    %rsp,%rbp', 'push   %rbx', 'sub    $0x28,%rsp',
                'mov    %rdi,-0x30(%rbp)', 'lea    -0x30(%rbp),%rdi', 'mov    -0x8(%rbp),%rbx',
                'mov    0x8(%rbp),%rax', 'mov    0x10(%rbp),%rax', 'cmpq   $0x0,-0x18(%rbp)',
                'mov    -0x8(%rbp),%rbx', 'leave', 'ret']
        self.assertEqual(bound({'entry': body}), 8 + 8 + 0x28 + RED_ZONE)
        # %rbp as a general register (no frame pointer) addresses data, not the stack.
        body = ['push   %rbp', 'mov    %rdi,%rbp', 'mov    -0x1000(%rbp),%rax', 'pop    %rbp', 'ret']
        self.assertEqual(bound({'entry': body}), 8 + RED_ZONE)
        # So does a callee-saved %rbp reloaded from its stack slot.
        body = ['sub    $0x18,%rsp', 'mov    %rbp,0x8(%rsp)', 'mov    %rsi,%rbp', 'mov    -0x400(%rbp),%rax',
                'mov    0x8(%rsp),%rbp', 'add    $0x18,%rsp', 'ret']
        self.assertEqual(bound({'entry': body}), 0x18 + RED_ZONE)

    def test_unprovable_stack_addresses_have_no_bound(self):
        frame = ['push   %rbp', 'mov    %rsp,%rbp', 'sub    $0x40,%rsp']
        tail = ['leave', 'ret']
        cases = {
            'indexed stack access': ['mov    0x10(%rsp,%rax,8),%rdx'],
            'indexed frame access': ['mov    -0x20(%rbp,%rax,8),%rdx'],
            'frame pointer as index': ['mov    (%rax,%rbp,1),%rdx'],
            'partial-width base': ['addr32 mov -0x8(%ebp),%eax'],
            'realigned frame pointer': ['and    $0xffffffffffffffe0,%rbp', 'mov    %rax,-0x8(%rbp)'],
            'stack pointer copied with offset unknown': ['mov    %rsp,%rbp', 'or     %rax,%rbp',
                                                         'mov    %rax,(%rbp)'],
            'stack-derived frame pointer by index': ['lea    (%rsp,%rax,1),%rbp', 'mov    %rax,(%rbp)'],
            'truncated stack address': ['lea    -0x10(%rsp),%ebp', 'mov    %rax,(%rbp)'],
        }
        for name, insns in cases.items():
            with self.subTest(name):
                with self.assertRaises(Unbounded):
                    bound({'entry': frame + insns + tail})
        # Without a stack-derived %rbp the same instructions address data.
        self.assertEqual(bound({'entry': ['mov    (%rax,%rbp,1),%rdx', 'ret']}), RED_ZONE)
        # Nor does a stack address computed into %rbp outside a frame.
        with self.assertRaises(Unbounded):
            bound({'entry': ['lea    -0x10(%rsp),%ebp', 'mov    %rax,(%rbp)', 'ret']})
        # A frame pointer of unknown depth cannot restore %rsp either.
        with self.assertRaises(Unbounded):
            bound({'entry': ['push   %rbp', 'lea    (%rsp,%rax,1),%rbp', 'leave', 'ret']})

    def test_stack_address_copies_use_the_current_red_zone(self):
        for copy in ('mov    %rsp,%rdi', 'lea    0x8(%rsp),%rdi'):
            with self.subTest(copy):
                with self.assertRaisesRegex(Unbounded, 'below the stack pointer'):
                    bound({'entry': [copy, 'mov    %rdi,%r12', 'mov    -0x200(%r12),%rax', 'ret']})
        body = ['mov    %rsp,%r10', 'sub    $0x20,%r10', 'mov    -0x60(%r10),%rax', 'ret']
        self.assertEqual(bound({'entry': body}), RED_ZONE)
        body[2] = 'mov    -0x61(%r10),%rax'
        with self.assertRaisesRegex(Unbounded, 'below the stack pointer'):
            bound({'entry': body})
        for access in ('mov    (%r10,%rcx),%rax', 'addr32 mov (%r10d),%eax'):
            with self.subTest(access):
                with self.assertRaisesRegex(Unbounded, 'stack address that cannot be proven'):
                    bound({'entry': [body[0], access, 'ret']})

    def test_callee_sees_a_stack_local_passed_in_a_register(self):
        fns = {'entry': ['sub    $0x18,%rsp', 'lea    0x8(%rsp),%rdi', 'call   <leaf>',
                         'mov    (%rax),%rcx', 'add    $0x18,%rsp', 'ret'],
               'leaf': ['mov    %rdi,%rax', 'mov    (%rdi),%rdx', 'ret']}
        self.assertEqual(bound(fns), 0x18 + 8 + RED_ZONE)
        fns['leaf'][1] = 'mov    -0x200(%rdi),%rdx'
        with self.assertRaisesRegex(Unbounded, 'below the stack pointer'):
            bound(fns)
        fns['leaf'][1] = 'lea    -0x90(%rdi),%rax'
        with self.assertRaisesRegex(Unbounded, 'below the stack pointer'):
            bound(fns)  # Fits the callee's red zone, but not the caller's.

    def test_calls_add_return_address_and_callee(self):
        fns = {'entry': ['sub    $0x18,%rsp', 'call   <leaf>', 'add    $0x18,%rsp', 'ret'],
               'leaf': ['push   %rbx', 'pop    %rbx', 'ret']}
        self.assertEqual(bound(fns), 0x18 + 8 + 8 + RED_ZONE)
        # A tail jump continues at the same depth.
        fns = {'entry': ['jmp    <leaf>'], 'leaf': ['sub    $0x100,%rsp', 'add    $0x100,%rsp', 'ret']}
        self.assertEqual(bound(fns), 0x100 + RED_ZONE)

    def test_limit_is_inclusive(self):
        size = LIMIT - 8 - 8 - RED_ZONE
        fns = {'entry': ['call   <leaf>', 'ret'],
               'leaf': [f'sub    ${size:#x},%rsp', f'add    ${size:#x},%rsp', 'ret']}
        # The service's own return address is charged by qualify().
        self.assertEqual(8 + bound(fns), LIMIT)

    def test_loops_converge_when_balanced(self):
        body = ['push   %rbx', 'test   %eax,%eax', 'jne    1004 <entry+0x4>', 'pop    %rbx', 'ret']
        self.assertEqual(bound({'entry': body}), 8 + RED_ZONE)

    def test_no_bound_without_proof(self):
        cases = {
            'indirect call': {'entry': ['call   *%rax', 'ret']},
            'indirect jump': {'entry': ['jmp    *0x18(%rip)        # 4010 <log_sink>']},
            'recursion': {'entry': ['call   <entry>', 'ret']},
            'unbalanced': {'entry': ['push   %rax', 'ret']},
            'dynamic frame': {'entry': ['sub    %rax,%rsp', 'ret']},
            'loaded stack pointer': {'entry': ['mov    %rax,%rsp', 'ret']},
            'below red zone': {'entry': ['mov    %rax,-0x88(%rsp)', 'ret']},
            'growing loop': {'entry': ['push   %rax', 'jmp .0']},
            'falls off': {'entry': ['nop']},
            'unknown import': {'entry': ['call   2000 <memcpy@plt>', 'ret']},
            'ifunc': {'entry': ['call   2000 <*ABS*+0xae0d0@plt>', 'ret']},
            'unmodelled': {'entry': ['enter  $0x10,$0x0', 'ret']},
            'leave without frame': {'entry': ['leave', 'ret']},
        }
        for name, fns in cases.items():
            with self.subTest(name):
                with self.assertRaises(Unbounded):
                    bound(fns)

    def test_reviews_bind_to_one_build(self):
        build = check.LIBC_2_44_ARCH
        fns = {'entry': ['call   *%rax', 'ret']}
        check.REVIEWED[(build, 0x1000)] = ('dead-call', 'test')
        try:
            self.assertEqual(bound(fns, build_id=build), RED_ZONE)
            with self.assertRaises(Unbounded):
                bound(fns, build_id='another-build')
        finally:
            del check.REVIEWED[(build, 0x1000)]

    def test_landing_jump_only_in_the_guards_jumpers(self):
        # __builtin_longjmp in x86-64 hosts: the load of %rsp ends the path.
        jump = ['push   %rbp', 'mov    %rsp,%rbp', 'mov    0xa8(%rax),%rcx', 'mov    0x10(%rdx),%rsp',
                'mov    %rax,%rbp', 'jmp    *%rcx']
        for name in check.LANDING_JUMPS:
            with self.subTest(name):
                self.assertEqual(bound({name: jump}, root=name), 8 + RED_ZONE)
        with self.assertRaises(Unbounded):
            bound({'entry': jump})
        # Only in the executable itself, not in a shared object it loads.
        exe, lib = image({'entry': ['ret']}), image({'zorn_guard_trap': jump})
        with self.assertRaises(Unbounded):
            Checker([exe, lib]).bound(lib, lib.addr('zorn_guard_trap'))

    def test_unversioned_definition_interposes(self):
        # A sanitizer runtime defines mmap without a version; ld.so binds the
        # executable's mmap@GLIBC_2.2.5 to it, ahead of libc.
        exe = image({'entry': ['call   2000 <mmap@plt>', 'ret']})
        exe.symbols_from(dynsym((0, 'GLOBAL', 'UND', 'mmap@GLIBC_2.2.5')))
        asan = image({'mmap': ['jmp    *0x10(%rip)']})
        asan.name = 'libasan.so.8'
        asan.symbols_from(dynsym((asan.addr('mmap'), 'WEAK', '13', 'mmap')))
        libc = image({'mmap': ['ret']})
        libc.name = 'libc.so.6'
        libc.symbols_from(dynsym((libc.addr('mmap'), 'GLOBAL', '13', 'mmap@@GLIBC_2.2.5')))
        self.assertEqual(Checker([exe, libc]).bound(exe, exe.addr('entry'))[0], 8 + RED_ZONE)
        with self.assertRaises(Unbounded):
            Checker([exe, asan, libc]).bound(exe, exe.addr('entry'))
        # A definition of another version does not bind.
        other = image({'mmap': ['jmp    *0x10(%rip)']})
        other.name = 'libother.so'
        other.symbols_from(dynsym((other.addr('mmap'), 'GLOBAL', '13', 'mmap@@OTHER_1.0')))
        self.assertEqual(Checker([exe, other, libc]).bound(exe, exe.addr('entry'))[0], 8 + RED_ZONE)

    def test_dispatcher_may_not_enter_a_sanitizer_runtime(self):
        fns = {'zorn_guard_run': ['push   %rbp', 'mov    %rsp,%rbp', 'call   *%rax',
                                'call   <__asan_handle_no_return>', 'call   <zorn_guard_trap>'],
               '__asan_handle_no_return': ['ret'], 'zorn_guard_trap': ['ud2']}
        for entry in check.DISPATCH:
            fns[entry] = ['jmp    *0x8(%rsi)']
        img = image(fns)
        sites = check.dispatch_sites
        check.dispatch_sites = lambda: set(check.DISPATCH)
        try:
            with self.assertRaisesRegex(Unbounded, 'sanitizer runtime'):
                check.dispatch(Checker([img]), img)
            fns['zorn_guard_run'].remove('call   <__asan_handle_no_return>')
            img = image(fns)
            self.assertEqual(check.dispatch(Checker([img]), img), (8 + RED_ZONE, 8 + RED_ZONE))
            # An entry the sources pass that DISPATCH does not know is an unknown edge.
            check.dispatch_sites = lambda: set(check.DISPATCH) | {'call_unknown'}
            with self.assertRaisesRegex(Unbounded, 'unqualified guard entries'):
                check.dispatch(Checker([img]), img)
        finally:
            check.dispatch_sites = sites

    def test_record_lists_identity_and_every_service(self):
        text = record({'host_build_id': 'aa', 'loaded_build_ids': {'libc.so.6': 'bb'},
                       'limit_bytes': LIMIT, 'services_bytes': {'trap': 240, 'dispatch': 560}})
        self.assertEqual(text, 'zorn-host-profile 1\nhost aa\nobject libc.so.6 bb\nlimit 262144\n'
                               'service dispatch 560\nservice trap 240\n')


class FakeHost:
    """A linked host and its libc as qualify() sees them through check.run:
    disassembly, dynamic symbols, build IDs, ldd and --print-platform."""

    HOST, LIBC = '/fake/zorn-host', '/fake/libc.so.6'

    def __init__(self, providers, libc, libc_exports=None, bind_now=True, ldd_extra=''):
        exe = {'zorn_guard_run': ['push   %rbp', 'mov    %rsp,%rbp', 'call   *%rax', 'call   <zorn_guard_trap>'],
               'zorn_guard_trap': ['ud2'], 'zorn_guard_safepoint': ['ret'],
               'api_arena_alloc': ['call   2000 <mmap@plt>', 'ret']}
        for entry in check.DISPATCH:
            exe[entry] = ['jmp    *0x8(%rsi)']
        for name in check.NATIVE:
            exe[name] = ['ret']
        exe.update(providers)
        # Platform imports: the provider functions no other function calls.
        reserved = {'zorn_guard_trap', 'zorn_guard_stack_smash', *check.NATIVE}
        self.imports = sorted(name for name in providers
                              if name not in reserved
                              and not any(f'<{name}>' in line for body in providers.values() for line in body))
        exe_image = image(exe)
        lib_image = image(libc)
        undefined = sorted({line.split('<')[1].split('@plt')[0]
                            for body in exe.values() for line in body if '@plt>' in line})
        exe_syms = [(0, 'GLOBAL', 'UND', f'{name}@GLIBC_2.2.5') for name in undefined]
        exe_syms += [(exe_image.addr(name), 'GLOBAL', '13', name) for name in check.NATIVE]
        exports = sorted(libc) if libc_exports is None else libc_exports
        lib_syms = [(lib_image.addr(name), 'GLOBAL', '13', f'{name}@@GLIBC_2.2.5') for name in exports]
        self.objects = {self.HOST: (listing(exe), dynsym(*exe_syms), 'aa' * 20),
                        self.LIBC: (listing(libc), dynsym(*lib_syms), 'bb' * 20)}
        self.bind_now, self.ldd_extra = bind_now, ldd_extra

    def run(self, *args, cwd=None):
        path = args[-1]
        if args[0] == 'objdump':
            return self.objects[path][0]
        if args[0] == 'ldd':
            return f'\tlibc.so.6 => {self.LIBC} (0x00007f0000000000)\n{self.ldd_extra}'
        if args[0] == 'readelf':
            flag = args[1] if args[1] != '-W' else args[2]
            return {'-h': '  Machine:                           Advanced Micro Devices X86-64',
                    '-n': f'    Build ID: {self.objects[path][2]}',
                    '--dyn-syms': self.objects[path][1],
                    '-d': ' 0x000000000000001e (FLAGS)              BIND_NOW' if self.bind_now else ''}[flag]
        if args[0] == self.HOST and args[1] == '--print-platform':
            return json.dumps({'imports': [{'name': name} for name in self.imports]})
        raise AssertionError(f'unexpected command {args}')

    def qualify(self):
        saved = check.run, check.api_table, check.dispatch_sites
        check.run = self.run
        check.api_table = lambda: {'trap': 'zorn_guard_trap', 'safepoint': 'zorn_guard_safepoint',
                                   'arena_alloc': 'api_arena_alloc'}
        check.dispatch_sites = lambda: set(check.DISPATCH)
        try:
            return check.qualify(self.HOST)
        finally:
            check.run, check.api_table, check.dispatch_sites = saved


def frame(size):
    return [f'sub    ${size:#x},%rsp', f'add    ${size:#x},%rsp', 'ret']


# A service whose own frame is empty and whose callee at depth 0 uses `size`
# bytes is charged 8 (its return address) + 8 (the call) + size + RED_ZONE.
FITS = LIMIT - 8 - 8 - RED_ZONE


class HostProfileTest(unittest.TestCase):
    """stack.host-profile: provider and allocator extent, imports resolved
    before entry, no provider callback into cells (DESIGN §§6, 7.4; A28)."""

    def test_failed_checker_launch_retires_previous_profile(self):
        with tempfile.TemporaryDirectory() as directory:
            host = Path(directory, 'zorn-host')
            profile = host.with_suffix('.profile')
            profile.write_text('previous qualification\n')
            subprocess.run([shutil.which('make'), '-o', str(host), '-W', 'qualification/check.py',
                            f'BUILD={directory}', f'RM={shutil.which("rm")} -f', str(profile)],
                           cwd=check.RUNTIME, env={'PATH': directory}, capture_output=True, check=True)
            self.assertFalse(profile.exists())

    def test_admitted_profile_accounts_every_service(self):
        host = FakeHost({'log_str': ['call   <log_append>', 'ret'], 'log_append': frame(0x40)},
                        {'mmap': frame(0x80)})
        evidence = host.qualify()
        self.assertIsNone(evidence['code'], evidence)
        services = evidence['services_bytes']
        self.assertEqual(services['log_str'], 8 + 8 + 0x40 + RED_ZONE)
        self.assertEqual(services['arena_alloc'], 8 + 8 + 0x80 + RED_ZONE)
        self.assertEqual(set(services), {'trap', 'safepoint', 'arena_alloc', 'log_str', 'dispatch',
                                         'dispatch_trap', *check.NATIVE})
        self.assertIn('mmap', evidence['imports_bound'])

    def test_allocator_extent_in_a_shared_object_is_charged(self):
        # The host allocator's own frame is empty; its libc callee decides.
        for size, admitted in ((FITS, True), (FITS + 1, False)):
            with self.subTest(size=size):
                evidence = FakeHost({}, {'mmap': frame(size)}).qualify()
                self.assertEqual(evidence['services_bytes']['arena_alloc'], LIMIT + size - FITS)
                self.assertEqual(evidence['code'] is None, admitted, evidence)
                self.assertEqual(evidence['over_budget'], [] if admitted else ['arena_alloc'])

    def test_provider_extent_is_charged_transitively(self):
        # A provider reaches its deepest frame two calls down, through libc.
        for size, admitted in ((FITS - 8 - 0x10, True), (FITS - 8 - 0x10 + 1, False)):
            with self.subTest(size=size):
                host = FakeHost({'clock_now': ['sub    $0x10,%rsp', 'call   <read_clock>', 'add    $0x10,%rsp',
                                               'ret'],
                                 'read_clock': ['call   2000 <clock_gettime@plt>', 'ret']},
                                {'mmap': frame(0x10), 'clock_gettime': frame(size)})
                evidence = host.qualify()
                self.assertEqual(evidence['code'] is None, admitted, evidence)
                self.assertEqual(evidence['over_budget'], [] if admitted else ['clock_now'])

    def test_provider_tail_call_into_libc_is_charged(self):
        # A tail jump into another object runs the callee in the provider's place.
        for size, admitted in ((LIMIT - 8 - RED_ZONE, True), (LIMIT - 8 - RED_ZONE + 1, False)):
            with self.subTest(size=size):
                host = FakeHost({'log_str': ['jmp    2000 <write@plt>']},
                                {'mmap': frame(0x10), 'write': frame(size)})
                evidence = host.qualify()
                self.assertEqual(evidence['services_bytes']['log_str'], 8 + size + RED_ZONE)
                self.assertEqual(evidence['code'] is None, admitted, evidence)

    def test_imports_resolved_before_entry(self):
        provider = {'log_str': ['call   2000 <write@plt>', 'ret']}
        libc = {'mmap': frame(0x10), 'write': frame(0x10)}
        self.assertIsNone(FakeHost(provider, libc).qualify()['code'])
        # Lazy binding would run the dynamic linker on the cell stack at first call.
        lazy = FakeHost(provider, libc, bind_now=False).qualify()
        self.assertFalse(lazy['bind_now'])
        self.assertEqual(lazy['code'], 'E_TARGET_UNSUPPORTED')
        # An import that no loaded object defines has no bound.
        missing = FakeHost(provider, libc, libc_exports=['mmap']).qualify()
        self.assertEqual(missing['code'], 'E_TARGET_UNSUPPORTED')
        self.assertIsNone(missing['services_bytes']['log_str'])
        self.assertIn('unresolved import write', missing['unbounded']['log_str'])
        # A run-time (IFUNC) selection is not resolved before entry either.
        host = FakeHost(provider, libc)
        text, syms, build = host.objects[host.LIBC]
        host.objects[host.LIBC] = (text, syms.replace(' FUNC GLOBAL DEFAULT 13 write@@', ' IFUNC GLOBAL DEFAULT 13 write@@'),
                                   build)
        ifunc = host.qualify()
        self.assertIsNone(ifunc['services_bytes']['log_str'])
        self.assertIn('IFUNC', ifunc['unbounded']['log_str'])
        # A library the loader cannot find refuses the whole profile.
        with self.assertRaises(ValueError):
            FakeHost(provider, libc, ldd_extra='\tlibmissing.so => not found\n').qualify()

    def test_no_provider_callback_into_cells(self):
        libc = {'mmap': frame(0x10), 'qsort': ['call   *%rcx', 'ret']}
        callbacks = {
            'function pointer': {'map_each': ['call   *%rsi', 'ret']},
            'tail call through a pointer': {'map_each': ['jmp    *%rsi']},
            'through a dispatch entry': {'map_each': ['call   <call_step>', 'ret']},
            'through libc': {'map_each': ['call   2000 <qsort@plt>', 'ret']},
        }
        for name, provider in callbacks.items():
            with self.subTest(name):
                evidence = FakeHost(provider, libc).qualify()
                self.assertEqual(evidence['code'], 'E_TARGET_UNSUPPORTED')
                self.assertIsNone(evidence['services_bytes']['map_each'])
                self.assertRegex(evidence['unbounded']['map_each'], 'indirect (call|jump)')
        # The same edges are refused in the allocator and the safepoint service.
        host = FakeHost({}, libc)
        host.objects[host.HOST] = (host.objects[host.HOST][0].replace(
            'call   2000 <mmap@plt>', 'call   *%rdx'), *host.objects[host.HOST][1:])
        evidence = host.qualify()
        self.assertIsNone(evidence['services_bytes']['arena_alloc'])
        self.assertEqual(evidence['code'], 'E_TARGET_UNSUPPORTED')

    def test_builtin_landing_qualifies_without_reviewed_libc_edges(self):
        # A host using __builtin_longjmp in zorn_guard_trap and zorn_guard_stack_smash
        # qualifies with zero reviewed_edges regardless of libc's build ID.
        jump = ['push   %rbp', 'mov    %rsp,%rbp', 'mov    0xa8(%rax),%rcx',
                'mov    0xb0(%rax),%rsp', 'mov    %rdx,%rbp', 'jmp    *%rcx']
        host = FakeHost({
            'zorn_guard_trap': jump,
            'zorn_guard_stack_smash': jump,
            '__stack_chk_fail': ['call   <zorn_guard_stack_smash>', 'ud2'],
        }, {'mmap': frame(0x10)})
        evidence = host.qualify()
        self.assertIsNone(evidence['code'], evidence)
        self.assertEqual(evidence['reviewed_edges'], [])
        self.assertEqual(len(evidence['landing_jumps']), 2)
        self.assertTrue(any('<zorn_guard_trap+' in j for j in evidence['landing_jumps']))
        self.assertTrue(any('<zorn_guard_stack_smash+' in j for j in evidence['landing_jumps']))


if __name__ == '__main__':
    unittest.main()
