import java.io.*;
import java.lang.instrument.ClassDefinition;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.*;

/** State-preserving restart and JVM class redefinition baselines. */
public final class OwnedRestart {
    static final String[] LINES = {"alpha", "Grüße", "🌍"};
    static final Map<String, Long> COUNTS = Map.of("alpha", 11L, "Grüße", 22L, "🌍", 33L);
    static boolean sizeOK(int n) { return n == 1024 || n == 1 << 20 || n == 16 << 20 || n == 100 << 20; }
    static void require(boolean ok, String why) throws IOException { if (!ok) throw new IOException(why); }
    static void writeString(DataOutputStream out, String text) throws IOException {
        byte[] bytes = text.getBytes(StandardCharsets.UTF_8); out.writeInt(bytes.length); out.write(bytes);
    }
    static String readString(DataInputStream in) throws IOException {
        int n = in.readInt(); require(n >= 0 && n <= 1024, "bad string length");
        byte[] b = new byte[n]; in.readFully(b);
        String s = new String(b, StandardCharsets.UTF_8);
        require(Arrays.equals(b, s.getBytes(StandardCharsets.UTF_8)), "invalid UTF-8"); return s;
    }
    static final class State {
        final int size;
        final byte[] raw;
        final long[] values;
        final long[] arena;
        String label;
        List<String> lines;
        String message;
        Map<String,Long> counts;
        State(int n) throws IOException {
            require(sizeOK(n), "invalid size"); size=n; raw=new byte[n/2]; values=new long[n/32]; arena=new long[n/32];
        }
        static State create(int n) throws IOException {
            State s = new State(n);
            for (int i=0;i<s.raw.length;i++) s.raw[i]=(byte)i;
            for (int i=0;i<s.values.length;i++) s.values[i]=i;
            for (int i=0;i<s.arena.length;i++) s.arena[i]=i/4;
            s.label="owned state ✓"; s.lines=List.of(LINES); s.message="live payload"; s.counts=new TreeMap<>(COUNTS);
            return s;
        }
        void validate() throws IOException {
            require(sizeOK(size) && label.equals("owned state ✓") && lines.equals(List.of(LINES)) &&
                message.equals("live payload") && counts.equals(COUNTS), "metadata changed");
            for(int i=0;i<raw.length;i++) require(raw[i]==(byte)i,"raw changed");
            for(int i=0;i<values.length;i++) require(values[i]==i,"sequence changed");
            for(int i=0;i<arena.length;i++) require(arena[i]==i/4,"arena changed");
        }
        void save(String path) throws IOException {
            try (DataOutputStream out=new DataOutputStream(new BufferedOutputStream(new FileOutputStream(path),65536))) {
                out.writeBytes("ZROWNED1"); out.writeLong(size); out.write(raw);
                for(long value: values) out.writeLong(value); for(long value: arena) out.writeLong(value);
                writeString(out,label); out.writeInt(lines.size()); for(String line:lines) writeString(out,line);
                out.writeByte(1); writeString(out,message); out.writeInt(counts.size());
                for(var entry:new TreeMap<>(counts).entrySet()) {writeString(out,entry.getKey());out.writeLong(entry.getValue());}
            }
        }
        static State load(String path) throws IOException {
            try (DataInputStream in=new DataInputStream(new BufferedInputStream(new FileInputStream(path),65536))) {
                byte[] magic=new byte[8]; in.readFully(magic);
                require(Arrays.equals(magic,"ZROWNED1".getBytes(StandardCharsets.US_ASCII)),"bad magic");
                long n=in.readLong(); require(n>=0 && n<=Integer.MAX_VALUE && sizeOK((int)n),"invalid size");
                State s=new State((int)n); in.readFully(s.raw);
                for(int i=0;i<s.values.length;i++) s.values[i]=in.readLong();
                for(int i=0;i<s.arena.length;i++) s.arena[i]=in.readLong();
                s.label=readString(in); require(in.readInt()==3,"line count"); s.lines=new ArrayList<>();
                for(int i=0;i<3;i++) s.lines.add(readString(in));
                require(in.readUnsignedByte()==1,"message tag"); s.message=readString(in);
                require(in.readInt()==3,"map count"); s.counts=new TreeMap<>();
                for(int i=0;i<3;i++) s.counts.put(readString(in),in.readLong());
                require(in.read()==-1,"trailing bytes"); s.validate(); return s;
            }
        }
    }
    public static void main(String[] args) throws Exception {
        require(args.length==2,"usage: OwnedRestart init SIZE | restore PATH");
        State s = switch(args[0]) { case "init" -> State.create(Integer.parseInt(args[1]));
            case "restore" -> State.load(args[1]); default -> throw new IOException("unknown mode"); };
        s.validate(); System.out.println("READY " + s.size); System.out.flush();
        BufferedReader in=new BufferedReader(new InputStreamReader(System.in,StandardCharsets.UTF_8));
        for(String line;(line=in.readLine())!=null;) {
            if(line.startsWith("save ")) {s.save(line.substring(5));System.out.println("SAVED " + s.size);System.out.flush();return;}
            if(line.startsWith("swap ")) {
                require(SwapAgent.instrumentation!=null,"instrumentation unavailable");
                byte[] image=Files.readAllBytes(Path.of(line.substring(5)));
                int before=SwapTarget.value(); long start=System.nanoTime();
                SwapAgent.instrumentation.redefineClasses(new ClassDefinition(SwapTarget.class,image));
                long elapsed=System.nanoTime()-start; int after=SwapTarget.value();
                require(before!=after && (after==1 || after==2),"class did not change"); s.validate();
                System.out.println("SWAPPED " + after + " " + elapsed + " " + s.size);System.out.flush();continue;
            }
            if(line.equals("quit")) return;
            throw new IOException("unknown command");
        }
    }
}
