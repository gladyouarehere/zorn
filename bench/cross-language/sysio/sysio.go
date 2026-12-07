// Go reference for the sysio benchmark; protocol in README.md.
package main

import (
	"bufio"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net"
	"os"
	"os/exec"
	"strconv"
	"strings"
	"sync"
	"sync/atomic"
	"time"
)

const (
	chunk     = 65536
	period    = 251
	lineLimit = 1 << 20
	// type_hash of u8, identical in every agentlang program (DESIGN.md §8.7).
	u8TypeHash = "72f1b3ffb15d9f65887dc400266e5d186b402d393038ad59b1a2004253c247fe"
)

func die(format string, args ...any) {
	fmt.Fprintf(os.Stderr, "sysio-go: "+format+"\n", args...)
	os.Exit(1)
}

func parseU64(s string) uint64 {
	v, err := strconv.ParseUint(s, 10, 64)
	if err != nil {
		die("invalid number: %s", s)
	}
	return v
}

// ---- control channel -------------------------------------------------------

// say writes one control line; os.Stdout is unbuffered, so each call is one write.
func say(format string, args ...any) {
	if _, err := fmt.Fprintf(os.Stdout, format+"\n", args...); err != nil {
		die("write stdout: %v", err)
	}
}

var control = bufio.NewScanner(os.Stdin)

// readCommand returns the next control line, or false at EOF.
func readCommand() (string, bool) {
	if !control.Scan() {
		if err := control.Err(); err != nil {
			die("read stdin: %v", err)
		}
		return "", false
	}
	return control.Text(), true
}

func awaitGo() {
	say("READY")
	if line, ok := readCommand(); !ok || line != "go" {
		die("expected go")
	}
}

func awaitExit() {
	for {
		if line, ok := readCommand(); !ok || line == "exit" {
			return
		}
	}
}

// serveControl answers `stats` with stats() until `exit` or EOF.
func serveControl(stats func() string) {
	for {
		line, ok := readCommand()
		switch {
		case !ok || line == "exit":
			return
		case line == "stats":
			say("%s", stats())
		default:
			die("unknown command: %s", line)
		}
	}
}

// ---- children ----------------------------------------------------------------

// child is a started process with the parent ends of its three pipes. Wait
// closes stdout and stderr; stdin is closed by the caller.
type child struct {
	cmd      *exec.Cmd
	stdin    io.WriteCloser
	stdout   io.Reader
	expected int
}

// startChild runs path with argv[0] = path (no shell, no PATH lookup), an
// empty environment and three new pipes. os/exec marks every other descriptor
// close-on-exec, so the child inherits nothing else.
func startChild(path string, args ...string) child {
	cmd := &exec.Cmd{Path: path, Args: append([]string{path}, args...), Env: []string{}}
	stdin, err := cmd.StdinPipe()
	if err != nil {
		die("pipe: %v", err)
	}
	stdout, err := cmd.StdoutPipe()
	if err != nil {
		die("pipe: %v", err)
	}
	if _, err := cmd.StderrPipe(); err != nil {
		die("pipe: %v", err)
	}
	if err := cmd.Start(); err != nil {
		die("start: %v", err)
	}
	return child{cmd: cmd, stdin: stdin, stdout: stdout}
}

func closeStdin(c child) {
	if err := c.stdin.Close(); err != nil {
		die("close: %v", err)
	}
}

// reap waits for the child, which closes its stdout and stderr read ends,
// and returns its exit status.
func reap(c child) int {
	err := c.cmd.Wait()
	var exitErr *exec.ExitError
	if err != nil && !errors.As(err, &exitErr) {
		die("wait: %v", err)
	}
	state := c.cmd.ProcessState
	if !state.Exited() {
		die("child terminated by a signal")
	}
	return state.ExitCode()
}

func spawnMode(path string, count, inflight, rounds uint64) {
	if inflight == 0 || inflight > 64 {
		die("INFLIGHT must be 1..64")
	}
	results := make([]string, 0, rounds)
	awaitGo()
	for round := uint64(0); round < rounds; round++ {
		var queue []child
		var exitSum uint64
		start := time.Now()
		for i := uint64(0); i < count || len(queue) > 0; {
			if i < count && uint64(len(queue)) < inflight {
				code := int(i % 251)
				c := startChild(path, "exit", strconv.Itoa(code))
				closeStdin(c)
				c.expected = code
				queue = append(queue, c)
				i++
				continue
			}
			c := queue[0]
			queue = queue[1:]
			code := reap(c)
			if code != c.expected {
				die("child exited %d, expected %d", code, c.expected)
			}
			exitSum += uint64(code)
		}
		elapsed := time.Since(start).Nanoseconds()
		results = append(results, fmt.Sprintf(`{"count":%d,"exit_sum":%d,"elapsed_ns":%d}`, count, exitSum, elapsed))
	}
	say(`{"rounds":[%s]}`, strings.Join(results, ","))
	awaitExit()
}

