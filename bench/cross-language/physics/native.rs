#[derive(Clone, Copy)]
struct Node { x0:f64, y0:f64, width:f64, mass:f64, mx:f64, my:f64, body:i32, child:[i32;4] }
struct Tree<'a> { nodes:Vec<Node>, a:&'a [f64], b:&'a [f64], mass:&'a [f64] }
#[derive(Default)] struct Vector { x:f64, y:f64 }
impl<'a> Tree<'a> {
    fn new_node(&mut self,x:f64,y:f64,width:f64)->usize {
        let h=self.nodes.len();self.nodes.push(Node{x0:x,y0:y,width,mass:0.0,mx:0.0,my:0.0,body:-1,child:[-1;4]});h
    }
    fn quadrant(n:Node,x:f64,y:f64)->usize {
        (if x>=n.x0+n.width*0.5 {1} else {0})+(if y>=n.y0+n.width*0.5 {2} else {0})
    }
    fn child(&mut self,p:usize,q:usize)->usize {
        let n=self.nodes[p];if n.child[q]>=0{return n.child[q] as usize;}
        let half=n.width*0.5;let h=self.new_node(n.x0+if q%2!=0{half}else{0.0},n.y0+if q>=2{half}else{0.0},half);
        self.nodes[p].child[q]=h as i32;h
    }
    fn insert(&mut self,i:usize) {
        let mut h=0;
        loop {
            let n=self.nodes[h];self.nodes[h].mass+=self.mass[i];self.nodes[h].mx+=self.mass[i]*self.a[i];self.nodes[h].my+=self.mass[i]*self.b[i];
            if n.body == -1 {self.nodes[h].body=i as i32;return;}
            if n.body>=0 {let old=n.body as usize;self.nodes[h].body = -2;let oh=self.child(h,Self::quadrant(n,self.a[old],self.b[old]));
                self.nodes[oh].body=n.body;self.nodes[oh].mass=self.mass[old];self.nodes[oh].mx=self.mass[old]*self.a[old];self.nodes[oh].my=self.mass[old]*self.b[old];}
            h=self.child(h,Self::quadrant(n,self.a[i],self.b[i]));
        }
    }
    fn force(&self,h:usize,i:usize,v:&mut Vector) {
        let n=self.nodes[h];if n.body==i as i32{return;}
        let (mut cx,mut cy)=(n.mx/n.mass,n.my/n.mass);if n.body>=0{cx=self.a[n.body as usize];cy=self.b[n.body as usize];}
        let dx=cx-self.a[i];let dy=cy-self.b[i];let dist2=dx*dx+dy*dy;
        let contains=self.a[i]>=n.x0 && self.a[i]<n.x0+n.width && self.b[i]>=n.y0 && self.b[i]<n.y0+n.width;
        if n.body>=0 || (!contains && n.width*n.width<0.25*dist2) {
            let softened=dist2+0.0001;let scale=n.mass/(softened*softened.sqrt());v.x+=dx*scale;v.y+=dy*scale;
        }else{for c in n.child {if c>=0{self.force(c as usize,i,v);}}}
    }
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn physics_kernel(mode:u32,n:usize,a:*mut f64,b:*mut f64,c:*mut f64,d:*mut f64,e:*mut f64,f:*mut f64,g:*mut f64) {
    let count=if mode==0 {n*n} else {n};
    let (a,b,c,d,e,f,g)=unsafe{(std::slice::from_raw_parts_mut(a,count),std::slice::from_raw_parts_mut(b,count),std::slice::from_raw_parts_mut(c,count),std::slice::from_raw_parts_mut(d,count),std::slice::from_raw_parts_mut(e,count),std::slice::from_raw_parts_mut(f,count),std::slice::from_raw_parts_mut(g,count))};
    if mode==0 {for step in 0..200 {let (src,dst)=if step%2==0{(&*a,&mut *b)}else{(&*b,&mut *a)};
        for y in 1..n-1 {for x in 1..n-1 {let p=y*n+x;dst[p]=0.25*(src[p-n]+src[p+n]+src[p-1]+src[p+1]);}}}}
    else {for _step in 0..3 {
        let mut tree=Tree{nodes:Vec::new(),a,b,mass:e};tree.new_node(0.0,0.0,1.0);for i in 0..n{tree.insert(i);}
        for i in 0..n {let mut v=Vector::default();tree.force(0,i,&mut v);f[i]=v.x;g[i]=v.y;}
        for i in 0..n {c[i]+=f[i]*0.0001;d[i]+=g[i]*0.0001;a[i]+=c[i]*0.0001;b[i]+=d[i]*0.0001;}
    }}
}
