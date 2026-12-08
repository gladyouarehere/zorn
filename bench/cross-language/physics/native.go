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
type Node struct { x0,y0,width,mass,mx,my float64; body int; child [4]int }
type Tree struct { nodes []Node; a,b,m []float64 }
type Vec struct { x,y float64 }
func (t *Tree) newNode(x,y,w float64) int {
    h:=len(t.nodes); t.nodes=append(t.nodes,Node{x0:x,y0:y,width:w,body:-1,child:[4]int{-1,-1,-1,-1}}); return h
}
func quadrant(n Node,x,y float64) int { q:=0; if x>=n.x0+float64(n.width*0.5) {q++}; if y>=n.y0+float64(n.width*0.5) {q+=2}; return q }
func (t *Tree) child(p,q int) int {
    n:=t.nodes[p]; if n.child[q]>=0 {return n.child[q]}; half:=n.width*0.5; x,y:=n.x0,n.y0
    if q%2!=0 {x+=half}; if q>=2 {y+=half}; h:=t.newNode(x,y,half); t.nodes[p].child[q]=h; return h
}
func (t *Tree) insert(i int) {
    h:=0
    for { n:=t.nodes[h]; t.nodes[h].mass+=t.m[i]; t.nodes[h].mx+=float64(t.m[i]*t.a[i]); t.nodes[h].my+=float64(t.m[i]*t.b[i])
        if n.body == -1 {t.nodes[h].body=i; return}
        if n.body>=0 { old:=n.body; t.nodes[h].body = -2; oh:=t.child(h,quadrant(n,t.a[old],t.b[old]))
            t.nodes[oh].body=old; t.nodes[oh].mass=t.m[old]; t.nodes[oh].mx=t.m[old]*t.a[old]; t.nodes[oh].my=t.m[old]*t.b[old]
        }; h=t.child(h,quadrant(n,t.a[i],t.b[i]))
    }
}
func (t *Tree) force(h,i int,v *Vec) {
    n:=t.nodes[h]; if n.body==i {return}; cx,cy:=n.mx/n.mass,n.my/n.mass
    if n.body>=0 {cx,cy=t.a[n.body],t.b[n.body]}; dx,dy:=cx-t.a[i],cy-t.b[i]; dist2:=float64(dx*dx)+float64(dy*dy)
    contains:=t.a[i]>=n.x0 && t.a[i]<n.x0+n.width && t.b[i]>=n.y0 && t.b[i]<n.y0+n.width
    if n.body>=0 || (!contains && float64(n.width*n.width)<0.25*dist2) {
        softened:=dist2+0.0001; scale:=n.mass/(softened*math.Sqrt(softened)); v.x+=float64(dx*scale); v.y+=float64(dy*scale)
    } else {for _,c:=range n.child {if c>=0 {t.force(c,i,v)}}}
}
func kernel(mode,n int,v [][]float64) {
    a,b,c,d,e,f,g:=v[0],v[1],v[2],v[3],v[4],v[5],v[6]
    if mode==0 {for step:=0;step<200;step++ {src,dst:=a,b; if step%2!=0 {src,dst=b,a}; for y:=1;y<n-1;y++ {for x:=1;x<n-1;x++ {p:=y*n+x; dst[p]=0.25*(src[p-n]+src[p+n]+src[p-1]+src[p+1])}}}} else {
        for step:=0;step<3;step++ {t:=Tree{a:a,b:b,m:e}; t.newNode(0,0,1); for i:=0;i<n;i++ {t.insert(i)}
            for i:=0;i<n;i++ {v:=Vec{}; t.force(0,i,&v); f[i],g[i]=v.x,v.y}
            for i:=0;i<n;i++ {c[i]+=float64(f[i]*0.0001);d[i]+=float64(g[i]*0.0001);a[i]+=float64(c[i]*0.0001);b[i]+=float64(d[i]*0.0001)}
        }
    }
}
func must(e error) {if e!=nil {panic(e)}}
func main() {
    mode,err:=strconv.Atoi(os.Args[1]);must(err);n,err:=strconv.Atoi(os.Args[2]);must(err);count:=n;if mode==0 {count=n*n}
    v:=make([][]float64,7); for i:=range v {v[i]=make([]float64,count)}
    in,err:=os.Open(os.Args[3]);must(err);r:=bufio.NewReader(in);inputs:=1;if mode==1 {inputs=5};for i:=0;i<inputs;i++ {must(binary.Read(r,binary.LittleEndian,v[i]))};if _,err=r.ReadByte();err==nil {panic("trailing input")};must(in.Close())
    start:=time.Now();kernel(mode,n,v);elapsed:=time.Since(start).Nanoseconds()
    out,err:=os.Create(os.Args[4]);must(err);w:=bufio.NewWriter(out);outputs:=1;if mode==1 {outputs=4};for i:=0;i<outputs;i++ {must(binary.Write(w,binary.LittleEndian,v[i]))};must(w.Flush());must(out.Close());fmt.Printf("{\"elapsed_ns\":%d}\n",elapsed)
}
