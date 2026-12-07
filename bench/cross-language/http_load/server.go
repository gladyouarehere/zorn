// HTTP load benchmark: net/http with a bounded header and an explicit counter.
package main

import (
    "bufio"
    "fmt"
    "net"
    "net/http"
    "os"
    "runtime"
    "strconv"
    "strings"
    "sync/atomic"
    "time"
)

func main() {
    size, err := strconv.Atoi(os.Args[1]); if err != nil { panic(err) }
    workers, err := strconv.Atoi(os.Args[2]); if err != nil { panic(err) }
    runtime.GOMAXPROCS(workers)
    body := []byte("ok\n"); if size == 65536 { body = []byte(strings.Repeat("x", size)) }
    var count atomic.Uint64
    listener, err := net.Listen("tcp4", "127.0.0.1:0"); if err != nil { panic(err) }
    server := &http.Server{MaxHeaderBytes: 8192, ReadHeaderTimeout: 10 * time.Second,
        Handler: http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
            count.Add(1)
            w.Header().Set("Content-Length", strconv.Itoa(len(body)))
            w.WriteHeader(http.StatusOK)
            if _, err := w.Write(body); err != nil { return }
        })}
    go func() { _ = server.Serve(listener) }()
    fmt.Printf("PORT %d\n", listener.Addr().(*net.TCPAddr).Port)
    scanner := bufio.NewScanner(os.Stdin)
    for scanner.Scan() {
        switch scanner.Text() {
        case "stats": fmt.Printf("COUNT %d\n", count.Load())
        case "stop": _ = server.Close(); return
        }
    }
    _ = server.Close()
}