func pipeRead(path string, bytes uint64, buf []byte) (count, s1, s2 uint64) {
	c := startChild(path, "source", strconv.FormatUint(bytes, 10))
	closeStdin(c)
	for {
		n, err := c.stdout.Read(buf[:chunk])
		for _, b := range buf[:n] {
			s1 += uint64(b)
			s2 += s1
		}
		count += uint64(n)
		if err == io.EOF {
			break
		}
		if err != nil {
			die("read: %v", err)
		}
	}
	if reap(c) != 0 {
		die("source failed")
	}
	return
}

func pipeWrite(path string, bytes uint64, buf []byte) (count, s1, s2 uint64) {
	c := startChild(path, "sink")
	for sent := uint64(0); sent < bytes; {
		n := min(bytes-sent, chunk)
		off := sent % period
		if _, err := c.stdin.Write(buf[off : off+n]); err != nil {
			die("write: %v", err)
		}
		sent += n
	}
	closeStdin(c)
	reply, err := io.ReadAll(io.LimitReader(c.stdout, 128))
	if err != nil {
		die("read: %v", err)
	}
	if len(reply) == 128 {
		die("sink reply too long")
	}
	text, ok := strings.CutSuffix(string(reply), "\n")
	fields := strings.Split(text, " ")
	if !ok || len(fields) != 3 {
		die("bad sink reply")
	}
	var nums [3]uint64
	for i, f := range fields {
		if nums[i], err = strconv.ParseUint(f, 10, 64); err != nil {
			die("bad sink reply")
		}
	}
	if reap(c) != 0 {
		die("sink failed")
	}
	return nums[0], nums[1], nums[2]
}

func pipeMode(path string, writeSide bool, bytes, rounds uint64) {
	buf := make([]byte, chunk+period)
	for i := range buf {
		buf[i] = byte((i*167 + 13) % period)
	}
	results := make([]string, 0, rounds)
	awaitGo()
	for round := uint64(0); round < rounds; round++ {
		start := time.Now()
		var count, s1, s2 uint64
		if writeSide {
			count, s1, s2 = pipeWrite(path, bytes, buf)
		} else {
			count, s1, s2 = pipeRead(path, bytes, buf)
		}
		elapsed := time.Since(start).Nanoseconds()
		results = append(results, fmt.Sprintf(`{"bytes":%d,"s1":%d,"s2":%d,"elapsed_ns":%d}`, count, s1, s2, elapsed))
	}
	say(`{"rounds":[%s]}`, strings.Join(results, ","))
	awaitExit()
}

// ---- servers -------------------------------------------------------------------

// connSet tracks live connections so that `exit` can close every socket.
type connSet struct {
	mu    sync.Mutex
	conns map[net.Conn]struct{}
}

func (s *connSet) add(c net.Conn) {
	s.mu.Lock()
	s.conns[c] = struct{}{}
	s.mu.Unlock()
}

func (s *connSet) drop(c net.Conn) {
	s.mu.Lock()
	delete(s.conns, c)
	s.mu.Unlock()
	c.Close()
}

func (s *connSet) closeAll() {
	s.mu.Lock()
	defer s.mu.Unlock()
	for c := range s.conns {
		c.Close()
	}
	s.conns = map[net.Conn]struct{}{}
}

// serve accepts connections until the listener is closed, running handle in a
// goroutine per connection and dropping the connection when handle returns.
func serve(l net.Listener, set *connSet, handle func(net.Conn)) {
	for {
		c, err := l.Accept()
		if errors.Is(err, net.ErrClosed) {
			return
		}
		if err != nil {
			die("accept: %v", err)
		}
		set.add(c)
		go func() {
			defer set.drop(c)
			handle(c)
		}()
	}
}

func faninMode() {
	// Go passes the kernel's net.core.somaxconn as the listen backlog. That
	// meets the protocol's minimum of 1,024 when somaxconn >= 1024 (the
	// default has been 4096 since Linux 5.4).
	l, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		die("listen: %v", err)
	}
	var accepted, echoed atomic.Uint64
	set := &connSet{conns: map[net.Conn]struct{}{}}
	say("READY %d", l.Addr().(*net.TCPAddr).Port)
	go serve(l, set, func(c net.Conn) {
		accepted.Add(1)
		buf := make([]byte, chunk)
		for {
			n, err := c.Read(buf)
			if n > 0 {
				echoed.Add(uint64(n))
				// Write returns only once all n bytes are written, waiting
				// on the netpoller for writability after a short write.
				if _, werr := c.Write(buf[:n]); werr != nil {
					return
				}
			}
			if err != nil {
				return
			}
		}
	})
	serveControl(func() string {
		return fmt.Sprintf(`{"connections":%d,"bytes":%d}`, accepted.Load(), echoed.Load())
	})
	l.Close()
	set.closeAll()
}

