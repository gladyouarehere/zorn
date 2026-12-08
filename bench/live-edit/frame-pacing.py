#!/usr/bin/env python3
"""Measure native raw-frame pacing through a code edit on a private software display."""
import argparse
from concurrent.futures import ThreadPoolExecutor
from contextlib import ExitStack
import json
import math
import os
from pathlib import Path
import platform
import select
import shlex
import subprocess as sp
import tempfile
import time

from grid_baseline import CLI, ROOT, Host, now, stop

HZ = 60
SECOND = 1_000_000_000
SIZES = [(320, 200), (1920, 1080), (3840, 2160), (7680, 4320)]

# Pinned XID, private X server, one XTest press/release per byte on stdin. Sample
# only small patches; a full XGetImage would add a 133 MB copy to every 8K probe.
ORACLE = r'''
#define _GNU_SOURCE
#include <X11/Xutil.h>
#include <X11/extensions/XTest.h>
#include <X11/keysym.h>
#include <poll.h>
#include <sys/socket.h>
#include <time.h>
#include <unistd.h>
#include "xvfb-window.h"

static unsigned long long ns(void) {
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return t.tv_sec * 1000000000ull + t.tv_nsec;
}

static unsigned long probe(Display *d, Window w, int x, int y, int *bad) {
    XImage *im = XGetImage(d, w, x, y, 2, 2, AllPlanes, ZPixmap);
    if (!im || xvfb_x_error) { fputs("XGetImage failed\n", stderr); exit(1); }
    unsigned long first = XGetPixel(im, 0, 0) & 0xffffff;
    for (int j = 0; j < 2; ++j) for (int i = 0; i < 2; ++i) {
        int px = x+i, py = y+j;
        if (!px && !py) continue; /* sequence/phase/input marker */
        unsigned long rgb = (px%2 ? 0xff0000 : 0) | (py%2 ? 0xff00 : 0) | ((px+py)%3 ? 0 : 255);
        if ((XGetPixel(im, i, j) & 0xffffff) != rgb) *bad = 1;
    }
    XDestroyImage(im);
    return first;
}

int main(int argc, char **argv) {
    if (argc != 5) return 1;
    Display *d = XOpenDisplay(argv[1]);
    struct ucred peer;
    socklen_t len = sizeof peer;
    if (!d || getsockopt(ConnectionNumber(d), SOL_SOCKET, SO_PEERCRED, &peer, &len) || peer.pid != atoi(argv[2])) {
        fputs("not the private Xvfb\n", stderr); return 1;
    }
    int width = atoi(argv[3]), height = atoi(argv[4]);
    xvfb_install_error_handler();
    Window w = None;
    for (int i = 0; i < 500 && !w; ++i) {
        w = find_xvfb_window(d, None, width, height);
        if (!w) usleep(10000);
    }
    XWindowAttributes a;
    if (!w || !XGetWindowAttributes(d, w, &a) || a.depth != 24 || a.visual->red_mask != 0xff0000 ||
        a.visual->green_mask != 0xff00 || a.visual->blue_mask != 255) {
        fputs("native 24-bit RGB drawable unavailable\n", stderr); return 1;
    }
    XSetInputFocus(d, w, RevertToPointerRoot, CurrentTime);
    XSync(d, False);
    KeyCode key = XKeysymToKeycode(d, XK_Right);
    if (!key || xvfb_x_error) return 1;
    setvbuf(stdout, NULL, _IOLBF, 0);
    puts("READY");
    unsigned long last = 0;
    for (;;) {
        struct pollfd p = { STDIN_FILENO, POLLIN, 0 };
        int ready = poll(&p, 1, 1);
        if (ready < 0) return 1;
        if (ready) {
            char byte;
            if (read(STDIN_FILENO, &byte, 1) != 1) break;
            unsigned long long at = ns();
            if (!XTestFakeKeyEvent(d, key, True, 0) || !XTestFakeKeyEvent(d, key, False, 0)) return 1;
            XSync(d, False);
            if (xvfb_x_error) return 1;
            printf("K %llu\n", at);
        }
        int bad = 0;
        unsigned long marker = probe(d,w,0,0,&bad);
        if (!(marker >> 16) || marker == last) continue;
        probe(d,w,width-2,0,&bad); probe(d,w,0,height-2,&bad);
        probe(d,w,width-2,height-2,&bad); probe(d,w,width/2,height/2,&bad);
        if (probe(d,w,0,0,&bad) != marker) continue; /* changed during readback */
        if (bad) { fputs("native pixel mismatch\n", stderr); return 1; }
        printf("F %lu %lu %lu %llu\n", marker >> 16, (marker >> 8) & 255, marker & 255, ns());
        last = marker;
    }
    XCloseDisplay(d);
    return 0;
}
'''

