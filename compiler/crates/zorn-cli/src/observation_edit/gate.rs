use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::process::CommandExt;
use std::process::Command;

use serde_json::Value;

use super::{EditError, Guard, Request, select_frame_pinned};
use crate::window_scene::FrameSource;

/// The private frontend endpoint for exactly one standalone host.
pub struct FrameGate {
    socket: Option<OwnedFd>,
    nonce: u64,
}

#[derive(PartialEq, Eq, Debug)]
enum Response { Sent(bool), Cancelled, Broken }

impl FrameGate {
    /// Arrange for the returned host endpoint to be inherited by `command`.
    /// Drop that endpoint in the frontend immediately after spawning the command.
    pub fn channel(command: &mut Command) -> io::Result<(Self, OwnedFd)> {
        let mut fds = [-1; 2];
        if unsafe { libc::socketpair(libc::AF_UNIX, libc::SOCK_SEQPACKET | libc::SOCK_CLOEXEC, 0, fds.as_mut_ptr()) } < 0 {
            return Err(io::Error::last_os_error());
        }
        let socket = unsafe { OwnedFd::from_raw_fd(fds[0]) };
        let host = unsafe { OwnedFd::from_raw_fd(fds[1]) };
        let fd = host.as_raw_fd();
        command.env("ZORN_OBSERVATION_GUARD_FD", fd.to_string());
        unsafe {
            command.pre_exec(move || {
                let flags = libc::fcntl(fd, libc::F_GETFD);
                if flags < 0 || libc::fcntl(fd, libc::F_SETFD, flags & !libc::FD_CLOEXEC) < 0 {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            });
        }
        Ok((Self { socket: Some(socket), nonce: 0 }, host))
    }

    pub(super) fn call(
        &mut self, frames: &mut dyn FrameSource, req: &Request, guard: &Guard,
        dispatch: impl FnOnce(u64) -> Result<Value, EditError>,
    ) -> Result<Value, EditError> {
        let stale = || EditError::stale_selection("frame");
        let Some(nonce) = self.nonce.checked_add(1).filter(|n| *n != 0) else {
            self.socket = None;
            return Err(stale());
        };
        let Some(socket) = self.socket.as_ref() else { return Err(stale()) };
        let fd = socket.as_raw_fd();
        let cancel_fd = unsafe { libc::eventfd(0, libc::EFD_CLOEXEC | libc::EFD_NONBLOCK) };
        if cancel_fd < 0 { self.socket = None; return Err(stale()); }
        let cancel = unsafe { OwnedFd::from_raw_fd(cancel_fd) };
        self.nonce = nonce;
        let (result, response) = std::thread::scope(|scope| {
            let responder = scope.spawn(|| respond(fd, cancel_fd, nonce, frames, req, guard));
            let result = dispatch(nonce);
            let one = 1u64.to_ne_bytes();
            unsafe { libc::write(cancel_fd, one.as_ptr().cast(), one.len()); }
            (result, responder.join().unwrap_or(Response::Broken))
        });
        if response == Response::Broken || result.as_ref().is_err_and(|e| e.code == "E_TRANSPORT")
            || (result.is_ok() && response != Response::Sent(true)) {
            self.socket = None;
        }
        drop(cancel);
        if result.is_ok() && response != Response::Sent(true) { return Err(stale()); }
        result
    }
}

fn respond(fd: i32, cancel: i32, nonce: u64, frames: &mut dyn FrameSource, req: &Request, guard: &Guard) -> Response {
    let mut poll = [
        libc::pollfd { fd, events: libc::POLLIN, revents: 0 },
        libc::pollfd { fd: cancel, events: libc::POLLIN, revents: 0 },
    ];
    // The host's deadline starts at its gate, not while the request is queued.
    let ready = unsafe { libc::poll(poll.as_mut_ptr(), poll.len() as _, -1) };
    if ready > 0 && poll[0].revents == 0 && poll[1].revents & libc::POLLIN != 0 {
        return Response::Cancelled;
    }
    let mut bytes = [0u8; 8];
    if ready <= 0 || poll[0].revents != libc::POLLIN
        || unsafe { libc::recv(fd, bytes.as_mut_ptr().cast(), bytes.len(), libc::MSG_TRUNC | libc::MSG_DONTWAIT) } != 8
        || u64::from_ne_bytes(bytes) != nonce {
        unsafe { libc::shutdown(fd, libc::SHUT_RDWR); }
        return Response::Broken;
    }
    let selection = select_frame_pinned(frames, req, &req.base).ok();
    let exact = selection.as_ref().is_some_and(|located| {
        matches!(located.status, "ok" | "scope_mismatch")
            && located.target.as_ref().and_then(|t| t.object.as_ref()) == Some(&guard.object)
            && located.owner() == Some(&guard.owner)
    });
    let sequence = if exact { frames.guard_sequence(&req.frame, &req.base).ok() } else { None };
    let accepted = matches!(sequence, Some(None) | Some(Some(1..)));
    let mut reply = [0u8; 24];
    reply[..8].copy_from_slice(&nonce.to_ne_bytes());
    reply[8..16].copy_from_slice(&(accepted as u64).to_ne_bytes());
    reply[16..].copy_from_slice(&sequence.flatten().unwrap_or(0).to_ne_bytes());
    if unsafe { libc::send(fd, reply.as_ptr().cast(), reply.len(), libc::MSG_NOSIGNAL | libc::MSG_DONTWAIT) } != reply.len() as isize {
        unsafe { libc::shutdown(fd, libc::SHUT_RDWR); }
        return Response::Broken;
    }
    Response::Sent(accepted)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::navigation_index::{Base, Def, DefKind};
    use crate::observation_edit::{Change, Scope, Select};
    use crate::window_scene::{Binding, Bounds, Drawable, FrameId, Lookup, ObjectId, Owner, RecordedFrames};
    use serde_json::json;

    fn setup() -> (RecordedFrames, Request, Guard, Drawable) {
        let base = Base { target: "host".into(), generation: 1, ir_hash: "a".repeat(64), commit_id: None };
        let object = ObjectId { space: "objects".into(), index: 0, generation: 1 };
        let owner = Owner::Producer { function: Def { kind: DefKind::Function, name: "shade".into() } };
        let draw = Drawable {
            bounds: Bounds { x: 0, y: 0, width: 1, height: 1 }, rgba: [1, 2, 3, 255],
            binding: Some(Binding { object: object.clone(), role: "fill".into(), owner: Some(owner.clone()) }),
        };
        let mut frames = RecordedFrames::new("window", true).unwrap();
        let frame = frames.present([1, 1], [0; 3], &[draw.clone()], Some(&base)).unwrap();
        let guard = Guard { object, owner, current: Value::Null };
        let req = Request {
            base, frame, select: Select { role: "fill".into(), at: None, region: None, color: None, object: None },
            select_json: json!({"role":"fill"}), scope: Some(Scope::Producer), guard: Some(guard.clone()),
            change: Some(Change::Patch(String::new())),
        };
        (frames, req, guard, draw)
    }

    fn exchange(peer: &OwnedFd, nonce: u64) -> [u64; 3] {
        let bytes = nonce.to_ne_bytes();
        assert_eq!(unsafe { libc::send(peer.as_raw_fd(), bytes.as_ptr().cast(), 8, 0) }, 8);
        let mut reply = [0u8; 24];
        assert_eq!(unsafe { libc::recv(peer.as_raw_fd(), reply.as_mut_ptr().cast(), 24, libc::MSG_TRUNC) }, 24);
        std::array::from_fn(|i| u64::from_ne_bytes(reply[i * 8..i * 8 + 8].try_into().unwrap()))
    }

    #[test]
    fn revalidates_retained_evicted_closed_and_mismatched_selection() {
        for instance in [false, true] {
            for scenario in 0..5 {
                let (mut frames, mut req, mut guard, mut draw) = setup();
                if instance {
                    guard.owner = Owner::Instance {
                        field: Def { kind: DefKind::Field, name: "Object.fill".into() },
                        place: "fill".into(), type_hash: "b".repeat(64),
                    };
                    draw.binding.as_mut().unwrap().owner = Some(guard.owner.clone());
                    req.scope = Some(Scope::Instance);
                    req.frame = frames.present([1, 1], [0; 3], &[draw.clone()], Some(&req.base)).unwrap();
                }
                assert!(matches!(frames.lookup(&req.frame, &req.base), Lookup::Found(_)));
                if scenario == 0 { frames.present([1, 1], [0; 3], &[draw.clone()], Some(&req.base)).unwrap(); }
                if scenario == 1 {
                    for _ in 0..8 { frames.present([1, 1], [0; 3], &[draw.clone()], Some(&req.base)).unwrap(); }
                }
                if scenario == 2 { frames.close(); }
                if scenario == 3 { guard.object.index = 9; }
                if scenario == 4 { guard.owner = Owner::Producer { function: Def { kind: DefKind::Function, name: "other".into() } }; }
                let (mut gate, peer) = FrameGate::channel(&mut Command::new("unused")).unwrap();
                let result = gate.call(&mut frames, &req, &guard, |nonce| {
                    let accepted = scenario == 0;
                    assert_eq!(exchange(&peer, nonce), [nonce, accepted as u64, 0]);
                    if accepted { Ok(json!({})) } else { Err(EditError::stale_selection("frame")) }
                });
                assert_eq!(result.is_ok(), scenario == 0);
            }
        }
    }

    struct Strict { frames: RecordedFrames, sequence: Result<Option<u64>, ()> }
    impl FrameSource for Strict {
        fn window_id(&self) -> &str { self.frames.window_id() }
        fn lookup(&mut self, frame: &FrameId, base: &Base) -> Lookup { self.frames.lookup(frame, base) }
        fn guard_sequence(&mut self, _: &FrameId, _: &Base) -> Result<Option<u64>, ()> { self.sequence }
    }

    #[test]
    fn strict_sequences_are_sent_and_uncertainty_refuses() {
        for (sequence, expected) in [(Ok(Some(17)), [1, 17]), (Ok(Some(0)), [0, 0]), (Err(()), [0, 0])] {
            let (frames, req, guard, _) = setup();
            let mut frames = Strict { frames, sequence };
            let (mut gate, peer) = FrameGate::channel(&mut Command::new("unused")).unwrap();
            let _ = gate.call(&mut frames, &req, &guard, |nonce| {
                assert_eq!(exchange(&peer, nonce), [nonce, expected[0], expected[1]]);
                Err(EditError::stale_selection("frame"))
            });
        }
    }

    #[test]
    fn locate_requires_the_host_watermark_for_strict_sources() {
        use std::io::{BufRead, BufReader, Write};
        use std::os::unix::net::UnixListener;
        use std::sync::atomic::{AtomicU64, Ordering};
        use crate::client::Client;
        use crate::observation_edit::{Session, StateBindings, SCHEMA};

        static NEXT: AtomicU64 = AtomicU64::new(0);
        for case in 0..7 {
            let path = std::env::temp_dir().join(format!("zorn-gate-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
            let listener = UnixListener::bind(&path).unwrap();
            let server = std::thread::spawn(move || {
                let (mut stream, _) = listener.accept().unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut methods = Vec::new();
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap() == 0 { break; }
                    let request: Value = serde_json::from_str(&line).unwrap();
                    let method = request["method"].as_str().unwrap();
                    methods.push(method.to_string());
                    let response = match method {
                        "inspect" => json!({"v":1,"id":request["id"],"ok":true,"result":{
                            "generation": if case == 3 && methods.len() == 3 { 2 } else { 1 }, "ir_hash":"a".repeat(64)}}),
                        "observation_watermark" => {
                            assert_eq!(request["params"], json!({"base_ir_hash":"a".repeat(64),"base_generation":1}));
                            if case == 4 { break; }
                            match case {
                                0 => json!({"v":1,"id":request["id"],"ok":true,"result":{"sequence":17}}),
                                1 => json!({"v":1,"id":request["id"],"ok":true,"result":{"sequence":18}}),
                                2 => json!({"v":1,"id":request["id"],"ok":false,"error":{"code":"E_NAVIGATION_STALE_SELECTION","message":"closed","details":{"reason":"frame"}}}),
                                3 => json!({"v":1,"id":request["id"],"ok":false,"error":{"code":"E_UNIT_STALE_BASE","message":"base changed","details":{}}}),
                                5 => json!({"v":1,"id":request["id"],"ok":false,"error":{"code":"E_INTERNAL","message":"host error","details":{}}}),
                                6 => json!({"v":1,"id":request["id"],"ok":true,"result":{}}),
                                _ => unreachable!(),
                            }
                        }
                        _ => panic!("unexpected method {method}"),
                    };
                    writeln!(stream, "{response}").unwrap();
                }
                methods
            });
            let mut client = Client::connect(&path).unwrap();
            let bindings = StateBindings::default();
            let mut session = Session::new(&mut client, &bindings, Some(std::env::temp_dir())).unwrap();
            let (mut frames, mut req, _, draw) = setup();
            req.base.target = session.target().to_owned();
            req.frame = frames.present([1, 1], [0; 3], &[draw], Some(&req.base)).unwrap();
            let mut strict = Strict { frames, sequence: Ok(Some(17)) };
            let request = json!({"schema":SCHEMA,"base":req.base,"frame":req.frame,"select":{"role":"fill"}});
            let located = session.locate(&mut strict, &serde_json::to_vec(&request).unwrap(), |_| true);
            match case {
                0 => assert_eq!(located.unwrap()["status"], "unsupported"),
                1 | 2 => assert_eq!(located.unwrap()["status"], "frame_missed"),
                3 => {
                    let error = located.unwrap_err();
                    assert_eq!(error.code, "E_NAVIGATION_STALE_BASE");
                    assert_eq!(error.details["expected"]["generation"], 1);
                    assert_eq!(error.details["actual"]["generation"], 2);
                }
                4 | 6 => assert_eq!(located.unwrap_err().code, "E_TRANSPORT"),
                5 => assert_eq!(located.unwrap_err().code, "E_INTERNAL"),
                _ => unreachable!(),
            }
            drop(session);
            drop(client);
            let expected = if case == 3 { vec!["inspect", "observation_watermark", "inspect"] } else { vec!["inspect", "observation_watermark"] };
            assert_eq!(server.join().unwrap(), expected);
            std::fs::remove_file(path).unwrap();
        }
    }

    #[test]
    fn stale_strict_frame_precedes_owner_changes() {
        use std::io::{BufRead, BufReader, Write};
        use std::os::unix::net::UnixListener;
        use std::sync::atomic::{AtomicU64, Ordering};
        use crate::client::Client;
        use crate::observation_edit::{Session, StateBindings, SCHEMA};

        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!("zorn-frame-order-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
        let listener = UnixListener::bind(&path).unwrap();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut methods = Vec::new();
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap() == 0 { break; }
                let request: Value = serde_json::from_str(&line).unwrap();
                let method = request["method"].as_str().unwrap();
                methods.push(method.to_owned());
                let result = match method {
                    "inspect" => json!({"generation":1,"ir_hash":"a".repeat(64)}),
                    "observation_watermark" => json!({"sequence":18}),
                    _ => panic!("unexpected method {method}"),
                };
                writeln!(stream, "{}", json!({"v":1,"id":request["id"],"ok":true,"result":result})).unwrap();
            }
            methods
        });
        let mut client = Client::connect(&path).unwrap();
        let bindings = StateBindings::default();
        let mut session = Session::new(&mut client, &bindings, Some(std::env::temp_dir())).unwrap();
        let (mut frames, mut req, guard, draw) = setup();
        req.base.target = session.target().to_owned();
        req.frame = frames.present([1, 1], [0; 3], &[draw], Some(&req.base)).unwrap();
        let mut strict = Strict { frames, sequence: Ok(Some(17)) };
        let select = json!({"role":"fill"});
        let changed_owner = Owner::Producer { function: Def { kind: DefKind::Function, name: "other".into() } };
        let request = json!({"schema":SCHEMA,"base":req.base,"frame":req.frame,"select":select,
            "scope":"producer","guard":{"base":req.base,"frame":req.frame,"select":select,
                "object":guard.object,"owner":changed_owner,"current":null},"change":{"patch":""}});
        let (mut gate, _peer) = FrameGate::channel(&mut Command::new("unused")).unwrap();
        let error = session.edit(&mut strict, &mut gate, &serde_json::to_vec(&request).unwrap(), |_| true).unwrap_err();
        assert_eq!((error.code.as_str(), error.details["reason"].as_str()), ("E_NAVIGATION_STALE_SELECTION", Some("frame")));
        drop(session);
        drop(client);
        assert_eq!(server.join().unwrap(), ["inspect", "observation_watermark"]);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn cancellation_and_bad_or_replayed_packets_fail_closed() {
        let (mut frames, req, guard, _) = setup();
        let (mut gate, peer) = FrameGate::channel(&mut Command::new("unused")).unwrap();
        let error = gate.call(&mut frames, &req, &guard, |_| Err(EditError::stale_base(&req.base, &req.base))).unwrap_err();
        assert_eq!(error.code, "E_NAVIGATION_STALE_BASE");
        gate.call(&mut frames, &req, &guard, |nonce| {
            assert_eq!(exchange(&peer, nonce), [nonce, 1, 0]);
            Ok(json!({}))
        }).unwrap();
        let result = gate.call(&mut frames, &req, &guard, |nonce| {
            let replay = (nonce - 1).to_ne_bytes();
            assert_eq!(unsafe { libc::send(peer.as_raw_fd(), replay.as_ptr().cast(), 8, 0) }, 8);
            let mut reply = [0u8; 24];
            assert_eq!(unsafe { libc::recv(peer.as_raw_fd(), reply.as_mut_ptr().cast(), 24, 0) }, 0);
            Ok(json!({}))
        });
        assert_eq!(result.unwrap_err().details["reason"], "frame");
        assert!(gate.socket.is_none());
    }

    #[test]
    fn malformed_packets_retire_channel() {
        for len in [1, 7, 9, 24] {
            let (mut frames, req, guard, _) = setup();
            let (mut gate, peer) = FrameGate::channel(&mut Command::new("unused")).unwrap();
            let result = gate.call(&mut frames, &req, &guard, |nonce| {
                let mut packet = vec![0u8; len];
                let encoded = nonce.to_ne_bytes();
                let copied = len.min(8);
                packet[..copied].copy_from_slice(&encoded[..copied]);
                assert_eq!(unsafe { libc::send(peer.as_raw_fd(), packet.as_ptr().cast(), len, 0) }, len as isize);
                let mut reply = [0u8; 24];
                assert_eq!(unsafe { libc::recv(peer.as_raw_fd(), reply.as_mut_ptr().cast(), 24, 0) }, 0);
                Ok(json!({}))
            });
            assert_eq!(result.unwrap_err().details["reason"], "frame");
            assert!(gate.socket.is_none());
        }
    }

    #[test]
    fn queued_dispatch_waits_for_the_host_gate() {
        let (mut frames, req, guard, _) = setup();
        let (mut gate, peer) = FrameGate::channel(&mut Command::new("unused")).unwrap();
        gate.call(&mut frames, &req, &guard, |nonce| {
            std::thread::sleep(std::time::Duration::from_millis(1100));
            assert_eq!(exchange(&peer, nonce), [nonce, 1, 0]);
            Ok(json!({}))
        }).unwrap();
        gate.call(&mut frames, &req, &guard, |nonce| {
            assert_eq!(exchange(&peer, nonce), [nonce, 1, 0]);
            Ok(json!({}))
        }).unwrap();
    }

    #[test]
    fn disconnect_retires_channel() {
        let (mut frames, req, guard, _) = setup();
        let (mut gate, peer) = FrameGate::channel(&mut Command::new("unused")).unwrap();
        let result = gate.call(&mut frames, &req, &guard, |_| {
            drop(peer);
            Ok(json!({}))
        });
        assert_eq!(result.unwrap_err().details["reason"], "frame");
        assert!(gate.socket.is_none());
    }
}
