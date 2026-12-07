#!/usr/bin/env python3
"""One asyncio event loop or Python's threaded standard-library HTTP server."""
import asyncio
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import socket
import sys
import threading

size, workers = map(int, sys.argv[1:])
body = b"ok\n" if size == 3 else b"x" * size
count = 0
lock = threading.Lock()


def increment():
    global count
    with lock:
        count += 1


class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def setup(self):
        super().setup()
        self.connection.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)

    def do_GET(self):
        increment()
        self.send_response(200)
        self.send_header("Content-Length", str(len(body)))
        if self.close_connection:
            self.send_header("Connection", "close")
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, *_):
        pass


class ParallelServer(ThreadingHTTPServer):
    request_queue_size = 256


async def peer(reader, writer):
    try:
        while True:
            try:
                request = await asyncio.wait_for(reader.readuntil(b"\r\n\r\n"), 10)
                if len(request) > 8192:
                    raise asyncio.LimitOverrunError("header too large", len(request))
                lines = request[:-4].split(b"\r\n")
                if (lines[0] != b"GET / HTTP/1.1" or
                        not any(line.lower().startswith(b"host:") for line in lines[1:]) or
                        any(b":" not in line for line in lines[1:])):
                    writer.write(b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                    await writer.drain()
                    break
            except asyncio.LimitOverrunError:
                writer.write(b"HTTP/1.1 431 Request Header Fields Too Large\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                await writer.drain()
                break
            close = any(line.lower() == b"connection: close" for line in lines[1:])
            increment()
            writer.write(b"HTTP/1.1 200 OK\r\nContent-Length: " + str(len(body)).encode() +
                         (b"\r\nConnection: close\r\n\r\n" if close else b"\r\n\r\n") + body)
            await writer.drain()
            if close:
                break
    except (asyncio.IncompleteReadError, ConnectionError, asyncio.TimeoutError):
        pass
    finally:
        writer.close()
        try:
            await writer.wait_closed()
        except ConnectionError:
            pass


if workers == 1:
    loop = asyncio.new_event_loop()
    listener = socket.socket()
    listener.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    listener.bind(("127.0.0.1", 0))
    listener.listen(256)
    listener.setblocking(False)
    server = loop.run_until_complete(asyncio.start_server(peer, sock=listener, limit=8192))
    thread = threading.Thread(target=loop.run_forever)
    thread.start()
    port = listener.getsockname()[1]
else:
    server = ParallelServer(("127.0.0.1", 0), Handler)
    server.daemon_threads = True
    thread = threading.Thread(target=server.serve_forever)
    thread.start()
    port = server.server_address[1]
print(f"PORT {port}", flush=True)
for line in sys.stdin:
    if line.strip() == "stats":
        with lock:
            print(f"COUNT {count}", flush=True)
    elif line.strip() == "stop":
        break
if workers == 1:
    loop.call_soon_threadsafe(loop.stop)
    thread.join()
    server.close()
    loop.run_until_complete(server.wait_closed())
    loop.close()
else:
    server.shutdown()
    server.server_close()
    thread.join()
