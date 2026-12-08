'use strict';
const fs = require('fs');
class Node {
    constructor(x0,y0,width) {this.x0=x0;this.y0=y0;this.width=width;this.mass=0;this.mx=0;this.my=0;this.body=-1;this.children=[null,null,null,null];}
}
function quadrant(n,x,y) {return (x>=n.x0+n.width*0.5?1:0)+(y>=n.y0+n.width*0.5?2:0);}
function child(n,q) {
    if(n.children[q]===null){const h=n.width*0.5;n.children[q]=new Node(n.x0+(q%2?h:0),n.y0+(q>=2?h:0),h);}
    return n.children[q];
}
function insert(root,i,a,b,m) {
    let n=root;
    for(;;){const old=n.body;n.mass+=m[i];n.mx+=m[i]*a[i];n.my+=m[i]*b[i];
        if(old===-1){n.body=i;return;}
        if(old>=0){n.body=-2;const p=child(n,quadrant(n,a[old],b[old]));p.body=old;p.mass=m[old];p.mx=m[old]*a[old];p.my=m[old]*b[old];}
        n=child(n,quadrant(n,a[i],b[i]));
    }
}
function force(n,i,a,b,v) {
    if(n.body===i)return;
    let cx=n.mx/n.mass,cy=n.my/n.mass;if(n.body>=0){cx=a[n.body];cy=b[n.body];}
    const dx=cx-a[i],dy=cy-b[i],dist2=dx*dx+dy*dy;
    const contains=a[i]>=n.x0&&a[i]<n.x0+n.width&&b[i]>=n.y0&&b[i]<n.y0+n.width;
    if(n.body>=0||(!contains&&n.width*n.width<0.25*dist2)){const softened=dist2+0.0001,scale=n.mass/(softened*Math.sqrt(softened));v.x+=dx*scale;v.y+=dy*scale;}
    else for(const c of n.children)if(c!==null)force(c,i,a,b,v);
}
function kernel(mode,n,v){
    const [a,b,c,d,e,f,g]=v;
    if(mode===0){for(let step=0;step<200;step++){const src=step%2?b:a,dst=step%2?a:b;for(let y=1;y<n-1;y++)for(let x=1;x<n-1;x++){const p=y*n+x;dst[p]=0.25*(src[p-n]+src[p+n]+src[p-1]+src[p+1]);}}}
    else{for(let step=0;step<3;step++){const root=new Node(0,0,1);for(let i=0;i<n;i++)insert(root,i,a,b,e);
        for(let i=0;i<n;i++){const out={x:0,y:0};force(root,i,a,b,out);f[i]=out.x;g[i]=out.y;}
        for(let i=0;i<n;i++){c[i]+=f[i]*0.0001;d[i]+=g[i]*0.0001;a[i]+=c[i]*0.0001;b[i]+=d[i]*0.0001;}
    }}
}
const mode=Number(process.argv[2]),n=Number(process.argv[3]),count=mode?n:n*n;
const input=fs.readFileSync(process.argv[4]);if(input.length!==count*(mode?5:1)*8)throw Error('invalid input');
const v=Array.from({length:7},()=>new Float64Array(count));let off=0;
for(let i=0;i<(mode?5:1);i++)for(let j=0;j<count;j++,off+=8)v[i][j]=input.readDoubleLE(off);
const start=process.hrtime.bigint();kernel(mode,n,v);const elapsed=Number(process.hrtime.bigint()-start);
const output=Buffer.alloc(count*(mode?4:1)*8);off=0;for(let i=0;i<(mode?4:1);i++)for(let j=0;j<count;j++,off+=8)output.writeDoubleLE(v[i][j],off);
fs.writeFileSync(process.argv[5],output);console.log(JSON.stringify({elapsed_ns:elapsed}));
