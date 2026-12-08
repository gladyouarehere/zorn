// Port of the bounded HTTP parser in stdlib/http/http.zorn and its loopback example.
package main

import (
	"io"
	"net"
	"os"
	"runtime"
	"sync"
	"time"
)

type requestState int

const (
	method requestState = iota
	target
	version
	requestCR
	requestLF
	headerStart
	headerName
	headerValue
	headerLF
	finalLF
	ready
	invalid
	tooLarge
)

type httpRequest struct {
	data                         [8192]byte
	used, targetStart, targetEnd int
	header, versionPos           int
	state                        requestState
	isGet, http11                bool
	hostSeen, hostValue          bool
	valueNonempty                bool
}

func token(c byte) bool {
	return c >= '0' && c <= '9' || c >= 'a' && c <= 'z' || c >= 'A' && c <= 'Z' ||
		c == '!' || c == '#' || c == '$' || c == '%' || c == '&' || c == '\'' ||
		c == '*' || c == '+' || c == '-' || c == '.' || c == '^' || c == '_' ||
		c == 96 || c == '|' || c == '~'
}

func headerIs(name []byte, expected string) bool {
	if len(name) != len(expected) {
		return false
	}
	for i, c := range name {
		if c >= 'A' && c <= 'Z' {
			c += 'a' - 'A'
		}
		if c != expected[i] {
			return false
		}
	}
	return true
}

func (r *httpRequest) advance(i int) bool {
	c := r.data[i]
	switch r.state {
	case method:
		if c != ' ' || i == 0 {
			return token(c)
		}
		r.isGet = i == 3 && string(r.data[:i]) == "GET"
		r.targetStart, r.state = i+1, target
	case target:
		if i == r.targetStart && c != '/' {
			return false
		}
		if c != ' ' {
			return c >= '!' && c <= '~'
		}
		r.targetEnd, r.state = i, version
	case version:
		const prefix = "HTTP/1."
		if r.versionPos < len(prefix) {
			r.versionPos++
			return c == prefix[r.versionPos-1]
		}
		if c != '0' && c != '1' {
			return false
		}
		r.http11, r.state = c == '1', requestCR
	case requestCR:
		r.state = requestLF
		return c == '\r'
	case requestLF, headerLF:
		r.state = headerStart
		return c == '\n'
	case headerStart:
		if c == '\r' {
			r.state = finalLF
		} else if token(c) {
			r.header, r.state = i, headerName
		} else {
			return false
		}
	case headerName:
		if c != ':' {
			return token(c)
		}
		name := r.data[r.header:i]
		if headerIs(name, "content-length") || headerIs(name, "transfer-encoding") {
			return false
		}
		r.hostValue = headerIs(name, "host")
		if r.hostValue && r.hostSeen {
			return false
		}
		r.hostSeen = r.hostSeen || r.hostValue
		r.valueNonempty, r.state = false, headerValue
	case headerValue:
		if c == '\r' {
			r.state = headerLF
			return !r.hostValue || r.valueNonempty
		}
		if c != '\t' && (c < ' ' || c > '~') {
			return false
		}
		r.valueNonempty = r.valueNonempty || c != '\t' && c != ' '
	case finalLF:
		r.state = ready
		return c == '\n' && (!r.http11 || r.hostSeen) && i+1 == r.used
	}
	return true
}

func (r *httpRequest) consume(count int) requestState {
	if r.state == invalid || r.state == tooLarge {
		return r.state
	}
	if count > len(r.data)-r.used || r.state == ready && count != 0 {
		r.state = invalid
		return r.state
	}
	start := r.used
	r.used += count
	for i := start; i < r.used; i++ {
		if !r.advance(i) {
			r.state = invalid
			return r.state
		}
	}
	if r.state != ready && r.used == len(r.data) {
		r.state = tooLarge
	}
	return r.state
}

func (r *httpRequest) response(state requestState) string {
	switch {
	case state == invalid:
		return "HTTP/1.1 400 Bad Request\r\nContent-Length: 12\r\nConnection: close\r\n\r\nbad request\n"
	case state == tooLarge:
		return "HTTP/1.1 431 Request Header Fields Too Large\r\nContent-Length: 18\r\nConnection: close\r\n\r\nheaders too large\n"
	case !r.isGet:
		return "HTTP/1.1 405 Method Not Allowed\r\nContent-Length: 19\r\nAllow: GET\r\nConnection: close\r\n\r\nmethod not allowed\n"
	case r.targetEnd == r.targetStart+1:
		return "HTTP/1.1 200 OK\r\nContent-Length: 3\r\nConnection: close\r\n\r\nok\n"
	default:
		return "HTTP/1.1 404 Not Found\r\nContent-Length: 10\r\nConnection: close\r\n\r\nnot found\n"
	}
}

func servePeer(conn net.Conn) {
	defer conn.Close()
	if err := conn.SetDeadline(time.Now().Add(10 * time.Second)); err != nil {
		return
	}
	var req httpRequest
	for {
		n, err := conn.Read(req.data[req.used:])
		state := req.consume(n)
		if state == ready || state == invalid || state == tooLarge {
			// A disconnected client has no further state to update.
			io.WriteString(conn, req.response(state))
			return
		}
		if err != nil {
			return
		}
	}
}

func serveHTTP() {
	listener, err := net.Listen("tcp4", "127.0.0.1:0")
	if err != nil {
		panic(err)
	}
	var workers sync.WaitGroup
	for range 2 {
		workers.Go(func() {
			for {
				conn, err := listener.Accept()
				if err != nil {
					return
				}
				servePeer(conn)
			}
		})
	}
	var before, after runtime.MemStats
	runtime.ReadMemStats(&before)
	report(map[string]int{"port": listener.Addr().(*net.TCPAddr).Port})
	if _, err := io.Copy(io.Discard, os.Stdin); err != nil {
		panic(err)
	}
	listener.Close()
	workers.Wait()
	runtime.ReadMemStats(&after)
	report(map[string]any{"memstats": memoryDelta(before, after)})
}
