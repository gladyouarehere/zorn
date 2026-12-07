// The C launcher owns the arrays; strict float mode forbids contraction.
pub export fn numeric_kernel(mode: u32, n: usize, a: [*]f64, b: [*]f64, c: [*]f64, pixels: [*]u8) void {
    @setFloatMode(.strict);
    if (mode == 0) {
        var i: usize = 0;
        while (i < n) : (i += 1) {
            var k: usize = 0;
            while (k < n) : (k += 1) {
                const value = a[i*n+k];
                var j: usize = 0;
                while (j < n) : (j += 1) c[i*n+j] += value*b[k*n+j];
            }
        }
    } else if (mode == 1) {
        var j: usize = 0;
        var i: usize = 1;
        while (i < n) : (i += 1) {
            var bit = n/2;
            while (j >= bit) { j -= bit; bit /= 2; }
            j += bit;
            if (i < j) { const r=a[i]; const im=b[i]; a[i]=a[j]; b[i]=b[j]; a[j]=r; b[j]=im; }
        }
        var len: usize = 2;
        var stage: usize = 0;
        while (len <= n) : ({len *= 2; stage += 1;}) {
            const wr0=c[stage*2]; const wi0=c[stage*2+1]; const half=len/2;
            var start: usize=0;
            while (start<n) : (start+=len) {
                var wr: f64=1.0; var wi: f64=0.0; var k: usize=0;
                while (k<half) : (k+=1) {
                    const l=start+k; const r=l+half;
                    const tr=wr*a[r]-wi*b[r]; const ti=wr*b[r]+wi*a[r];
                    const ur=a[l]; const ui=b[l];
                    a[l]=ur+tr; b[l]=ui+ti; a[r]=ur-tr; b[r]=ui-ti;
                    const next=wr*wr0-wi*wi0; wi=wr*wi0+wi*wr0; wr=next;
                }
            }
        }
    } else if (mode == 2) {
        const nf: f64=@floatFromInt(n);
        var y: usize=0;
        while (y<n) : (y+=1) {
            const yf: f64=@floatFromInt(2*y+1); const dy=(yf/nf-1.0)+0.07;
            var x: usize=0;
            while (x<n) : (x+=1) {
                const xf: f64=@floatFromInt(2*x+1); const dx=(xf/nf-1.0)-0.12;
                const disc=1.0-dx*dx-dy*dy; const p=(y*n+x)*4;
                if (disc>0.0) {
                    const z=@sqrt(disc); var light=0.3*dx-0.4*dy+0.8*z;
                    if (light<0.0) light=0.0;
                    const shade=0.2+0.8*light;
                    pixels[p]=@intFromFloat(220.0*shade);pixels[p+1]=@intFromFloat(140.0*shade);pixels[p+2]=@intFromFloat(80.0*shade);
                } else {pixels[p]=12;pixels[p+1]=18;pixels[p+2]=30;}
                pixels[p+3]=255;
            }
        }
    } else {
        var p: usize=0;
        while (p<n*n) : (p+=1) {pixels[p*4]=12;pixels[p*4+1]=18;pixels[p*4+2]=30;pixels[p*4+3]=255;}
        var t: usize=0;
        while (t<16) : (t+=1) {
            const ax: i64=@intCast((t*113+31)%n); const ay: i64=@intCast((t*71+17)%n);
            const bx: i64=@intCast((t*53+n/2)%n); const by: i64=@intCast((t*137+n/3)%n);
            const cx: i64=@intCast((t*97+n/4)%n); const cy: i64=@intCast((t*179+n/2)%n);
            var y=@min(ay,by,cy);
            while (y<=@max(ay,by,cy)) : (y+=1) {
                var x=@min(ax,bx,cx);
                while (x<=@max(ax,bx,cx)) : (x+=1) {
                    const e0=(x-ax)*(by-ay)-(y-ay)*(bx-ax);
                    const e1=(x-bx)*(cy-by)-(y-by)*(cx-bx);
                    const e2=(x-cx)*(ay-cy)-(y-cy)*(ax-cx);
                    if ((e0>=0 and e1>=0 and e2>=0) or (e0<=0 and e1<=0 and e2<=0)) {
                        const ux:usize=@intCast(x); const uy:usize=@intCast(y); const idx=(uy*n+ux)*4;
                        pixels[idx]=@intCast((t*47+53)%256);pixels[idx+1]=@intCast((t*91+37)%256);pixels[idx+2]=@intCast((t*29+131)%256);
                    }
                }
            }
        }
    }
}
