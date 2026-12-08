extern "c" fn realloc(?*anyopaque, usize) ?*anyopaque;
extern "c" fn free(?*anyopaque) void;
extern "c" fn abort() noreturn;
const Node = struct { x0:f64, y0:f64, width:f64, mass:f64, mx:f64, my:f64, body:i32, children:[4]i32 };
const Vector = struct { x:f64=0, y:f64=0 };
const Tree = struct { nodes:?[*]Node=null, len:usize=0, cap:usize=0, a:[*]f64, b:[*]f64, mass:[*]f64 };
fn newNode(t:*Tree,x:f64,y:f64,w:f64) usize {
    if(t.len==t.cap){const cap=if(t.cap==0) 16 else t.cap*2;const raw=realloc(if(t.nodes) |p| @ptrCast(p) else null,cap*@sizeOf(Node)) orelse abort();t.nodes=@ptrCast(@alignCast(raw));t.cap=cap;}
    const h=t.len;t.len+=1;t.nodes.?[h]=Node{.x0=x,.y0=y,.width=w,.mass=0,.mx=0,.my=0,.body=-1,.children=.{-1,-1,-1,-1}};return h;
}
fn quadrant(n:Node,x:f64,y:f64) usize {
    @setFloatMode(.strict);return (if(x>=n.x0+n.width*0.5) @as(usize,1) else 0)+(if(y>=n.y0+n.width*0.5) @as(usize,2) else 0);
}
fn child(t:*Tree,p:usize,q:usize) usize {
    @setFloatMode(.strict);const n=t.nodes.?[p];if(n.children[q]>=0)return @intCast(n.children[q]);
    const half=n.width*0.5;const h=newNode(t,n.x0+(if(q%2!=0) half else 0),n.y0+(if(q>=2) half else 0),half);
    t.nodes.?[p].children[q]=@intCast(h);return h;
}
fn insert(t:*Tree,i:usize) void {
    @setFloatMode(.strict);var h:usize=0;
    while(true){const n=t.nodes.?[h];t.nodes.?[h].mass+=t.mass[i];t.nodes.?[h].mx+=t.mass[i]*t.a[i];t.nodes.?[h].my+=t.mass[i]*t.b[i];
        if(n.body == -1){t.nodes.?[h].body=@intCast(i);return;}
        if(n.body>=0){const old:usize=@intCast(n.body);t.nodes.?[h].body = -2;const oh=child(t,h,quadrant(n,t.a[old],t.b[old]));
            t.nodes.?[oh].body=n.body;t.nodes.?[oh].mass=t.mass[old];t.nodes.?[oh].mx=t.mass[old]*t.a[old];t.nodes.?[oh].my=t.mass[old]*t.b[old];}
        h=child(t,h,quadrant(n,t.a[i],t.b[i]));
    }
}
fn force(t:*const Tree,h:usize,i:usize,v:*Vector) void {
    @setFloatMode(.strict);const n=t.nodes.?[h];if(n.body==@as(i32,@intCast(i)))return;
    var cx=n.mx/n.mass;var cy=n.my/n.mass;if(n.body>=0){const j:usize=@intCast(n.body);cx=t.a[j];cy=t.b[j];}
    const dx=cx-t.a[i];const dy=cy-t.b[i];const dist2=dx*dx+dy*dy;
    const contains=t.a[i]>=n.x0 and t.a[i]<n.x0+n.width and t.b[i]>=n.y0 and t.b[i]<n.y0+n.width;
    if(n.body>=0 or (!contains and n.width*n.width<0.25*dist2)){const softened=dist2+0.0001;const scale=n.mass/(softened*@sqrt(softened));v.x+=dx*scale;v.y+=dy*scale;}
    else{for(n.children) |c| {if(c>=0) force(t,@intCast(c),i,v);}}
}
pub export fn physics_kernel(mode:u32,n:usize,a:[*]f64,b:[*]f64,c:[*]f64,d:[*]f64,e:[*]f64,f:[*]f64,g:[*]f64) void {
    @setFloatMode(.strict);
    if(mode==0){var step:usize=0;while(step<200):(step+=1){const src=if(step%2==0)a else b;const dst=if(step%2==0)b else a;
        var y:usize=1;while(y<n-1):(y+=1){var x:usize=1;while(x<n-1):(x+=1){const p=y*n+x;dst[p]=0.25*(src[p-n]+src[p+n]+src[p-1]+src[p+1]);}}}}
    else {var step:usize=0;while(step<3):(step+=1){var t=Tree{.a=a,.b=b,.mass=e};_=newNode(&t,0,0,1);
        var i:usize=0;while(i<n):(i+=1)insert(&t,i);i=0;while(i<n):(i+=1){var v=Vector{};force(&t,0,i,&v);f[i]=v.x;g[i]=v.y;}
        i=0;while(i<n):(i+=1){c[i]+=f[i]*0.0001;d[i]+=g[i]*0.0001;a[i]+=c[i]*0.0001;b[i]+=d[i]*0.0001;}
        free(if(t.nodes) |p| @ptrCast(p) else null);
    }}
}