PATCH_FUNCTION = "fn phase() -> u8 { return 255; }"


def cell_source(width, height):
    return f'''struct Window {{ unused: u8 }}
extern "C" fn zorn_window_open(width: u32, height: u32) caps [window] -> Handle<Window>;
extern "C" fn zorn_window_next(h: Handle<Window>) caps [window] -> i64;
extern "C" fn zorn_window_present(h: Handle<Window>, in pixels: Bytes, width: u32, height: u32) caps [window] -> i64;
extern "C" fn zorn_window_close(h: Handle<Window>) caps [window] -> bool;

struct Counts {{ accepted: u64, again: u64, keys: u64 }}
struct Pace {{ window: Handle<Window>, pixels: Bytes, counts: Counts }}
cell pace {{ state: Pace; caps: [window]; }}

fn phase() -> u8 {{ return 0; }}

fn pace.init() caps [window] -> Pace {{
    let window = zorn_window_open({width}u32, {height}u32);
    let mut pixels = bytes_new();
    for y in 0usize..{height}usize {{
        let mut green: u8 = 0;
        if y % 2usize != 0 {{ green = 255; }}
        for x in 0usize..{width}usize {{
            let mut red: u8 = 0;
            let mut blue: u8 = 0;
            if x % 2usize != 0 {{ red = 255; }}
            if (x + y) % 3usize == 0 {{ blue = 255; }}
            bytes_push(inout pixels, red);
            bytes_push(inout pixels, green);
            bytes_push(inout pixels, blue);
            bytes_push(inout pixels, 255);
        }}
    }}
    return Pace {{ window: window, pixels: move pixels,
                   counts: Counts {{ accepted: 0, again: 0, keys: 0 }} }};
}}

fn pace.step(inout s: Pace, dt: f64) caps [window] -> void {{
    while true {{
        let event = zorn_window_next(s.window);
        if event == -11 {{ break; }}
        assert event > 0;
        let kind = event >> 48u32;
        let key = (event >> 24u32) & 16777215;
        assert kind != 4 && kind != 5;
        if kind == 1 && key == 79 {{ s.counts.keys += 1; }}
    }}
    bytes_set(inout s.pixels, 0usize, cast<u8>(s.counts.accepted + 1));
    bytes_set(inout s.pixels, 1usize, phase());
    bytes_set(inout s.pixels, 2usize, cast<u8>(s.counts.keys));
    let result = zorn_window_present(s.window, in s.pixels, {width}u32, {height}u32);
    if result == 0 {{ s.counts.accepted += 1; }}
    else {{ assert result == -11; s.counts.again += 1; }}
}}

fn pace.destroy(inout s: Pace) caps [window] -> void {{
    assert zorn_window_close(s.window);
}}
'''


def sleep_until(at):
    delay = at - now()
    if delay > 0:
        time.sleep(delay / SECOND)


