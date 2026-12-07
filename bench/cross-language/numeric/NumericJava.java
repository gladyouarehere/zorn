import java.nio.ByteBuffer;
import java.nio.ByteOrder;
import java.nio.file.Files;
import java.nio.file.Path;

public final class NumericJava {
    static void kernel(int mode, int n, double[] a, double[] b, double[] c, byte[] pixels) {
        if (mode == 0) {
            for (int i=0;i<n;i++) for (int k=0;k<n;k++) {
                double value=a[i*n+k];
                for (int j=0;j<n;j++) c[i*n+j] += value*b[k*n+j];
            }
        } else if (mode == 1) {
            int j=0;
            for (int i=1;i<n;i++) { int bit=n/2; while (j>=bit) {j-=bit;bit/=2;} j+=bit;
                if (i<j) {double r=a[i],im=b[i];a[i]=a[j];b[i]=b[j];a[j]=r;b[j]=im;}
            }
            int stage=0;
            for (int len=2;len<=n;len*=2,stage++) {
                double wr0=c[stage*2],wi0=c[stage*2+1];int half=len/2;
                for (int start=0;start<n;start+=len) {double wr=1.0,wi=0.0;
                    for (int k=0;k<half;k++) {int l=start+k,r=l+half;
                        double tr=wr*a[r]-wi*b[r],ti=wr*b[r]+wi*a[r],ur=a[l],ui=b[l];
                        a[l]=ur+tr;b[l]=ui+ti;a[r]=ur-tr;b[r]=ui-ti;
                        double next=wr*wr0-wi*wi0;wi=wr*wi0+wi*wr0;wr=next;
                    }
                }
            }
        } else if (mode == 2) {
            for (int y=0;y<n;y++) {double dy=((double)(2*y+1)/n-1.0)+0.07;
                for (int x=0;x<n;x++) {double dx=((double)(2*x+1)/n-1.0)-0.12,disc=1.0-dx*dx-dy*dy;int p=(y*n+x)*4;
                    if (disc>0.0) {double z=Math.sqrt(disc),light=0.3*dx-0.4*dy+0.8*z;if (light<0.0) light=0.0;
                        double shade=0.2+0.8*light;pixels[p]=(byte)(int)(220.0*shade);pixels[p+1]=(byte)(int)(140.0*shade);pixels[p+2]=(byte)(int)(80.0*shade);
                    } else {pixels[p]=12;pixels[p+1]=18;pixels[p+2]=30;}pixels[p+3]=(byte)255;
                }
            }
        } else {
            for (int p=0;p<n*n;p++) {pixels[p*4]=12;pixels[p*4+1]=18;pixels[p*4+2]=30;pixels[p*4+3]=(byte)255;}
            for (int t=0;t<16;t++) {int ax=(t*113+31)%n,ay=(t*71+17)%n,bx=(t*53+n/2)%n,by=(t*137+n/3)%n,cx=(t*97+n/4)%n,cy=(t*179+n/2)%n;
                for (int y=Math.min(ay,Math.min(by,cy));y<=Math.max(ay,Math.max(by,cy));y++) for (int x=Math.min(ax,Math.min(bx,cx));x<=Math.max(ax,Math.max(bx,cx));x++) {
                    long e0=(long)(x-ax)*(by-ay)-(long)(y-ay)*(bx-ax),e1=(long)(x-bx)*(cy-by)-(long)(y-by)*(cx-bx),e2=(long)(x-cx)*(ay-cy)-(long)(y-cy)*(ax-cx);
                    if ((e0>=0 && e1>=0 && e2>=0)||(e0<=0 && e1<=0 && e2<=0)) {int p=(y*n+x)*4;pixels[p]=(byte)((t*47+53)%256);pixels[p+1]=(byte)((t*91+37)%256);pixels[p+2]=(byte)((t*29+131)%256);}
                }
            }
        }
    }
    public static void main(String[] args) throws Exception {
        int mode=Integer.parseInt(args[0]),n=Integer.parseInt(args[1]);
        int count=mode==0?n*n:mode==1?n:0,nc=mode==0?count:mode==1?32:0;
        double[] a=new double[count],b=new double[count],c=new double[nc];byte[] pixels=new byte[mode>=2?n*n*4:0];
        byte[] raw=Files.readAllBytes(Path.of(args[2]));
        if(raw.length!=(2*count+(mode==1?32:0))*8) throw new IllegalArgumentException("invalid input");
        ByteBuffer in=ByteBuffer.wrap(raw).order(ByteOrder.LITTLE_ENDIAN);
        for(int i=0;i<count;i++) a[i]=in.getDouble();for(int i=0;i<count;i++) b[i]=in.getDouble();if(mode==1) for(int i=0;i<32;i++) c[i]=in.getDouble();
        long start=System.nanoTime();kernel(mode,n,a,b,c,pixels);long elapsed=System.nanoTime()-start;
        if(mode<2) {ByteBuffer out=ByteBuffer.allocate((mode==0?count:2*count)*8).order(ByteOrder.LITTLE_ENDIAN);
            if(mode==0) for(double v:c) out.putDouble(v);else {for(double v:a) out.putDouble(v);for(double v:b) out.putDouble(v);} Files.write(Path.of(args[3]),out.array());
        } else Files.write(Path.of(args[3]),pixels);
        System.out.printf("{\"elapsed_ns\":%d}%n",elapsed);
    }
}
