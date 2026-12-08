import java.nio.ByteBuffer;
import java.nio.ByteOrder;
import java.nio.file.Files;
import java.nio.file.Path;

public class PhysicsJava {
    static class Node {
        double x0,y0,width,mass,mx,my; int body=-1; Node[] children=new Node[4];
        Node(double x,double y,double w) {x0=x;y0=y;width=w;}
    }
    static class Vec {double x,y;}
    static int quadrant(Node n,double x,double y) {return (x>=n.x0+n.width*0.5?1:0)+(y>=n.y0+n.width*0.5?2:0);}
    static Node child(Node n,int q) {
        if (n.children[q]==null) {double half=n.width*0.5; n.children[q]=new Node(n.x0+(q%2!=0?half:0.0),n.y0+(q>=2?half:0.0),half);}
        return n.children[q];
    }
    static void insert(Node root,int i,double[] a,double[] b,double[] mass) {
        Node n=root;
        while (true) {
            int old=n.body; n.mass+=mass[i]; n.mx+=mass[i]*a[i]; n.my+=mass[i]*b[i];
            if (old==-1) {n.body=i;return;}
            if (old>=0) {n.body=-2; Node p=child(n,quadrant(n,a[old],b[old])); p.body=old;p.mass=mass[old];p.mx=mass[old]*a[old];p.my=mass[old]*b[old];}
            n=child(n,quadrant(n,a[i],b[i]));
        }
    }
    static void force(Node n,int i,double[] a,double[] b,Vec v) {
        if (n.body==i) return;
        double cx=n.mx/n.mass,cy=n.my/n.mass;
        if(n.body>=0){cx=a[n.body];cy=b[n.body];}
        double dx=cx-a[i],dy=cy-b[i],dist2=dx*dx+dy*dy;
        boolean contains=a[i]>=n.x0 && a[i]<n.x0+n.width && b[i]>=n.y0 && b[i]<n.y0+n.width;
        if(n.body>=0 || (!contains && n.width*n.width<0.25*dist2)) {
            double softened=dist2+0.0001,scale=n.mass/(softened*Math.sqrt(softened));v.x+=dx*scale;v.y+=dy*scale;
        } else for(Node c:n.children) if(c!=null) force(c,i,a,b,v);
    }
    static void kernel(int mode,int n,double[][] v) {
        double[] a=v[0],b=v[1],c=v[2],d=v[3],e=v[4],f=v[5],g=v[6];
        if(mode==0) {
            for(int step=0;step<200;step++) {double[] src=step%2==0?a:b,dst=step%2==0?b:a;
                for(int y=1;y<n-1;y++) for(int x=1;x<n-1;x++){int p=y*n+x;dst[p]=0.25*(src[p-n]+src[p+n]+src[p-1]+src[p+1]);}}
        } else {
            for(int step=0;step<3;step++) {
                Node root=new Node(0,0,1);for(int i=0;i<n;i++)insert(root,i,a,b,e);
                for(int i=0;i<n;i++){Vec out=new Vec();force(root,i,a,b,out);f[i]=out.x;g[i]=out.y;}
                for(int i=0;i<n;i++){c[i]+=f[i]*0.0001;d[i]+=g[i]*0.0001;a[i]+=c[i]*0.0001;b[i]+=d[i]*0.0001;}
            }
        }
    }
    public static void main(String[] args) throws Exception {
        int mode=Integer.parseInt(args[0]),n=Integer.parseInt(args[1]),count=mode==0?n*n:n;
        double[][] v=new double[7][count]; ByteBuffer in=ByteBuffer.wrap(Files.readAllBytes(Path.of(args[2]))).order(ByteOrder.LITTLE_ENDIAN);
        for(int i=0;i<(mode==0?1:5);i++) for(int j=0;j<count;j++)v[i][j]=in.getDouble();
        if(in.hasRemaining())throw new IllegalArgumentException("trailing input");
        long start=System.nanoTime();kernel(mode,n,v);long elapsed=System.nanoTime()-start;
        ByteBuffer out=ByteBuffer.allocate(count*(mode==0?1:4)*8).order(ByteOrder.LITTLE_ENDIAN);
        for(int i=0;i<(mode==0?1:4);i++)for(double x:v[i])out.putDouble(x);
        Files.write(Path.of(args[3]),out.array());System.out.println("{\"elapsed_ns\":"+elapsed+"}");
    }
}
