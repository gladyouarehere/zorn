/* One scalar C kernel, also compiled as C++, with no fused operations. */
#include <math.h>
#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif
static int64_t edge(int64_t ax, int64_t ay, int64_t bx, int64_t by, int64_t x, int64_t y)
{
    return (x - ax) * (by - ay) - (y - ay) * (bx - ax);
}
void numeric_kernel(uint32_t mode, size_t n, double *__restrict a, double *__restrict b,
                    double *__restrict c, uint8_t *__restrict pixels)
{
    if (mode == 0) {
        for (size_t i = 0; i < n; ++i)
            for (size_t k = 0; k < n; ++k) {
                double value = a[i*n+k];
                for (size_t j = 0; j < n; ++j) c[i*n+j] += value * b[k*n+j];
            }
    } else if (mode == 1) {
        size_t j = 0;
        for (size_t i = 1; i < n; ++i) {
            size_t bit = n / 2;
            while (j >= bit) { j -= bit; bit /= 2; }
            j += bit;
            if (i < j) {
                double r = a[i], im = b[i]; a[i] = a[j]; b[i] = b[j]; a[j] = r; b[j] = im;
            }
        }
        size_t stage = 0;
        for (size_t len = 2; len <= n; len *= 2, ++stage) {
            double wr0 = c[stage*2], wi0 = c[stage*2+1];
            size_t half = len / 2;
            for (size_t start = 0; start < n; start += len) {
                double wr = 1.0, wi = 0.0;
                for (size_t k = 0; k < half; ++k) {
                    size_t l = start+k, r = l+half;
                    double tr = wr*a[r] - wi*b[r], ti = wr*b[r] + wi*a[r];
                    double ur = a[l], ui = b[l];
                    a[l] = ur+tr; b[l] = ui+ti; a[r] = ur-tr; b[r] = ui-ti;
                    double next = wr*wr0 - wi*wi0; wi = wr*wi0 + wi*wr0; wr = next;
                }
            }
        }
    } else if (mode == 2) {
        for (size_t y = 0; y < n; ++y) {
            double dy = ((double)(2*y+1) / (double)n - 1.0) + 0.07;
            for (size_t x = 0; x < n; ++x) {
                double dx = ((double)(2*x+1) / (double)n - 1.0) - 0.12;
                double disc = 1.0 - dx*dx - dy*dy;
                size_t p = (y*n+x)*4;
                if (disc > 0.0) {
                    double z = sqrt(disc), light = 0.3*dx - 0.4*dy + 0.8*z;
                    if (light < 0.0) light = 0.0;
                    double shade = 0.2 + 0.8*light;
                    pixels[p] = (uint8_t)(220.0*shade); pixels[p+1] = (uint8_t)(140.0*shade);
                    pixels[p+2] = (uint8_t)(80.0*shade);
                } else { pixels[p] = 12; pixels[p+1] = 18; pixels[p+2] = 30; }
                pixels[p+3] = 255;
            }
        }
    } else {
        for (size_t p = 0; p < n*n; ++p) {
            pixels[p*4] = 12; pixels[p*4+1] = 18; pixels[p*4+2] = 30; pixels[p*4+3] = 255;
        }
        for (size_t t = 0; t < 16; ++t) {
            int64_t ax=(int64_t)((t*113+31)%n), ay=(int64_t)((t*71+17)%n);
            int64_t bx=(int64_t)((t*53+n/2)%n), by=(int64_t)((t*137+n/3)%n);
            int64_t cx=(int64_t)((t*97+n/4)%n), cy=(int64_t)((t*179+n/2)%n);
            int64_t minx=ax, maxx=ax, miny=ay, maxy=ay;
            if (bx<minx) minx=bx;
            if (cx<minx) minx=cx;
            if (bx>maxx) maxx=bx;
            if (cx>maxx) maxx=cx;
            if (by<miny) miny=by;
            if (cy<miny) miny=cy;
            if (by>maxy) maxy=by;
            if (cy>maxy) maxy=cy;
            for (int64_t y=miny; y<=maxy; ++y) for (int64_t x=minx; x<=maxx; ++x) {
                int64_t e0=edge(ax,ay,bx,by,x,y), e1=edge(bx,by,cx,cy,x,y), e2=edge(cx,cy,ax,ay,x,y);
                if ((e0>=0 && e1>=0 && e2>=0) || (e0<=0 && e1<=0 && e2<=0)) {
                    size_t p=((size_t)y*n+(size_t)x)*4;
                    pixels[p]=(uint8_t)((t*47+53)%256); pixels[p+1]=(uint8_t)((t*91+37)%256);
                    pixels[p+2]=(uint8_t)((t*29+131)%256);
                }
            }
        }
    }
}
#ifdef __cplusplus
}
#endif
