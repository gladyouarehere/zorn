#!/bin/sh
# Run from the repository root: sh tests/e2e/linux-language/poll.sh
. "${E2E_LIB:=$(cd "$(dirname "$0")/../lib" && pwd)}/common.sh"
[ "$(uname -s)" = Linux ] || e2e_skip 'eventfd requires Linux'
e2e_init

cat >"$E2E_TMP/timer.zorn" <<'ZORN'
extern "C" fn zorn_poll_timer(id: u64, ms: u32) caps [poll] -> i64;
extern "C" fn zorn_poll_cancel(id: u64) caps [poll] -> bool;
extern "C" fn zorn_poll_next() caps [poll] -> i64;
extern "C" fn zorn_poll_wait(ms: u32) caps [poll] -> void;
struct TimerState { fired: i64, timeouts: i64, unexpected: i64 }
cell timer { state: TimerState; caps: [poll]; }
fn timer.init() caps [poll] -> TimerState {
    assert zorn_poll_timer(1, 300000) == 0;
    zorn_poll_wait(600000);
    return TimerState { fired: 0, timeouts: 0, unexpected: 0 };
}
fn timer.step(inout s: TimerState, dt: f64) caps [poll] -> void {
    s.unexpected += zorn_poll_next();
    zorn_poll_wait(60000);
}
ZORN

e2e_start "$E2E_TMP/timer.zorn"
timer=$E2E_ID
zr inspect "$timer" --brief
assert_exit 0
assert_field "$ZORN_OUT" result.tick 0
sleep 0.1
zr inspect "$timer" --brief
assert_exit 0
assert_field "$ZORN_OUT" result.tick 0

# A failed probation must not cancel the original timer or retain its own wait.
cat >"$E2E_TMP/bad-template.zorn" <<'ZORN'
patch timer base #{{ir_hash}} {
    fn timer.step(inout s: TimerState, dt: f64) caps [poll] -> void {
        assert zorn_poll_cancel(1);
        assert zorn_poll_timer(9, 0) == 0;
        zorn_poll_wait(0);
        assert false;
    }
}
ZORN
e2e_template "$E2E_TMP/bad-template.zorn" "$E2E_TMP/bad.zorn" "$timer"
zr patch "$timer" "$E2E_TMP/bad.zorn" --probation-ticks 1
assert_exit 4
assert_field "$ZORN_OUT" error.code E_PROBATION_TRAP

# The timer-only cell is still asleep, but a code edit completes immediately.
cat >"$E2E_TMP/good-template.zorn" <<'ZORN'
patch timer base #{{ir_hash}} {
    fn timer.step(inout s: TimerState, dt: f64) caps [poll] -> void {
        let event = zorn_poll_next();
        if event == 2 {
            s.fired += 10;
            zorn_poll_wait(80);
        } else {
            if event == 0 { s.timeouts += 1; } else { s.unexpected += event; }
            zorn_poll_wait(60000);
        }
    }
}
ZORN
e2e_template "$E2E_TMP/good-template.zorn" "$E2E_TMP/good.zorn" "$timer"
zr patch "$timer" "$E2E_TMP/good.zorn" --probation-ticks 0
assert_exit 0
zr exec "$timer" 'assert zorn_poll_cancel(1); assert !zorn_poll_cancel(9); assert zorn_poll_timer(3, 0) == 0; assert zorn_poll_cancel(3); assert zorn_poll_timer(2, 0) == 0;'
assert_exit 0

wait_field() {
    target=$1 field=$2 expected=$3
    attempts=0
    while [ "$attempts" -lt 100 ]; do
        zr state "$target"
        assert_exit 0
        value=$(json_field "$ZORN_OUT" "result.value.$field") || e2e_fail "missing $field"
        [ "$value" = "$expected" ] && return 0
        attempts=$((attempts + 1))
        sleep 0.05
    done
    e2e_fail "$field did not become $expected: $ZORN_OUT"
}
wait_field "$timer" fired 10
wait_field "$timer" timeouts 1
zr state "$timer"
assert_exit 0
assert_field "$ZORN_OUT" result.value.unexpected 0
e2e_stop "$timer"

cat >"$E2E_TMP/events.zorn" <<'ZORN'
struct EventCounter { unused: u8 }
extern "C" fn zorn_event_open() caps [event] -> Handle<EventCounter>;
extern "C" fn zorn_event_add(h: Handle<EventCounter>, n: u64) caps [event] -> i64;
extern "C" fn zorn_event_take(h: Handle<EventCounter>) caps [event] -> i64;
extern "C" fn zorn_poll_watch_event(h: Handle<EventCounter>, id: u64) caps [event] -> i64;
extern "C" fn zorn_poll_timer(id: u64, ms: u32) caps [poll] -> i64;
extern "C" fn zorn_poll_next() caps [poll] -> i64;
extern "C" fn zorn_poll_wait(ms: u32) caps [poll] -> void;
struct EventState { a: Handle<EventCounter>, b: Handle<EventCounter>, order: i64 }
cell ready { state: EventState; caps: [event, poll]; }
fn ready.init() caps [event, poll] -> EventState {
    let a = zorn_event_open();
    let b = zorn_event_open();
    assert zorn_poll_watch_event(a, 9) == 0;
    assert zorn_poll_watch_event(b, 2) == 0;
    zorn_poll_wait(60000);
    return EventState { a: a, b: b, order: 0 };
}
fn ready.step(inout s: EventState, dt: f64) caps [event, poll] -> void {
    let mut event = zorn_poll_next();
    while event > 0 {
        s.order = s.order * 10 + event;
        if event == 2 { assert zorn_event_take(s.b) == 1; }
        if event == 9 { assert zorn_event_take(s.a) == 1; }
        event = zorn_poll_next();
    }
    zorn_poll_wait(60000);
}
ZORN
e2e_start "$E2E_TMP/events.zorn"
events=$E2E_ID
# Both descriptors and a timer become ready in one atomic cell invocation.
zr exec "$events" 'assert zorn_event_add(state.a, 1) == 0; assert zorn_event_add(state.b, 1) == 0; assert zorn_poll_timer(3, 0) == 0;'
assert_exit 0
wait_field "$events" order 239
# Replaying the same recorded inputs yields the same delivery order.
zr exec "$events" 'assert zorn_poll_watch_event(state.a, 9) == 0; assert zorn_poll_watch_event(state.b, 2) == 0; assert zorn_event_add(state.a, 1) == 0; assert zorn_event_add(state.b, 1) == 0; assert zorn_poll_timer(3, 0) == 0;'
assert_exit 0
wait_field "$events" order 239239
e2e_stop "$events"
e2e_assert_clean
echo 'PASS poll: idle live edits, timeout, cancellation, rollback, simultaneous events and recorded order'
