import java.io.IOException;
import java.lang.management.ManagementFactory;
import com.sun.management.HotSpotDiagnosticMXBean;
import java.nio.ByteBuffer;
import java.nio.charset.CharacterCodingException;
import java.nio.charset.CodingErrorAction;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.List;
import jdk.jfr.Recording;
import jdk.jfr.consumer.RecordingFile;

public final class TextJava {
    record Result(boolean accepted, long checksum) {}
    static final Result REJECTED = new Result(false, 0);
    static boolean valid(byte[] b) {
        for (int i = 0; i < b.length;) {
            int c = b[i++] & 255, n, min, cp;
            if (c < 128) continue;
            if (c >= 0xc2 && c <= 0xdf) { n=1; cp=c&31; min=0x80; }
            else if (c >= 0xe0 && c <= 0xef) { n=2; cp=c&15; min=0x800; }
            else if (c >= 0xf0 && c <= 0xf4) { n=3; cp=c&7; min=0x10000; }
            else return false;
            if (n > b.length - i) return false;
            while (n-- > 0) { c=b[i++]&255; if ((c&0xc0)!=0x80) return false; cp=(cp<<6)|(c&63); }
            if (cp < min || cp > 0x10ffff || (cp >= 0xd800 && cp <= 0xdfff)) return false;
        }
        return true;
    }
    static int byteLength(int cp) { return cp < 128 ? 1 : cp < 2048 ? 2 : cp < 65536 ? 3 : 4; }
    static int byteSum(int cp) {
        if (cp < 128) return cp;
        if (cp < 2048) return (0xc0 | (cp >> 6)) + (0x80 | (cp & 63));
        if (cp < 65536) return (0xe0 | (cp >> 12)) + (0x80 | ((cp >> 6) & 63)) + (0x80 | (cp & 63));
        return (0xf0 | (cp >> 18)) + (0x80 | ((cp >> 12) & 63)) + (0x80 | ((cp >> 6) & 63)) + (0x80 | (cp & 63));
    }
    static int firstByte(int cp) {
        return cp < 128 ? cp : cp < 2048 ? 0xc0 | (cp >> 6) : cp < 65536 ? 0xe0 | (cp >> 12) : 0xf0 | (cp >> 18);
    }
    static final class View {
        final String text;
        final byte[] bytes;
        View(String text, byte[] bytes) { this.text=text; this.bytes=bytes; }
        int length() { return text == null ? bytes.length : text.length(); }
        int at(int i) { return text == null ? bytes[i]&255 : text.charAt(i); }
        int value(int i) { return text == null ? at(i) : text.codePointAt(i); }
        int width(int i) { return text == null ? 1 : Character.charCount(value(i)); }
        int sumAt(int i) { return text == null ? at(i) : byteSum(value(i)); }
        boolean starts(int pos, String expected) {
            if (pos > length() || expected.length() > length()-pos) return false;
            for (int i=0;i<expected.length();i++) if (at(pos+i) != expected.charAt(i)) return false;
            return true;
        }
    }
    static Result csv(View s) {
        int i=0, state=0; long fields=1, sum=0; int n=s.length();
        while (i<n) {
            int c=s.at(i);
            if (state==2) {
                if (c==34) {
                    if (i+1<n && s.at(i+1)==34) { sum+=34; i++; } else state=3;
                } else {
                    if ((c<32 && c!=13 && c!=10) || c==127) return REJECTED;
                    sum+=s.sumAt(i); i+=s.width(i)-1;
                }
            } else if (c==44) { fields++; state=0; }
            else if (c==13 && i+1<n && s.at(i+1)==10) {
                if (fields!=4) return REJECTED; sum+=fields*13+257; fields=1; state=0; i++;
            } else if (c==13 || c==10 || state==3) return REJECTED;
            else if (c==34) { if (state!=0) return REJECTED; state=2; }
            else { if (c<32 || c==127) return REJECTED; state=1; sum+=s.sumAt(i); i+=s.width(i)-1; }
            i++;
        }
        if (state==2) return REJECTED;
        if (state!=0 || fields!=1) { if (fields!=4) return REJECTED; sum+=fields*13+257; }
        return new Result(true,sum);
    }
    static boolean digit(int c) { return c>=48 && c<=57; }
    static Result logparse(View s) {
        int pos=0, n=s.length(); long sum=0;
        while (pos<n) {
            int start=pos;
            for (int part=0;part<4;part++) {
                int digits=0, value=0;
                while (pos<n && digit(s.at(pos))) {
                    if (++digits>3) return REJECTED;
                    value=value*10+s.at(pos++)-48;
                }
                if (digits==0 || value>255) return REJECTED;
                if (part<3) { if (pos==n || s.at(pos)!=46) return REJECTED; pos++; }
            }
            if (!s.starts(pos," - ")) return REJECTED;
            pos+=3;
            int begin=pos;
            while (pos<n && s.at(pos)!=32 && s.at(pos)!=13 && s.at(pos)!=10) pos++;
            if (pos==begin || !s.starts(pos," [")) return REJECTED;
            pos+=2; begin=pos;
            while (pos<n && s.at(pos)!=91 && s.at(pos)!=93 && s.at(pos)!=13 && s.at(pos)!=10) pos++;
            if (pos==begin || !s.starts(pos,"] \"")) return REJECTED;
            pos+=3; begin=pos;
            while (pos<n && s.at(pos)>=65 && s.at(pos)<=90) pos++;
            if (pos==begin || pos==n || s.at(pos)!=32) return REJECTED;
            pos++; begin=pos;
            while (pos<n && s.at(pos)!=32 && s.at(pos)!=13 && s.at(pos)!=10) pos++;
            if (pos==begin || !s.starts(pos," HTTP/1.1\" ")) return REJECTED;
            pos+=11;
            long status=0;
            for (int i=0;i<3;i++) { if (pos==n || !digit(s.at(pos))) return REJECTED; status=status*10+s.at(pos++)-48; }
            if (status<100 || status>599 || pos==n || s.at(pos)!=32) return REJECTED;
            pos++; begin=pos; long count=0;
            while (pos<n && digit(s.at(pos))) {
                if (count>429496729L) return REJECTED;
                count=count*10+s.at(pos++)-48;
                if (count>4294967295L) return REJECTED;
            }
            if (pos==begin || pos==n || s.at(pos)!=10) return REJECTED;
            pos++;
            sum+=257+status*13+count;
            for (int i=start;i<pos;i+=s.width(i)) sum+=s.sumAt(i);
        }
        return new Result(true,sum);
    }
    static Result kernel(byte[] input, int op, boolean utf16) {
        String text = null; byte[] bytes = null;
        if (utf16) {
            try {
                text=StandardCharsets.UTF_8.newDecoder().onMalformedInput(CodingErrorAction.REPORT)
                    .onUnmappableCharacter(CodingErrorAction.REPORT).decode(ByteBuffer.wrap(input)).toString();
            } catch (CharacterCodingException e) { return REJECTED; }
        } else {
            if (!valid(input)) return REJECTED;
            bytes=input.clone();
        }
        View s=new View(text,bytes);
        if (op==0) return new Result(true,input.length);
        if (op==1) {
            long sum=0, bytePos=0; int pos=0;
            if (utf16) {
                while (true) {
                    int at=text.indexOf("needle",pos);
                    if (at<0) break;
                    for (int i=pos;i<at;) { int cp=text.codePointAt(i); bytePos+=byteLength(cp); i+=Character.charCount(cp); }
                    sum+=bytePos+257; bytePos+=6; pos=at+6;
                }
            } else {
                while (pos<=bytes.length-6) {
                    if (s.starts(pos,"needle")) { sum+=pos+257; pos+=6; } else pos++;
                }
            }
            return new Result(true,sum);
        }
        if (op==2) {
            long sum=0; int pos=0;
            if (utf16) {
                while (pos<text.length()) {
                    int end=pos, length=0;
                    while (end<text.length() && length<4096) { int cp=text.codePointAt(end); length+=byteLength(cp); end+=Character.charCount(cp); }
                    String part=text.substring(pos,end);
                    sum+=length+firstByte(part.codePointAt(0)); pos=end;
                }
            } else {
                while (pos<bytes.length) {
                    int end=Math.min(pos+4096,bytes.length);
                    while (end<bytes.length && (bytes[end]&0xc0)==0x80) end++;
                    byte[] part=java.util.Arrays.copyOfRange(bytes,pos,end);
                    sum+=part.length+(part[0]&255); pos=end;
                }
            }
            return new Result(true,sum);
        }
        if (op==3) {
            long sum=0;
            if (utf16) { for (int i=0;i<text.length();) { int cp=text.codePointAt(i); sum+=cp; i+=Character.charCount(cp); } }
            else {
                for (int i=0;i<bytes.length;) {
                    int cp=bytes[i++]&255, count=0;
                    if (cp>=0xf0) { cp&=7; count=3; } else if (cp>=0xe0) { cp&=15; count=2; } else if (cp>=0xc0) { cp&=31; count=1; }
                    while (count-->0) cp=(cp<<6)|(bytes[i++]&63);
                    sum+=cp;
                }
            }
            return new Result(true,sum);
        }
        return op==4 ? csv(s) : logparse(s);
    }
    static long allocationCount(byte[] input, int op, boolean utf16, Result expected) throws IOException {
        Path file=Files.createTempFile("zorn-text-allocation-", ".jfr");
        if (Boolean.parseBoolean(ManagementFactory.getPlatformMXBean(HotSpotDiagnosticMXBean.class)
                                 .getVMOption("UseTLAB").getValue()))
            throw new IllegalStateException("allocation profiling requires -XX:-UseTLAB");
        long thread=Thread.currentThread().threadId();
        Result result;
        try (Recording recording=new Recording()) {
            recording.enable("jdk.ObjectAllocationOutsideTLAB").withStackTrace();
            recording.start();
            result=kernel(input,op,utf16);
            recording.stop(); recording.dump(file);
        }
        if (!result.equals(expected)) throw new IllegalStateException("profile result differs");
        long count=0;
        try (RecordingFile events=new RecordingFile(file)) {
            while (events.hasMoreEvents()) {
                var event=events.readEvent();
                if (!event.getEventType().getName().equals("jdk.ObjectAllocationOutsideTLAB") ||
                    event.getThread()==null || event.getThread().getJavaThreadId()!=thread || event.getStackTrace()==null) continue;
                for (var frame : event.getStackTrace().getFrames()) {
                    if (frame.getMethod().getType().getName().equals("TextJava") && frame.getMethod().getName().equals("kernel")) {
                        count++; break;
                    }
                }
            }
        } finally { Files.deleteIfExists(file); }
        return count;
    }
    public static void main(String[] args) throws Exception {
        if (args.length!=5) throw new IllegalArgumentException("usage");
        boolean utf16=switch(args[0]) { case "string" -> true; case "bytes" -> false; default -> throw new IllegalArgumentException("view"); };
        byte[] input=Files.readAllBytes(Path.of(args[1]));
        int op=Integer.parseInt(args[2]), warmup=Integer.parseInt(args[3]), samples=Integer.parseInt(args[4]);
        if (op<0 || op>5 || warmup<0 || samples<1) throw new IllegalArgumentException("arguments");
        com.sun.management.ThreadMXBean memory=(com.sun.management.ThreadMXBean)ManagementFactory.getThreadMXBean();
        if (!memory.isThreadAllocatedMemorySupported()) throw new IllegalStateException("thread allocation bytes unavailable");
        memory.setThreadAllocatedMemoryEnabled(true);
        long id=Thread.currentThread().threadId();
        List<Long> times=new ArrayList<>(), allocated=new ArrayList<>(), counts=new ArrayList<>();
        Result expected=null;
        for (int i=0;i<warmup+samples;i++) {
            long before=memory.getThreadAllocatedBytes(id), start=System.nanoTime();
            Result got=kernel(input,op,utf16);
            long ns=System.nanoTime()-start, bytes=memory.getThreadAllocatedBytes(id)-before;
            if (expected!=null && !expected.equals(got)) throw new IllegalStateException("unstable result");
            expected=got;
            if (i>=warmup) { times.add(ns); allocated.add(bytes); }
        }
        if (!"0".equals(System.getenv("TEXT_ALLOC_PROFILE")))
            for (int i=0;i<samples;i++) counts.add(allocationCount(input,op,utf16,expected));
        System.out.printf("{\"accepted\":%s,\"checksum\":%d,\"ns_per_step\":%s,\"allocated_bytes\":%s,\"allocation_calls\":%s}%n", expected.accepted(),expected.checksum(),times,allocated,counts);
    }
}
