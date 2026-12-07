package main
import (
    "bufio"
    "encoding/binary"
    "fmt"
    "math"
    "os"
    "strconv"
    "time"
)
func must(err error) { if err != nil { panic(err) } }
func kernel(mode,n int, a,b,c []float64, pixels []byte) {
    if mode==0 {
        for i:=0;i<n;i++ { for k:=0;k<n;k++ {
            value:=a[i*n+k]
            for j:=0;j<n;j++ { c[i*n+j] += float64(value*b[k*n+j]) }
        }}
    } else if mode==1 {
        j:=0
        for i:=1;i<n;i++ { bit:=n/2; for j>=bit {j-=bit;bit/=2};j+=bit; if i<j {a[i],a[j]=a[j],a[i];b[i],b[j]=b[j],b[i]} }
        stage:=0
        for length:=2;length<=n;length*=2 {
            wr0,wi0,half:=c[stage*2],c[stage*2+1],length/2
            for start:=0;start<n;start+=length { wr,wi:=1.0,0.0
                for k:=0;k<half;k++ { l,r:=start+k,start+k+half
                    tr:=float64(wr*a[r])-float64(wi*b[r]); ti:=float64(wr*b[r])+float64(wi*a[r])
                    ur,ui:=a[l],b[l];a[l]=ur+tr;b[l]=ui+ti;a[r]=ur-tr;b[r]=ui-ti
                    next:=float64(wr*wr0)-float64(wi*wi0);wi=float64(wr*wi0)+float64(wi*wr0);wr=next
                }
            }; stage++
        }
    } else if mode==2 {
        for y:=0;y<n;y++ { dy:=(float64(2*y+1)/float64(n)-1.0)+0.07
            for x:=0;x<n;x++ { dx:=(float64(2*x+1)/float64(n)-1.0)-0.12
                disc:=1.0-float64(dx*dx)-float64(dy*dy);p:=(y*n+x)*4
                if disc>0 { z:=math.Sqrt(disc);light:=float64(0.3*dx)-float64(0.4*dy)+float64(0.8*z)
                    if light<0 {light=0};shade:=0.2+float64(0.8*light)
                    pixels[p]=byte(220.0*shade);pixels[p+1]=byte(140.0*shade);pixels[p+2]=byte(80.0*shade)
                } else {pixels[p]=12;pixels[p+1]=18;pixels[p+2]=30};pixels[p+3]=255
            }
        }
    } else {
        for p:=0;p<n*n;p++ {pixels[p*4]=12;pixels[p*4+1]=18;pixels[p*4+2]=30;pixels[p*4+3]=255}
        for t:=0;t<16;t++ {ax,ay:=(t*113+31)%n,(t*71+17)%n;bx,by:=(t*53+n/2)%n,(t*137+n/3)%n;cx,cy:=(t*97+n/4)%n,(t*179+n/2)%n
            for y:=min(ay,by,cy);y<=max(ay,by,cy);y++ {for x:=min(ax,bx,cx);x<=max(ax,bx,cx);x++ {
                e0:=(x-ax)*(by-ay)-(y-ay)*(bx-ax);e1:=(x-bx)*(cy-by)-(y-by)*(cx-bx);e2:=(x-cx)*(ay-cy)-(y-cy)*(ax-cx)
                if (e0>=0 && e1>=0 && e2>=0)||(e0<=0 && e1<=0 && e2<=0) {p:=(y*n+x)*4;pixels[p]=byte((t*47+53)%256);pixels[p+1]=byte((t*91+37)%256);pixels[p+2]=byte((t*29+131)%256)}
            }}
        }
    }
}
func main() {
    mode,err:=strconv.Atoi(os.Args[1]);must(err);n,err:=strconv.Atoi(os.Args[2]);must(err)
    count:=0;if mode==0 {count=n*n} else if mode==1 {count=n};nc:=0;if mode==0 {nc=count} else if mode==1 {nc=32}
    a,b,c:=make([]float64,count),make([]float64,count),make([]float64,nc);np:=0;if mode>=2 {np=n*n*4};pixels:=make([]byte,np)
    f,err:=os.Open(os.Args[3]);must(err);r:=bufio.NewReader(f);must(binary.Read(r,binary.LittleEndian,a));must(binary.Read(r,binary.LittleEndian,b));if mode==1 {must(binary.Read(r,binary.LittleEndian,c))};if _,err=r.ReadByte();err==nil {panic("trailing input")};must(f.Close())
    start:=time.Now();kernel(mode,n,a,b,c,pixels);elapsed:=time.Since(start).Nanoseconds()
    f,err=os.Create(os.Args[4]);must(err);w:=bufio.NewWriter(f)
    if mode==0 {must(binary.Write(w,binary.LittleEndian,c))} else if mode==1 {must(binary.Write(w,binary.LittleEndian,a));must(binary.Write(w,binary.LittleEndian,b))} else {_,err=w.Write(pixels);must(err)}
    must(w.Flush());must(f.Close());fmt.Printf("{\"elapsed_ns\":%d}\n",elapsed)
}