type request struct {
	V      json.RawMessage `json:"v"`
	ID     *string         `json:"id"`
	Method *string         `json:"method"`
	Params *struct {
		Path *string `json:"path"`
	} `json:"params"`
}

const badRequest = `{"v":1,"id":null,"ok":false,"error":{"code":"E_BAD_REQUEST","message":"invalid request"}}`

// respond returns the reply line, without its newline, for one request line.
func respond(line []byte) string {
	var r request
	if json.Unmarshal(line, &r) != nil || string(r.V) != "1" || r.ID == nil || r.Method == nil || r.Params == nil {
		return badRequest
	}
	id, err := json.Marshal(*r.ID)
	if err != nil {
		return badRequest
	}
	switch *r.Method {
	case "ping":
		return fmt.Sprintf(`{"v":1,"id":%s,"ok":true,"result":{"pid":%d,"cell_name":"sysio",`+
			`"status":"running","step_running_ms":0,"queued":0}}`, id, os.Getpid())
	case "state":
		if r.Params.Path != nil && *r.Params.Path == "mode" {
			return fmt.Sprintf(`{"v":1,"id":%s,"ok":true,"result":{"type":"u8","type_hash":"%s",`+
				`"value":4,"truncated":false}}`, id, u8TypeHash)
		}
		return fmt.Sprintf(`{"v":1,"id":%s,"ok":false,"error":{"code":"E_PATH_INVALID",`+
			`"message":"unknown path"}}`, id)
	default:
		return fmt.Sprintf(`{"v":1,"id":%s,"ok":false,"error":{"code":"E_UNKNOWN_METHOD",`+
			`"message":"unknown method"}}`, id)
	}
}

// readLine returns the next line without its newline. A line longer than
// lineLimit, an incomplete last line or a read error ends the connection.
func readLine(r *bufio.Reader, line []byte) ([]byte, error) {
	line = line[:0]
	for {
		part, err := r.ReadSlice('\n')
		line = append(line, part...)
		if len(line) > lineLimit+1 {
			return nil, errors.New("line too long")
		}
		if err == nil {
			return line[:len(line)-1], nil
		}
		if err != bufio.ErrBufferFull {
			return nil, err
		}
	}
}

func rpcMode(path string) {
	// The listen backlog is net.core.somaxconn; see faninMode. Close unlinks
	// the socket file because this listener created it.
	l, err := net.Listen("unix", path)
	if err != nil {
		die("listen: %v", err)
	}
	var requests atomic.Uint64
	set := &connSet{conns: map[net.Conn]struct{}{}}
	say("READY")
	go serve(l, set, func(c net.Conn) {
		r := bufio.NewReaderSize(c, chunk)
		w := bufio.NewWriterSize(c, chunk)
		var line []byte
		for {
			var err error
			if line, err = readLine(r, line); err != nil {
				return
			}
			reply := respond(line)
			requests.Add(1)
			w.WriteString(reply)
			w.WriteByte('\n')
			// Answer every request already received before blocking on more.
			if r.Buffered() == 0 && w.Flush() != nil {
				return
			}
		}
	})
	serveControl(func() string { return fmt.Sprintf(`{"requests":%d}`, requests.Load()) })
	if err := l.Close(); err != nil {
		die("close: %v", err)
	}
	set.closeAll()
	if _, err := os.Stat(path); !errors.Is(err, os.ErrNotExist) {
		die("socket %s still exists", path)
	}
}

func main() {
	args := os.Args[1:]
	switch {
	case len(args) == 5 && args[0] == "spawn":
		spawnMode(args[1], parseU64(args[2]), parseU64(args[3]), parseU64(args[4]))
	case len(args) == 4 && args[0] == "pipe-read":
		pipeMode(args[1], false, parseU64(args[2]), parseU64(args[3]))
	case len(args) == 4 && args[0] == "pipe-write":
		pipeMode(args[1], true, parseU64(args[2]), parseU64(args[3]))
	case len(args) == 1 && args[0] == "fanin":
		faninMode()
	case len(args) == 2 && args[0] == "rpc":
		rpcMode(args[1])
	default:
		fmt.Fprintln(os.Stderr, "usage: sysio spawn CHILD COUNT INFLIGHT ROUNDS | pipe-read CHILD BYTES ROUNDS |"+
			" pipe-write CHILD BYTES ROUNDS | fanin | rpc SOCKET")
		os.Exit(2)
	}
}
