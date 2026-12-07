// A bounded, nonblocking HTTP/1.1 server; one poll loop per worker.
use std::io::{self, BufRead, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::fd::AsRawFd;
use std::sync::{Arc, atomic::{AtomicBool, AtomicU64, Ordering}};
use std::thread;

#[repr(C)]
struct PollFd { fd: i32, events: i16, revents: i16 }
unsafe extern "C" { fn poll(fds: *mut PollFd, count: usize, timeout: i32) -> i32; }
const IN: i16 = 1;
const OUT: i16 = 4;
const ERR: i16 = 8;
const HUP: i16 = 16;
const NVAL: i16 = 32;

struct Peer { stream: TcpStream, input: Vec<u8>, output: Vec<u8>, sent: usize, close: bool }
fn respond(p: &mut Peer, body: &[u8], count: &AtomicU64) {
    let end = p.input.windows(4).position(|w| w == b"\r\n\r\n");
    if end.is_none() && p.input.len() < 8192 { return; }
    let oversized = end.is_none_or(|i| i + 4 > 8192);
    let input = String::from_utf8_lossy(&p.input).to_ascii_lowercase();
    let valid = !oversized && input.starts_with("get / http/1.1\r\n") && input.contains("\r\nhost:");
    p.close = oversized || !valid || input.contains("\r\nconnection: close\r\n");
    if !valid {
        let status = if oversized { "431 Request Header Fields Too Large" } else { "400 Bad Request" };
        p.output = format!("HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").into_bytes();
    } else {
        count.fetch_add(1, Ordering::Relaxed);
        p.output = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n{}\r\n", body.len(),
            if p.close { "Connection: close\r\n" } else { "" }).into_bytes();
        p.output.extend_from_slice(body);
    }
}
fn retry(e: &io::Error) -> bool {
    matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted)
}
fn worker(listener: TcpListener, body: Arc<Vec<u8>>, count: Arc<AtomicU64>, running: Arc<AtomicBool>) {
    let mut peers: Vec<Peer> = Vec::new();
    while running.load(Ordering::Relaxed) {
        let mut fds = Vec::with_capacity(peers.len() + 1);
        fds.push(PollFd { fd: listener.as_raw_fd(), events: IN, revents: 0 });
        for p in &peers { fds.push(PollFd { fd: p.stream.as_raw_fd(),
            events: if p.output.is_empty() { IN } else { OUT }, revents: 0 }); }
        // poll only borrows the initialized array until the call returns.
        let result = unsafe { poll(fds.as_mut_ptr(), fds.len(), 50) };
        if result < 0 { if retry(&io::Error::last_os_error()) { continue; } panic!("poll failed"); }
        for i in (0..peers.len()).rev() {
            let events = fds[i + 1].revents;
            let p = &mut peers[i];
            let mut drop = events & (ERR | NVAL) != 0;
            if !drop && p.output.is_empty() && events & (IN | HUP) != 0 {
                let mut buf = [0; 8192];
                match p.stream.read(&mut buf) {
                    Ok(0) => drop = true,
                    Ok(n) => { p.input.extend_from_slice(&buf[..n]); respond(p, &body, &count); },
                    Err(e) if retry(&e) => (),
                    Err(_) => drop = true,
                }
            } else if !drop && !p.output.is_empty() && events & OUT != 0 {
                match p.stream.write(&p.output[p.sent..]) {
                    Ok(0) => drop = true,
                    Ok(n) => {
                        p.sent += n;
                        if p.sent == p.output.len() {
                            if p.close { drop = true; }
                            else { p.input.clear(); p.output.clear(); p.sent = 0; }
                        }
                    },
                    Err(e) if retry(&e) => (),
                    Err(_) => drop = true,
                }
            }
            if drop { peers.remove(i); }
        }
        if fds[0].revents & IN != 0 {
            loop {
                match listener.accept() {
                    Ok((stream, _)) => {
                        stream.set_nonblocking(true).unwrap();
                        peers.push(Peer {stream, input: Vec::new(), output: Vec::new(), sent: 0, close: false});
                    },
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                    Err(e) => panic!("accept: {e}"),
                }
            }
        }
    }
}
fn main() {
    let args: Vec<_> = std::env::args().collect();
    let size: usize = args[1].parse().unwrap();
    let workers: usize = args[2].parse().unwrap();
    let body = Arc::new(if size == 3 { b"ok\n".to_vec() } else { vec![b'x'; size] });
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let count = Arc::new(AtomicU64::new(0));
    let running = Arc::new(AtomicBool::new(true));
    let mut threads = Vec::new();
    for _ in 0..workers {
        let (l, b, c, r) = (listener.try_clone().unwrap(), body.clone(), count.clone(), running.clone());
        threads.push(thread::spawn(move || worker(l, b, c, r)));
    }
    println!("PORT {}", listener.local_addr().unwrap().port());
    for line in io::stdin().lock().lines() {
        match line.unwrap().as_str() {
            "stats" => println!("COUNT {}", count.load(Ordering::Relaxed)),
            "stop" => break,
            _ => (),
        }
    }
    running.store(false, Ordering::Relaxed);
    for thread in threads { thread.join().unwrap(); }
}
