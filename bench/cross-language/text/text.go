package main

import (
    "encoding/json"
    "fmt"
    "os"
    "runtime"
    "strconv"
    "strings"
    "time"
    "unicode/utf8"
)

type result struct { Accepted bool `json:"accepted"`; Checksum uint64 `json:"checksum"` }
func reject() result { return result{false, 0} }
func csv(s string) result {
    i, state, fields, sum := 0, 0, uint64(1), uint64(0)
    for i < len(s) {
        c := s[i]
        if state == 2 {
            if c == '"' {
                if i+1 < len(s) && s[i+1] == '"' { sum += 34; i++ } else { state = 3 }
            } else {
                if c < 32 && c != '\r' && c != '\n' || c == 127 { return reject() }
                sum += uint64(c)
            }
        } else if c == ',' { fields++; state = 0
        } else if c == '\r' && i+1 < len(s) && s[i+1] == '\n' {
            if fields != 4 { return reject() }; sum += fields*13+257; fields=1; state=0; i++
        } else if c == '\r' || c == '\n' || state == 3 { return reject()
        } else if c == '"' { if state != 0 { return reject() }; state=2
        } else { if c < 32 || c == 127 { return reject() }; state=1; sum+=uint64(c) }
        i++
    }
    if state == 2 { return reject() }
    if state != 0 || fields != 1 { if fields != 4 { return reject() }; sum+=fields*13+257 }
    return result{true,sum}
}
func number(s string, max uint64) (uint64, bool) {
    if s == "" { return 0,false }
    for i:=0; i<len(s); i++ { if s[i] < '0' || s[i] > '9' { return 0,false } }
    v,err:=strconv.ParseUint(s,10,64); return v,err==nil && v<=max
}
func logparse(s string) result {
    var sum uint64
    for len(s)>0 {
        line, rest, ok:=strings.Cut(s,"\n"); if !ok { return reject() }; s=rest
        for i:=0; i<len(line); i++ { sum+=uint64(line[i]) }; sum+=10+257
        ip, rest, ok:=strings.Cut(line," - "); if !ok { return reject() }
        parts:=strings.Split(ip,"."); if len(parts)!=4 { return reject() }
        for _,p:=range parts { if len(p)>3 { return reject() }; if _,ok=number(p,255); !ok { return reject() } }
        user,rest,ok:=strings.Cut(rest," ["); if !ok || user=="" || strings.ContainsAny(user," \r\n") { return reject() }
        date,rest,ok:=strings.Cut(rest,"] \""); if !ok || date=="" || strings.ContainsAny(date,"[]\r\n") { return reject() }
        method,rest,ok:=strings.Cut(rest," "); if !ok || method=="" { return reject() }
        for i:=0;i<len(method);i++ { if method[i]<'A' || method[i]>'Z' { return reject() } }
        path,rest,ok:=strings.Cut(rest," "); if !ok || path=="" || strings.ContainsAny(path,"\r\n") { return reject() }
        rest,ok=strings.CutPrefix(rest,"HTTP/1.1\" "); if !ok { return reject() }
        status,rest,ok:=strings.Cut(rest," "); if !ok || len(status)!=3 { return reject() }
        statusval,ok:=number(status,599); if !ok || statusval<100 { return reject() }
        count,ok:=number(rest,4294967295); if !ok { return reject() }
        sum+=statusval*13+count
    }
    return result{true,sum}
}
func kernel(input []byte, op int) result {
    if !utf8.Valid(input) { return reject() }
    text:=strings.Clone(string(input))
    switch op {
    case 0: return result{true,uint64(len(text))}
    case 1:
        pos,sum:=0,uint64(0)
        for { at:=strings.Index(text[pos:],"needle"); if at<0 { break }; pos+=at; sum+=uint64(pos)+257; pos+=6 }
        return result{true,sum}
    case 2:
        pos,sum:=0,uint64(0)
        for pos<len(text) { end:=min(pos+4096,len(text)); for end<len(text) && text[end]&0xc0==0x80 { end++ }; part:=strings.Clone(text[pos:end]); sum+=uint64(len(part))+uint64(part[0]); pos=end }
        return result{true,sum}
    case 3:
        var sum uint64; for _,r:=range text { sum+=uint64(r) }; return result{true,sum}
    case 4: return csv(text)
    case 5: return logparse(text)
    }
    panic("bad operation")
}
func main() {
    if len(os.Args)!=5 { panic("usage") }
    data,err:=os.ReadFile(os.Args[1]); if err!=nil { panic(err) }
    op,err:=strconv.Atoi(os.Args[2]); if err!=nil || op<0 || op>5 { panic("operation") }
    warmup,err:=strconv.Atoi(os.Args[3]); if err!=nil || warmup<0 { panic("warmup") }
    samples,err:=strconv.Atoi(os.Args[4]); if err!=nil || samples<1 { panic("samples") }
    times:=make([]int64,0,samples); counts:=make([]uint64,0,samples); var expected result
    for i:=0;i<warmup+samples;i++ {
        var before,after runtime.MemStats; runtime.ReadMemStats(&before)
        start:=time.Now(); got:=kernel(data,op); ns:=time.Since(start).Nanoseconds()
        runtime.ReadMemStats(&after)
        if i==0 { expected=got } else if got!=expected { panic("unstable result") }
        if i>=warmup { times=append(times,ns); counts=append(counts,after.Mallocs-before.Mallocs) }
    }
    output:=map[string]any{"accepted":expected.Accepted,"checksum":expected.Checksum,"ns_per_step":times,"allocation_calls":counts}
    if err:=json.NewEncoder(os.Stdout).Encode(output); err!=nil { fmt.Fprintln(os.Stderr,err); os.Exit(2) }
}
