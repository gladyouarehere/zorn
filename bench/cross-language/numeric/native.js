'use strict';
const fs = require('fs');
function run(mode, n, a, b, c, pixels) {
  if (mode === 0) {
    for (let i=0; i<n; i++) for (let k=0; k<n; k++) {
      const value=a[i*n+k];
      for (let j=0; j<n; j++) c[i*n+j] += value*b[k*n+j];
    }
  } else if (mode === 1) {
    let j=0;
    for (let i=1; i<n; i++) {
      let bit=n/2;
      while (j>=bit) { j-=bit; bit/=2; }
      j+=bit;
      if (i<j) { let r=a[i], im=b[i]; a[i]=a[j]; b[i]=b[j]; a[j]=r; b[j]=im; }
    }
    let stage=0;
    for (let len=2; len<=n; len*=2, stage++) {
      const wr0=c[stage*2], wi0=c[stage*2+1], half=len/2;
      for (let start=0; start<n; start+=len) {
        let wr=1.0, wi=0.0;
        for (let k=0; k<half; k++) {
          const l=start+k, r=l+half, tr=wr*a[r]-wi*b[r], ti=wr*b[r]+wi*a[r], ur=a[l], ui=b[l];
          a[l]=ur+tr; b[l]=ui+ti; a[r]=ur-tr; b[r]=ui-ti;
          const next=wr*wr0-wi*wi0; wi=wr*wi0+wi*wr0; wr=next;
        }
      }
    }
  } else if (mode === 2) {
    for (let y=0; y<n; y++) {
      const dy=((2*y+1)/n-1.0)+0.07;
      for (let x=0; x<n; x++) {
        const dx=((2*x+1)/n-1.0)-0.12, disc=1.0-dx*dx-dy*dy, p=(y*n+x)*4;
        if (disc>0.0) {
          const z=Math.sqrt(disc); let light=0.3*dx-0.4*dy+0.8*z;
          if (light<0.0) light=0.0;
          const shade=0.2+0.8*light;
          pixels[p]=Math.trunc(220.0*shade); pixels[p+1]=Math.trunc(140.0*shade); pixels[p+2]=Math.trunc(80.0*shade);
        } else { pixels[p]=12; pixels[p+1]=18; pixels[p+2]=30; }
        pixels[p+3]=255;
      }
    }
  } else {
    for (let p=0; p<n*n; p++) { pixels[p*4]=12; pixels[p*4+1]=18; pixels[p*4+2]=30; pixels[p*4+3]=255; }
    for (let t=0; t<16; t++) {
      const ax=(t*113+31)%n, ay=(t*71+17)%n, bx=(t*53+Math.floor(n/2))%n, by=(t*137+Math.floor(n/3))%n;
      const cx=(t*97+Math.floor(n/4))%n, cy=(t*179+Math.floor(n/2))%n;
      for (let y=Math.min(ay,by,cy); y<=Math.max(ay,by,cy); y++) for (let x=Math.min(ax,bx,cx); x<=Math.max(ax,bx,cx); x++) {
        const e0=(x-ax)*(by-ay)-(y-ay)*(bx-ax), e1=(x-bx)*(cy-by)-(y-by)*(cx-bx), e2=(x-cx)*(ay-cy)-(y-cy)*(ax-cx);
        if ((e0>=0 && e1>=0 && e2>=0) || (e0<=0 && e1<=0 && e2<=0)) {
          const p=(y*n+x)*4; pixels[p]=(t*47+53)%256; pixels[p+1]=(t*91+37)%256; pixels[p+2]=(t*29+131)%256;
        }
      }
    }
  }
}
const mode=Number(process.argv[2]), n=Number(process.argv[3]), input=fs.readFileSync(process.argv[4]);
const count=mode===0?n*n:mode===1?n:0, nc=mode===0?count:mode===1?32:0;
if (input.length !== (2*count+(mode===1?32:0))*8) throw new Error('invalid input');
const a=new Float64Array(count), b=new Float64Array(count), c=new Float64Array(nc), pixels=new Uint8Array(mode>=2?n*n*4:0);
let offset=0;
for (let i=0; i<count; i++,offset+=8) a[i]=input.readDoubleLE(offset);
for (let i=0; i<count; i++,offset+=8) b[i]=input.readDoubleLE(offset);
if (mode===1) for (let i=0; i<32; i++,offset+=8) c[i]=input.readDoubleLE(offset);
const start=process.hrtime.bigint(); run(mode,n,a,b,c,pixels); const elapsed=process.hrtime.bigint()-start;
const output=mode===0?Buffer.from(c.buffer):mode===1?Buffer.concat([Buffer.from(a.buffer),Buffer.from(b.buffer)]):Buffer.from(pixels);
fs.writeFileSync(process.argv[5],output);
process.stdout.write(JSON.stringify({elapsed_ns:Number(elapsed)})+'\n');
