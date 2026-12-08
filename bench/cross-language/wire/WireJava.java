import java.io.ByteArrayOutputStream;
import java.nio.ByteBuffer;
import java.nio.charset.CharacterCodingException;
import java.nio.charset.CodingErrorAction;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.Arrays;

public final class WireJava {
    static final class Invalid extends Exception { private static final long serialVersionUID = 1L; }
    static final class Reader {
        final byte[] data; int pos;
        Reader(byte[] data) { this.data=data; }
        byte[] take(long n) throws Invalid {
            if (n<0 || n>data.length-pos) throw new Invalid();
            int start=pos; pos+=(int)n; return Arrays.copyOfRange(data,start,pos);
        }
        int read() throws Invalid { if (pos>=data.length) throw new Invalid(); return data[pos++]&255; }
        long be(int n) throws Invalid { long x=0; for (int i=0;i<n;++i) x=(x<<8)|read(); return x; }
        void expect(byte[] s) throws Invalid { if (!Arrays.equals(take(s.length),s)) throw new Invalid(); }
        long var() throws Invalid {
            long x=0; for (int i=0;i<5;++i) { int b=read(); if (i==4 && b>15) throw new Invalid();
                x|=(long)(b&127)<<(7*i); if (b<128) { if (i>0 && b==0) throw new Invalid(); return x; } }
            throw new Invalid();
        }
        boolean done() { return pos==data.length; }
    }
    static final class Writer {
        final ByteArrayOutputStream data=new ByteArrayOutputStream();
        void b(int x) { data.write(x); }
        void bytes(byte[] x) { data.write(x,0,x.length); }
        void be(long x,int n) { for (int i=n-1;i>=0;--i) b((int)(x>>>(8*i))); }
        void var(long x) { while (x>=128) { b((int)(x&127)|128); x>>>=7; } b((int)x); }
        byte[] result() { return data.toByteArray(); }
        int size() { return data.size(); }
    }
    static final class Record {
        long id; byte[] text; long[] values=new long[3];
    }
    static void textCheck(byte[] text) throws Invalid {
        try { StandardCharsets.UTF_8.newDecoder().onMalformedInput(CodingErrorAction.REPORT)
            .onUnmappableCharacter(CodingErrorAction.REPORT).decode(ByteBuffer.wrap(text)); }
        catch (CharacterCodingException ex) { throw new Invalid(); }
    }
    static Record rawGet(Reader r) throws Invalid {
        Record v=new Record(); v.id=r.be(4); v.text=r.take(r.be(4)); textCheck(v.text);
        for (int i=0;i<3;++i) v.values[i]=r.be(4); return v;
    }
    static void rawPut(Writer w,Record v) { w.be(v.id,4);w.be(v.text.length,4);w.bytes(v.text);for(long x:v.values) w.be(x,4); }
    static void mpUintPut(Writer w,long x) {
        if(x<128) w.b((int)x); else if(x<256) {w.b(0xcc);w.be(x,1);} else if(x<65536) {w.b(0xcd);w.be(x,2);} else {w.b(0xce);w.be(x,4);}
    }
    static long mpUintGet(Reader r) throws Invalid {
        int tag=r.read(); if(tag<128) return tag; int width;long min;
        if(tag==0xcc){width=1;min=128;}else if(tag==0xcd){width=2;min=256;}else if(tag==0xce){width=4;min=65536;}else throw new Invalid();
        long x=r.be(width);if(x<min)throw new Invalid();return x;
    }
    static void mpTextPut(Writer w,int n) {
        if(n<32)w.b(0xa0|n);else if(n<256){w.b(0xd9);w.be(n,1);}else if(n<65536){w.b(0xda);w.be(n,2);}else{w.b(0xdb);w.be(n,4);}
    }
    static long mpTextGet(Reader r) throws Invalid {
        int tag=r.read();if(tag>=0xa0&&tag<=0xbf)return tag&31;int width;long min;
        if(tag==0xd9){width=1;min=32;}else if(tag==0xda){width=2;min=256;}else if(tag==0xdb){width=4;min=65536;}else throw new Invalid();
        long n=r.be(width);if(n<min)throw new Invalid();return n;
    }
    static void cbPut(Writer w,int major,long x) {
        if(x<24)w.b(major*32+(int)x);else if(x<256){w.b(major*32+24);w.be(x,1);}else if(x<65536){w.b(major*32+25);w.be(x,2);}else{w.b(major*32+26);w.be(x,4);}
    }
    static long cbGet(Reader r,int major) throws Invalid {
        int tag=r.read();if(tag>>5!=major)throw new Invalid();int x=tag&31;if(x<24)return x;int width;long min;
        if(x==24){width=1;min=24;}else if(x==25){width=2;min=256;}else if(x==26){width=4;min=65536;}else throw new Invalid();
        long value=r.be(width);if(value<min)throw new Invalid();return value;
    }
    static byte[] lit(String s){return s.getBytes(StandardCharsets.ISO_8859_1);}
    static final byte[] MP_ID=lit("\u0083\u00a2id"),MP_TEXT=lit("\u00a4text"),MP_VALUES=lit("\u00a6values\u0093"),
        CB_ID=lit("\u00a3\u0062id"),CB_TEXT=lit("\u0064text"),CB_VALUES=lit("\u0066values\u0083"),
        MASK={(byte)0x12,(byte)0x34,(byte)0x56,(byte)0x78};
    static byte[] encode(String format,byte[] input) throws Invalid {
        Reader r=new Reader(input);Writer w=new Writer();
        while(!r.done()){
            int start=r.pos;Record v=rawGet(r);
            switch(format){
            case "protobuf":{
                Writer b=new Writer(),p=new Writer();for(long x:v.values)p.var(x);
                b.b(8);b.var(v.id);b.b(18);b.var(v.text.length);b.bytes(v.text);b.b(26);b.var(p.size());b.bytes(p.result());
                w.var(b.size());w.bytes(b.result());break;}
            case "msgpack":w.bytes(MP_ID);mpUintPut(w,v.id);w.bytes(MP_TEXT);mpTextPut(w,v.text.length);w.bytes(v.text);w.bytes(MP_VALUES);for(long x:v.values)mpUintPut(w,x);break;
            case "cbor":w.bytes(CB_ID);cbPut(w,0,v.id);w.bytes(CB_TEXT);cbPut(w,3,v.text.length);w.bytes(v.text);w.bytes(CB_VALUES);for(long x:v.values)cbPut(w,0,x);break;
            case "websocket":{
                int n=r.pos-start;w.b(0x82);if(n<126)w.b(0x80|n);else if(n<=65535){w.b(0xfe);w.be(n,2);}else{w.b(0xff);w.be(n,8);}
                w.bytes(MASK);for(int i=0;i<n;++i)w.b(input[start+i]^MASK[i&3]);break;}
            default:throw new Invalid();
            }
        }return w.result();
    }
    static byte[] decode(String format,byte[] input) throws Invalid {
        Reader r=new Reader(input);Writer w=new Writer();
        while(!r.done()){
            Record v=new Record();
            switch(format){
            case "protobuf":{
                Reader b=new Reader(r.take(r.var()));b.expect(new byte[]{8});v.id=b.var();b.expect(new byte[]{18});v.text=b.take(b.var());textCheck(v.text);
                b.expect(new byte[]{26});Reader p=new Reader(b.take(b.var()));for(int i=0;i<3;++i)v.values[i]=p.var();if(!b.done()||!p.done())throw new Invalid();break;}
            case "msgpack":r.expect(MP_ID);v.id=mpUintGet(r);r.expect(MP_TEXT);v.text=r.take(mpTextGet(r));textCheck(v.text);r.expect(MP_VALUES);for(int i=0;i<3;++i)v.values[i]=mpUintGet(r);break;
            case "cbor":r.expect(CB_ID);v.id=cbGet(r,0);r.expect(CB_TEXT);v.text=r.take(cbGet(r,3));textCheck(v.text);r.expect(CB_VALUES);for(int i=0;i<3;++i)v.values[i]=cbGet(r,0);break;
            case "websocket":{
                if(r.read()!=0x82)throw new Invalid();int tag=r.read();if((tag&128)==0)throw new Invalid();long n=tag&127;
                if(n==126){n=r.be(2);if(n<126)throw new Invalid();}else if(n==127){n=r.be(8);if(n<65536)throw new Invalid();}
                byte[] key=r.take(4),data=r.take(n),raw=new byte[data.length];for(int i=0;i<data.length;++i)raw[i]=(byte)(data[i]^key[i&3]);
                Reader b=new Reader(raw);v=rawGet(b);if(!b.done())throw new Invalid();break;}
            default:throw new Invalid();
            }rawPut(w,v);
        }return w.result();
    }
    public static void main(String[] args) throws Exception {
        if(args.length!=6)System.exit(2);String format=args[0],mode=args[1];
        if(!Arrays.asList("protobuf","msgpack","cbor","websocket").contains(format)||!Arrays.asList("encode","decode").contains(mode))System.exit(2);
        byte[] input=Files.readAllBytes(Path.of(args[2]));boolean reject=args[3].equals("-");byte[] expected=reject?null:Files.readAllBytes(Path.of(args[3]));
        int samples=Integer.parseInt(args[4]),warmup=Integer.parseInt(args[5]);if(samples<1||samples>10000||warmup<0||warmup>10000)System.exit(2);
        long[] times=new long[samples];
        for(int i=0;i<samples+warmup;++i){byte[] output=null;long start=System.nanoTime();try{output=mode.equals("encode")?encode(format,input):decode(format,input);}catch(Invalid ex){}
            long elapsed=System.nanoTime()-start;if(reject?output!=null:!Arrays.equals(output,expected))System.exit(1);if(i>=warmup)times[i-warmup]=elapsed;}
        if(reject)System.out.println("{\"rejected\":true}");else{StringBuilder b=new StringBuilder("{\"ns_per_step\":[");for(int i=0;i<samples;++i){if(i>0)b.append(',');b.append(times[i]);}System.out.println(b.append("]}"));}
    }
}
