import java.io.BufferedInputStream;
import java.io.FileInputStream;
import java.io.IOException;

public final class DispatchJava {
    record Instruction(int op, long arg) {}
    record Node(int op, long value) {}
    static final class Result {
        final long[] registers = new long[8];
        final long[] memory = new long[128];
        long steps;
    }
    static Result run(Instruction[] code) {
        long[] stack = new long[1024], locals = new long[512];
        int[] returns = new int[64];
        int sp=0, depth=0, pc=0;
        Result result=new Result();
        while (true) {
            Instruction ins=code[pc++];
            if (++result.steps>10000000) throw new IllegalStateException("instruction limit");
            int arg=(int)ins.arg();
            long x,y;
            switch (ins.op()) {
                case 0:
                    if (sp!=0 || depth!=0) throw new IllegalStateException("unbalanced stack");
                    System.arraycopy(locals,0,result.registers,0,8); return result;
                case 1: stack[sp++]=ins.arg(); break;
                case 2: --sp; break;
                case 3: stack[sp]=stack[sp-1]; ++sp; break;
                case 4: y=stack[--sp]; x=stack[--sp]; stack[sp++]=y; stack[sp++]=x; break;
                case 5: y=stack[--sp]; x=stack[--sp]; stack[sp++]=x+y; break;
                case 6: y=stack[--sp]; x=stack[--sp]; stack[sp++]=x-y; break;
                case 7: y=stack[--sp]; x=stack[--sp]; stack[sp++]=x*y; break;
                case 8: y=stack[--sp]; x=stack[--sp]; stack[sp++]=x/y; break;
                case 9: y=stack[--sp]; x=stack[--sp]; stack[sp++]=x%y; break;
                case 10: y=stack[--sp]; x=stack[--sp]; stack[sp++]=x==y?1:0; break;
                case 11: y=stack[--sp]; x=stack[--sp]; stack[sp++]=x!=y?1:0; break;
                case 12: y=stack[--sp]; x=stack[--sp]; stack[sp++]=x<y?1:0; break;
                case 13: y=stack[--sp]; x=stack[--sp]; stack[sp++]=x<=y?1:0; break;
                case 14: y=stack[--sp]; x=stack[--sp]; stack[sp++]=x>y?1:0; break;
                case 15: y=stack[--sp]; x=stack[--sp]; stack[sp++]=x>=y?1:0; break;
                case 16: pc=arg; break;
                case 17: if(stack[--sp]==0) pc=arg; break;
                case 18: if(stack[--sp]!=0) pc=arg; break;
                case 19: stack[sp++]=locals[depth*8+arg]; break;
                case 20: locals[depth*8+arg]=stack[--sp]; break;
                case 21:
                    x=stack[--sp]; returns[depth++]=pc;
                    java.util.Arrays.fill(locals,depth*8,depth*8+8,0);
                    locals[depth*8]=x; pc=arg; break;
                case 22: pc=returns[--depth]; break;
                case 23: x=stack[--sp]; stack[sp++]=result.memory[(int)x]; break;
                case 24: y=stack[--sp]; x=stack[--sp]; result.memory[(int)x]=y; break;
                case 25: y=stack[--sp]; x=stack[--sp]; stack[sp++]=x&y; break;
                case 26: y=stack[--sp]; x=stack[--sp]; stack[sp++]=x|y; break;
                case 27: y=stack[--sp]; x=stack[--sp]; stack[sp++]=x^y; break;
                case 28: y=stack[--sp]; x=stack[--sp]; stack[sp++]=x<<y; break;
                case 29: y=stack[--sp]; x=stack[--sp]; stack[sp++]=x>>y; break;
                case 30: stack[sp-1]=-stack[sp-1]; break;
                case 31: break;
                default: throw new IllegalStateException("invalid opcode");
            }
        }
    }
    static long evaluate(Node[] tree,int index,long[] visits) {
        visits[0]++;
        Node node=tree[index];
        if(node.op()==0) return node.value();
        long a=evaluate(tree,2*index+1,visits), b=evaluate(tree,2*index+2,visits);
        return node.op()==1?a+b:node.op()==2?a-b:a*b;
    }
    static long number(BufferedInputStream in) throws IOException {
        int c; do { c=in.read(); } while(c>=0 && c<=32);
        boolean negative=c=='-'; if(negative) c=in.read();
        if(c<'0'||c>'9') throw new IOException("invalid fixture");
        long n=0; do { n=n*10+c-'0'; c=in.read(); } while(c>='0'&&c<='9');
        return negative?-n:n;
    }
    static void array(StringBuilder out,long[] a) {
        out.append('['); for(int i=0;i<a.length;i++) { if(i>0) out.append(','); out.append(a[i]); } out.append(']');
    }
    public static void main(String[] args) throws Exception {
        if(args.length!=3) throw new IllegalArgumentException("PROGRAM WARMUP SAMPLES");
        Instruction[] code;
        try (BufferedInputStream in=new BufferedInputStream(new FileInputStream(args[0]))) {
            int n=(int)number(in); if(n<1||n>512) throw new IOException("invalid length");
            code=new Instruction[n];
            for(int i=0;i<n;i++) { int op=(int)number(in); long value=number(in); if(op<0||op>=32) throw new IOException("invalid opcode"); code[i]=new Instruction(op,value); }
        }
        int warmup=Integer.parseInt(args[1]), samples=Integer.parseInt(args[2]);
        if(warmup<0||samples<1) throw new IllegalArgumentException("invalid sample count");
        Node[] tree=new Node[511];
        for(int i=0;i<511;i++) tree[i]=i>=255?new Node(0,i%7+1):new Node(i>=127&&i%3==2?3:i%2==0?1:2,i);
        StringBuilder out=new StringBuilder("[");
        for(int i=0;i<warmup+samples;i++) {
            long start=System.nanoTime(); Result vm=run(code); long vmNs=System.nanoTime()-start;
            long[] visits={0}; start=System.nanoTime(); long ast=evaluate(tree,0,visits); long astNs=System.nanoTime()-start;
            if(i>0) out.append(','); out.append("{\"vm\":{\"registers\":"); array(out,vm.registers);
            out.append(",\"memory\":"); array(out,vm.memory); out.append(",\"steps\":").append(vm.steps);
            out.append("},\"ast\":").append(ast).append(",\"ast_visits\":").append(visits[0]);
            out.append(",\"vm_ns\":").append(vmNs).append(",\"ast_ns\":").append(astNs).append('}');
        }
        System.out.println(out.append(']'));
    }
}
