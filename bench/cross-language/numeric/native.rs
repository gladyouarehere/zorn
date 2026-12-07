// The native launcher supplies separate, initialized arrays and owns their lifetime.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn numeric_kernel(mode: u32, n: usize, ap: *mut f64, bp: *mut f64, cp: *mut f64, pp: *mut u8) {
    let count = if mode == 0 { n*n } else if mode == 1 { n } else { 0 };
    let nc = if mode == 0 { count } else if mode == 1 { 32 } else { 0 };
    let np = if mode >= 2 { n*n*4 } else { 0 };
    let (a,b,c,pixels) = unsafe { (std::slice::from_raw_parts_mut(ap,count), std::slice::from_raw_parts_mut(bp,count),
        std::slice::from_raw_parts_mut(cp,nc), std::slice::from_raw_parts_mut(pp,np)) };
    if mode == 0 {
        for i in 0..n { for k in 0..n {
            let value = a[i*n+k];
            for j in 0..n { c[i*n+j] += value*b[k*n+j]; }
        }}
    } else if mode == 1 {
        let mut j=0;
        for i in 1..n {
            let mut bit=n/2;
            while j>=bit { j-=bit; bit/=2; }
            j+=bit;
            if i<j { a.swap(i,j); b.swap(i,j); }
        }
        let mut stage=0; let mut len=2;
        while len<=n {
            let (wr0,wi0,half)=(c[stage*2],c[stage*2+1],len/2);
            for start in (0..n).step_by(len) {
                let (mut wr,mut wi)=(1.0,0.0);
                for k in 0..half {
                    let (l,r)=(start+k,start+k+half);
                    let (tr,ti)=(wr*a[r]-wi*b[r],wr*b[r]+wi*a[r]);
                    let (ur,ui)=(a[l],b[l]);
                    a[l]=ur+tr; b[l]=ui+ti; a[r]=ur-tr; b[r]=ui-ti;
                    let next=wr*wr0-wi*wi0; wi=wr*wi0+wi*wr0; wr=next;
                }
            }
            len*=2; stage+=1;
        }
    } else if mode == 2 {
        for y in 0..n {
            let dy=((2*y+1) as f64/n as f64-1.0)+0.07;
            for x in 0..n {
                let dx=((2*x+1) as f64/n as f64-1.0)-0.12;
                let disc=1.0-dx*dx-dy*dy; let p=(y*n+x)*4;
                if disc>0.0 {
                    let z=disc.sqrt(); let mut light=0.3*dx-0.4*dy+0.8*z;
                    if light<0.0 { light=0.0; }
                    let shade=0.2+0.8*light;
                    pixels[p]=(220.0*shade) as u8; pixels[p+1]=(140.0*shade) as u8; pixels[p+2]=(80.0*shade) as u8;
                } else { pixels[p]=12; pixels[p+1]=18; pixels[p+2]=30; }
                pixels[p+3]=255;
            }
        }
    } else {
        for p in 0..n*n { pixels[p*4]=12; pixels[p*4+1]=18; pixels[p*4+2]=30; pixels[p*4+3]=255; }
        for t in 0..16 {
            let (ax,ay)=(((t*113+31)%n) as i64,((t*71+17)%n) as i64);
            let (bx,by)=(((t*53+n/2)%n) as i64,((t*137+n/3)%n) as i64);
            let (cx,cy)=(((t*97+n/4)%n) as i64,((t*179+n/2)%n) as i64);
            for y in ay.min(by).min(cy)..=ay.max(by).max(cy) {
                for x in ax.min(bx).min(cx)..=ax.max(bx).max(cx) {
                    let e0=(x-ax)*(by-ay)-(y-ay)*(bx-ax);
                    let e1=(x-bx)*(cy-by)-(y-by)*(cx-bx);
                    let e2=(x-cx)*(ay-cy)-(y-cy)*(ax-cx);
                    if (e0>=0 && e1>=0 && e2>=0) || (e0<=0 && e1<=0 && e2<=0) {
                        let p=(y as usize*n+x as usize)*4;
                        pixels[p]=((t*47+53)%256) as u8; pixels[p+1]=((t*91+37)%256) as u8; pixels[p+2]=((t*29+131)%256) as u8;
                    }
                }
            }
        }
    }
}