def intervals(stamps, start, slots, patch):
    gaps = [b - a for a, b in zip(stamps, stamps[1:])]
    if any(n <= 0 for n in gaps):
        raise ValueError('non-monotonic frame evidence')
    ordered = sorted(gaps)
    occupied = {(at-start)*HZ//SECOND for at in stamps if 0 <= (at-start)*HZ < slots*SECOND}
    crossing = [b-a for a, b in zip(stamps, stamps[1:]) if patch and a < patch[1] and b > patch[0]]
    return dict(distinct_frames=len(stamps), missed_60hz_slots=slots-len(occupied),
                interval_ns={p: ordered[math.ceil(q*len(gaps))-1] if gaps else None
                             for p, q in [('p50', .50), ('p95', .95), ('p99', .99), ('max', 1)]},
                largest_patch_gap_ns=max(crossing) if crossing and stamps[0] <= patch[0]
                                     and stamps[-1] >= patch[1] else None)


def summarize(width, height, start, slots, ticks, frames, observed, injections, events, counts, patch):
    accepted = {t['seq']: t for t in ticks if t['accepted']}
    ids = list(accepted)
    presented = [f['seq'] for f in frames]
    seen = [i for i, _, _, _ in observed]
    issues = []
    if ids != list(range(2, 2+len(ids))) or counts['accepted'] != 1+len(ids) or (
            counts['again'] != len(ticks)-len(ids)):
        issues.append('host sequence/counters disagree')
    if presented != ids or any(f['width'] != width or f['height'] != height or not
                               (0 < f['recv_ns'] <= f['submit_ns'] <= f['present_ns']) for f in frames):
        issues.append('missing, out-of-order or non-native provider frame')
    if seen != ids or len(seen) < 2:
        issues.append('not every distinct native image independently observed')
    phase = [g for _, g, _, _ in observed]
    if (patch and (not phase or phase[0] != 0 or phase[-1] != 255 or phase != sorted(phase))) or any(
            g not in ((0, 255) if patch else (0,)) for g in phase):
        issues.append('original and requested code effect not proven')
    keys = [k for _, _, k, _ in observed]
    if (len(injections) != 4 or len(events) != 4 or counts['keys'] != 4 or not keys or keys[-1] != 4
            or keys != sorted(keys) or any(t > e['arrival_ns'] or e['arrival_ns'] > e['sent_ns']
                                          for t, e in zip(injections, events))
            or any(k > sum(t <= at for t in injections) for _, _, k, at in observed)):
        issues.append('continuous Right input not proven')
    if patch and not any(patch[0] <= t <= patch[1] for t in injections):
        issues.append('no input injection during edit')
    stages = {name: intervals(times, start, slots, patch) for name, times in (
        ('host_accepted', [t['tick_reply_ns'] for t in accepted.values()]),
        ('provider_presented', [f['present_ns'] for f in frames]),
        ('image_observed', [at for _, _, _, at in observed]))}
    if patch and any(s['largest_patch_gap_ns'] is None for s in stages.values()):
        issues.append('patch not bracketed by frames at every stage')
    missed = any(s['missed_60hz_slots'] for s in stages.values())
    size = 4*width*height
    return dict(status='missing_proof' if issues else 'missed_target' if missed else 'met_target', issues=issues,
                stages=stages, tick_attempts=len(ticks), backpressure=counts['again'],
                peak_in_flight_payload_bytes=size if ids else 0,
                known_full_frame_copies_per_present=2, known_memcpy_bytes_per_present=2*size,
                converted_drawable_bytes_per_present=size, backend_copy_bytes_per_present=None,
                patch_ns=patch, ticks=ticks, provider_frames=frames, observed_id_phase_keys_ns=observed,
                input_inject_ns=injections, input_provider_events=events, cell_counts=counts)


def launch(stack, args, **kwargs):
    proc = sp.Popen(args, **kwargs)
    for stream in (proc.stdin, proc.stdout, proc.stderr):
        if stream is not None:
            stack.callback(stream.close)
    stack.callback(stop, proc)
    return proc


def line(proc, timeout):
    if not select.select([proc.stdout], [], [], timeout)[0]:
        raise RuntimeError(f'{proc.args[0]} readiness timeout')
    text = proc.stdout.readline()
    if not text:
        raise RuntimeError(f'{proc.args[0]} exited before ready')
    return text.decode().strip()


def cli(*args, env=None):
    p = sp.run([CLI, '--json', *args], env=env, capture_output=True, timeout=60)
    if p.returncode:
        raise RuntimeError((p.stdout+p.stderr).decode(errors='replace'))
    return json.loads(p.stdout)['result']


def trial(stack, d, helper, bundle, width, height, slots, edit, inspector):
    display = launch(stack, ['sh', '-c', '''. "$1"
trap 'kill "$xvfb_pid"; wait "$xvfb_pid"; exit' TERM INT
xvfb_start "$2" -screen 0 "$3" -fakescreenfps 60 -nolisten tcp -noreset || { cat "$2/xvfb.log" >&2; exit 1; }
printf '%s %s\\n' "$xvfb_display" "$xvfb_pid"; wait "$xvfb_pid"''', 'xvfb',
                             ROOT/'tests/e2e/lib/xvfb.sh', d, f'{width}x{height}x24'], stdout=sp.PIPE)
    display_name, xvfb_pid = line(display, 15).split()
    address, trace = d/'w.sock', d/'trace'
    env = dict(os.environ, DISPLAY=display_name, XAUTHORITY=str(d/'auth'), SDL_VIDEODRIVER='x11',
               ZORN_WINDOW_SOCKET=str(address), ZORN_WINDOW_FRAME_BUDGET=str(width*height*4),
               ZORN_RUNTIME_DIR=str(d))
    provider = launch(stack, [ROOT/'providers/window/build/zorn-window', '--trace', trace], env=env)
    until = now()+3*SECOND
    while not address.is_socket():
        if provider.poll() is not None or now() > until:
            raise RuntimeError('window provider did not start')
        time.sleep(.005)
    process = launch(stack, [ROOT/'runtime/build/zorn-host', bundle['binary'], '--socket-dir', d,
                             '--grant', 'window', '--paused', '--step-deadline-ms', '60000',
                             '--mem-limit', '1073741824'], env=env, stdout=sp.PIPE)
    addr = json.loads(line(process, 60))['socket']
    host = stack.enter_context(Host(addr))
    arena_path, = [p for p in Path(f'/proc/{process.pid}/fd').iterdir() if 'memfd:zorn-window-frames' in os.readlink(p)]
    arena = stack.enter_context(arena_path.open('rb', buffering=0))
    if os.fstat(arena.fileno()).st_size != ((width*height*4+65535)//65536+1)*65536:
        raise RuntimeError('unexpected ring capacity')
    # The paused host is the sole writer of seq; after tick returns it cannot change until the next tick.
    oracle = launch(stack, [helper, display_name, xvfb_pid, str(width), str(height)], env=env,
                    stdin=sp.PIPE, stdout=sp.PIPE, bufsize=0)
    if line(oracle, 8) != 'READY':
        raise RuntimeError('pixel oracle not ready')
    host.call('tick', count=1)
    if line(oracle, 5).split()[:4] != ['F', '1', '0', '0']:
        raise RuntimeError('warm-up native pixels not proven')
    patch_path = d/'phase.zorn'
    patch_path.write_text(f"patch pace base #{bundle['ir_hash']} {{ {PATCH_FUNCTION} }}\n")
    ticks, seq = [], 1
    start = now()+40_000_000
    def replay():
        for slot in (3, slots//4+1, slots//2, 3*slots//4):
            sleep_until(start+slot*SECOND//HZ)
            oracle.stdin.write(b'k')
    def apply():
        sleep_until(start+(slots//4)*SECOND//HZ)
        begin = now()
        cli('patch', addr, patch_path, '--probation-ticks', '0', env=env)
        return [begin, now()]
    with ThreadPoolExecutor(max_workers=2) as pool:
        inputs = pool.submit(replay)
        update = pool.submit(apply) if edit else None
        slot = 0
        while slot < slots:
            sleep_until(start+slot*SECOND//HZ)
            request = now()
            if (request-start)*HZ >= slots*SECOND:
                break
            host.call('tick', count=1)
            reply = now()
            current = int.from_bytes(os.pread(arena.fileno(), 8, 16), 'little')
            tick = dict(tick_request_ns=request, tick_reply_ns=reply, accepted=current != seq, seq=current)
            if inspector:
                timing = host.call('inspect', brief=True)['timing']
                tick.update(step_start_ns=timing['last_step_start_ns'], step_end_ns=timing['last_step_end_ns'])
            ticks.append(tick)
            seq = current
            slot = max(slot+1, math.ceil((now()-start)*HZ/SECOND))
        inputs.result()
        patch = update.result() if update else None
    counts = host.call('state', path='counts')['value']
    # Drain only the last already-submitted frame. Late observations stay outside their deadline slots.
    observed, injections = [], []
    until = now()+3*SECOND
    while (not observed or observed[-1][0] != seq or len(injections) < 4) and now() < until:
        if not select.select([oracle.stdout], [], [], .05)[0]:
            continue
        record = oracle.stdout.readline().split()
        if not record:
            raise RuntimeError('pixel/input oracle exited during measurement')
        if record[0] == b'K':
            injections.append(int(record[1]))
        else:
            observed.append(list(map(int, record[1:])))
    oracle.stdin.close()
    if oracle.wait(timeout=3):
        raise RuntimeError('pixel/input oracle failed')
    until = now()+3*SECOND
    while int.from_bytes(os.pread(arena.fileno(), 8, 576), 'little') != seq and now() < until:
        time.sleep(.001)
    records = [json.loads(row) for row in trace.read_text().splitlines()]
    frames = [r for r in records if r['stage'] == 'window_frame' and r['seq'] > 1]
    events = [r for r in records if r['stage'] == 'window_event' and r['kind'] == 1 and r['a'] == 79]
    return dict(start_ns=start, **summarize(width,height,start,slots,ticks,frames,observed,injections,events,counts,patch))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--profile', required=True, choices=['smoke','native-4k-8k'])
    profile = parser.parse_args().profile
    slots = 64 if profile == 'smoke' else 120
    rows = []
    report = dict(profile=profile, target_refresh_hz=HZ, tick_target_hz=HZ, slots=slots,
                  render_path='SDL2 X11 software window surface / private Xvfb -fakescreenfps 60',
                  physical_scanout='not measured', cpu=platform.machine(), kernel=platform.release(),
                  affinity=sorted(os.sched_getaffinity(0)), contention='ambient; no synthetic load', rows=rows)
    with tempfile.TemporaryDirectory(prefix='pace-') as tmp:
        root = Path(tmp)
        helper = root/'oracle'
        errors = (OSError, RuntimeError, ValueError, sp.SubprocessError)
        setup_error = None
        try:
            flags = sp.check_output(['pkg-config','--cflags','--libs','x11','xtst'], text=True).split()
            sp.run([*shlex.split(os.environ.get('CC','cc')), '-std=c17','-O2','-Wall','-Wextra','-Werror',
                    '-I',ROOT/'tests/e2e/linux-language','-x','c','-', '-o',helper,*flags],
                   input=ORACLE, text=True, check=True)
            report['sdl2'] = sp.check_output(['pkg-config','--modversion','sdl2'], text=True).strip()
            report['revision'] = sp.check_output(['git','-C',ROOT,'rev-parse','HEAD'], text=True).strip()
            report['cpu_model'] = next((s.split(':',1)[1].strip() for s in Path('/proc/cpuinfo').read_text().splitlines()
                                        if s.startswith('model name')), None)
        except errors as e:
            setup_error = str(e)
        for width, height in SIZES[:1] if profile == 'smoke' else SIZES:
            source = root/f'pace-{width}.zorn'
            source.write_text(cell_source(width,height))
            build_error = setup_error
            if not build_error:
                try:
                    bundle = cli('build',source)
                except errors as e:
                    build_error = str(e)
            for edit in (False, True):
                for inspector in (False, True):
                    row = dict(width=width,height=height,edit=edit,inspector=inspector,load_before=os.getloadavg())
                    rows.append(row)
                    try:
                        if build_error:
                            raise RuntimeError(build_error)
                        with tempfile.TemporaryDirectory(dir=root) as d, ExitStack() as stack:
                            row.update(trial(stack,Path(d),helper,bundle,width,height,slots,edit,inspector))
                    except errors as e:
                        row.update(status='missing_proof',issues=[str(e)])
                    row['load_after'] = os.getloadavg()
    print(json.dumps(report))
    return int(any(r['status'] == 'missing_proof' for r in rows))


if __name__ == '__main__':
    raise SystemExit(main())
