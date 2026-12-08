/* Shared scalar C and C++ kernel; contraction is disabled by the runner. */
#include <math.h>
#include <stddef.h>
#include <stdint.h>
#include <stdlib.h>
#ifdef __cplusplus
extern "C" {
#endif
typedef struct { double x0, y0, width, mass, mx, my; int body, child[4]; } Node;
typedef struct { Node *nodes; size_t len, cap; double *x, *y, *m; } Tree;
typedef struct { double x, y; } Vec;
static int node_new(Tree *t, double x, double y, double width) {
    if (t->len == t->cap) {
        size_t cap = t->cap ? t->cap * 2 : 16;
        Node *p = (Node *)realloc(t->nodes, cap * sizeof *p);
        if (!p) abort();
        t->nodes = p; t->cap = cap;
    }
    Node n = {x, y, width, 0, 0, 0, -1, {-1,-1,-1,-1}};
    t->nodes[t->len] = n;
    return (int)t->len++;
}
static int quadrant(Node n, double x, double y) {
    return (x >= n.x0 + n.width*0.5 ? 1 : 0) + (y >= n.y0 + n.width*0.5 ? 2 : 0);
}
static int child(Tree *t, int p, int q) {
    Node n = t->nodes[p];
    if (n.child[q] >= 0) return n.child[q];
    double half = n.width*0.5;
    int h = node_new(t, n.x0+(q%2 ? half : 0), n.y0+(q>=2 ? half : 0), half);
    t->nodes[p].child[q] = h; return h;
}
static void insert(Tree *t, int i) {
    int h=0;
    for (;;) {
        Node n=t->nodes[h];
        t->nodes[h].mass+=t->m[i]; t->nodes[h].mx+=t->m[i]*t->x[i]; t->nodes[h].my+=t->m[i]*t->y[i];
        if (n.body == -1) { t->nodes[h].body=i; return; }
        if (n.body >= 0) {
            int old=n.body; t->nodes[h].body=-2;
            int oh=child(t,h,quadrant(n,t->x[old],t->y[old]));
            t->nodes[oh].body=old; t->nodes[oh].mass=t->m[old];
            t->nodes[oh].mx=t->m[old]*t->x[old]; t->nodes[oh].my=t->m[old]*t->y[old];
        }
        h=child(t,h,quadrant(n,t->x[i],t->y[i]));
    }
}
static void force(Tree *t, int h, int i, Vec *v) {
    Node n=t->nodes[h]; if (n.body==i) return;
    double cx=n.mx/n.mass, cy=n.my/n.mass;
    if (n.body>=0) { cx=t->x[n.body]; cy=t->y[n.body]; }
    double dx=cx-t->x[i], dy=cy-t->y[i], dist2=dx*dx+dy*dy;
    int contains=t->x[i]>=n.x0 && t->x[i]<n.x0+n.width && t->y[i]>=n.y0 && t->y[i]<n.y0+n.width;
    if (n.body>=0 || (!contains && n.width*n.width<0.25*dist2)) {
        double softened=dist2+0.0001, scale=n.mass/(softened*sqrt(softened));
        v->x+=dx*scale; v->y+=dy*scale;
    } else for (int q=0;q<4;q++) if (n.child[q]>=0) force(t,n.child[q],i,v);
}
void physics_kernel(uint32_t mode, size_t n, double *a, double *b, double *c, double *d, double *e, double *f, double *g) {
    if (mode==0) {
        for (size_t step=0;step<200;step++) {
            double *src=step%2 ? b : a, *dst=step%2 ? a : b;
            for (size_t y=1;y<n-1;y++) for (size_t x=1;x<n-1;x++) {
                size_t p=y*n+x; dst[p]=0.25*(src[p-n]+src[p+n]+src[p-1]+src[p+1]);
            }
        }
    } else {
        for (int step=0;step<3;step++) {
            Tree t={NULL,0,0,a,b,e}; (void)node_new(&t,0,0,1);
            for (size_t i=0;i<n;i++) insert(&t,(int)i);
            for (size_t i=0;i<n;i++) { Vec v={0,0}; force(&t,0,(int)i,&v); f[i]=v.x; g[i]=v.y; }
            for (size_t i=0;i<n;i++) {
                c[i]+=f[i]*0.0001; d[i]+=g[i]*0.0001;
                a[i]+=c[i]*0.0001; b[i]+=d[i]*0.0001;
            }
            free(t.nodes);
        }
    }
}
#ifdef __cplusplus
}
#endif
