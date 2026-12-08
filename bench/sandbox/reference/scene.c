#include "scene.h"

#include <stdbool.h>
#include <stdlib.h>

#define PI 3.1415926535897932384626433832795
#define TAU 6.283185307179586476925286766559

typedef struct { float x, y, z; } Vec;
typedef struct { Vec position, rotation, scale; } Transform;
typedef struct { Vec color; float emissive; } Material;
typedef enum { TERRAIN, BOX, CYLINDER, SPHERE } Mesh;
typedef enum { MAT_TERRAIN, MAT_HOUSE, MAT_TRUNK, MAT_LEAVES, MAT_CAR, MAT_PERSON, MAT_SUN } MaterialId;
typedef struct { Material terrain, house, trunk, leaves, car, person, sun; } Materials;
typedef struct { Transform transform; Mesh mesh; MaterialId material; bool has_override; Material override; float speed, phase, radius; Vec center; } Entity;
typedef struct { Vec position; float yaw, pitch; } Camera;
typedef struct { Vec position, normal; } Vertex;
typedef struct { Vec pos; float light; } Corner;
typedef struct { double x, y, q, light_q; } Pixel;
typedef struct { double x, y, constant; bool inclusive; } Edge;
typedef struct {
    Transform transform; Camera camera; Vec sun; Material material;
    float sx, cx, sy, cy, sz, cz, yaw_s, yaw_c, pitch_s, pitch_c;
} Draw;
struct sandbox_scene {
    size_t width, height, count;
    unsigned char *rgba;
    float *depth;
    uint32_t *ids;
    float projection[16];
    Entity entities[9];
    Materials materials;
    float time_of_day;
    uint64_t frame;
};

static Vec vec(float x, float y, float z) { return (Vec){x, y, z}; }
static Vec add(Vec a, Vec b) { return vec(a.x+b.x,a.y+b.y,a.z+b.z); }
static Vec sub(Vec a, Vec b) { return vec(a.x-b.x,a.y-b.y,a.z-b.z); }
static Vec scale(Vec a, float s) { return vec(a.x*s,a.y*s,a.z*s); }
static float dot(Vec a, Vec b) { return a.x*b.x+a.y*b.y+a.z*b.z; }
static Vec cross(Vec a, Vec b) { return vec(a.y*b.z-a.z*b.y,a.z*b.x-a.x*b.z,a.x*b.y-a.y*b.x); }
static double root(double x) {
    if (x != x || x == 0.0) return x;
    if (x < 0.0) return (x-x)/(x-x);
    if (x > 1e300) return x;
    double a=x, s=1.0;
    while (a>=4.0) { a*=0.25; s*=2.0; }
    while (a<1.0) { a*=4.0; s*=0.5; }
    double r=(a+1.0)*0.5;
    for (unsigned i=0;i<6;i++) r=(r+a/r)*0.5;
    return r*s;
}
static Vec normalize(Vec a) {
    double x=a.x,y=a.y,z=a.z,n=root(x*x+y*y+z*z);
    if (n==0.0) return vec(0,0,0);
    return vec((float)(x/n),(float)(y/n),(float)(z/n));
}
static bool finite_float(float x) { return x==x && x<=3.4028234663852886e38f && x>=-3.4028234663852886e38f; }
static double large_angle(double x) {
    double m=x<0.0?-x:x;
    int exponent=0;
    while (m>=2.0) { m*=0.5; exponent++; }
    uint64_t significand=(uint64_t)(m*8388608.0);
    const uint32_t inverse[6]={0x4f10e410u,0x36d8a566u,0x7d4d3770u,0x7f09d5f4u,0x9391054au,0x28be60dbu};
    uint32_t product[7]={0}; uint64_t carry=0;
    for (size_t i=0;i<6;i++) {
        uint64_t word=(uint64_t)inverse[i]*significand+carry;
        product[i]=(uint32_t)word; carry=word>>32;
    }
    product[6]=(uint32_t)carry;
    uint32_t binary_point=(uint32_t)(215-exponent);
    double fraction=0.0,weight=0.5;
    for (uint32_t i=1;i<55;i++) {
        uint32_t bit=binary_point-i,word=product[bit/32u];
        if (((word>>(bit%32u))&1u)!=0) fraction+=weight;
        weight*=0.5;
    }
    double result=fraction*TAU;
    if (result>PI) result-=TAU;
    return x<0.0?-result:result;
}
static double reduce(double x) {
    double magnitude=x<0.0?-x:x;
    if (magnitude>=1000.0) return large_angle(x);
    double v=magnitude, period=TAU;
    while (period<=v*0.5) period*=2.0;
    while (period>=TAU) { if (v>=period) v-=period; period*=0.5; }
    if (v>PI) v-=TAU;
    return x<0.0?-v:v;
}
static double sin64(double x) {
    double v=reduce(x);
    if (v>1.5707963267948966192313216916398) v=PI-v;
    if (v< -1.5707963267948966192313216916398) v= -PI-v;
    double z=v*v;
    return v*(1.0+z*(-0.16666666666666666667+z*(0.00833333333333333333+z*(-0.00019841269841269841+z*(0.00000275573192239859+z*(-0.00000002505210838544+z*(0.00000000016059043837+z* -0.00000000000076471637)))))));
}
static float sine(float x) { if (!finite_float(x)) return x-x; return x==0.0f?x:(float)sin64((double)x); }
static float cosine(float x) { if (!finite_float(x)) return x-x; return (float)sin64(reduce((double)x)+1.5707963267948966192313216916398); }
static float clamp(float x) { if (x<0.0f) return 0.0f; if (x>1.0f) return 1.0f; return x; }
static float unit(float x) { if (x>=1.0f) return 1.0f; if (x>0.0f) return x; return 0.0f; }
static uint32_t hash(uint32_t x, uint32_t y) {
    uint32_t h=17u^(x*UINT32_C(0x9e3779b9))^(y*UINT32_C(0x85ebca6b));
    h^=h>>16; h*=UINT32_C(0x7feb352d); h^=h>>15; h*=UINT32_C(0x846ca68b); return h^(h>>16);
}
static float random_value(uint32_t x,uint32_t y) { return (float)(hash(x,y)>>8)*(1.0f/16777216.0f); }
static float lerp(float a,float b,float t) { return a+(b-a)*t; }
typedef struct { uint32_t index; float fraction; } Grid;
static Grid grid_coordinate(float x) {
    if (x>=-16777216.0f && x<=16777216.0f) {
        int64_t n=(int64_t)x;
        if ((double)n>(double)x) n--;
        return (Grid){(uint32_t)n,(float)((double)x-(double)n)};
    }
    double m=x<0.0f?-(double)x:(double)x;
    int exponent=0;
    while (m>=2.0) { m*=0.5; exponent++; }
    uint32_t significand=(uint32_t)(m*8388608.0),index=0;
    int shift=exponent-23;
    if (shift<32) index=significand<<(unsigned)shift;
    if (x<0.0f) index=0u-index;
    return (Grid){index,0.0f};
}
static float noise(float x,float y) {
    if (!finite_float(x)) return x-x;
    if (!finite_float(y)) return y-y;
    Grid gx=grid_coordinate(x),gy=grid_coordinate(y);
    float fx=gx.fraction,fy=gy.fraction;
    float u=fx*fx*(3.0f-2.0f*fx),v=fy*fy*(3.0f-2.0f*fy);
    uint32_t xx=gx.index,yy=gy.index;
    float a=lerp(random_value(xx,yy),random_value(xx+1u,yy),u);
    float b=lerp(random_value(xx,yy+1u),random_value(xx+1u,yy+1u),u);
    return lerp(a,b,v);
}
static Vec world_point(const Draw *d,Vec p) {
    float x=p.x*d->transform.scale.x,y=p.y*d->transform.scale.y,z=p.z*d->transform.scale.z;
    float y1=y*d->cx-z*d->sx,z1=y*d->sx+z*d->cx;
    float x2=x*d->cy+z1*d->sy,z2= -x*d->sy+z1*d->cy;
    return vec(x2*d->cz-y1*d->sz+d->transform.position.x,x2*d->sz+y1*d->cz+d->transform.position.y,z2+d->transform.position.z);
}
static Vec view_point(const Draw *d,Vec p) {
    Vec q=sub(p,d->camera.position);
    float x=d->yaw_c*q.x+d->yaw_s*q.z,z= -d->yaw_s*q.x+d->yaw_c*q.z;
    return vec(x,d->pitch_c*q.y-d->pitch_s*z,d->pitch_s*q.y+d->pitch_c*z);
}
static Corner near_hit(Corner in,Corner out) {
    float t=(-0.25f-in.pos.z)/(out.pos.z-in.pos.z);
    return (Corner){vec(in.pos.x+(out.pos.x-in.pos.x)*t,in.pos.y+(out.pos.y-in.pos.y)*t,-0.25f),in.light+(out.light-in.light)*t};
}
static float nonfinite_marker(float x) { if (finite_float(x)) return 0.0f; return x-x; }
static Vec transform_point(const float *m,Vec p) {
    float invalid=nonfinite_marker(m[12])+nonfinite_marker(m[13])+nonfinite_marker(m[14])+nonfinite_marker(m[15]);
    if (invalid!=invalid) return vec(invalid,invalid,invalid);
    float x=m[0]*p.x+m[1]*p.y+m[2]*p.z+m[3];
    float y=m[4]*p.x+m[5]*p.y+m[6]*p.z+m[7];
    float z=m[8]*p.x+m[9]*p.y+m[10]*p.z+m[11];
    float w=m[12]*p.x+m[13]*p.y+m[14]*p.z+m[15];
    return vec(x/w,y/w,z/w);
}
static Pixel project(const sandbox_scene *f,Corner v) {
    Vec p=transform_point(f->projection,v.pos);
    double q= -1.0/(double)v.pos.z;
    return (Pixel){(1.0+(double)p.x)*(0.5*(double)f->width),(1.0-(double)p.y)*(0.5*(double)f->height),q,q*(double)v.light};
}
static Edge edge(Pixel a,Pixel b) {
    double dy=b.y-a.y,dx=b.x-a.x;
    return (Edge){dy,-dx,b.x*a.y-a.x*b.y,dy>0.0||(dy==0.0&&dx<0.0)};
}
static double min3(double a,double b,double c) { double m=a; if (b<m) m=b; if (c<m) m=c; return m; }
static size_t bound(double x,size_t limit) { if (x>=(double)limit) return limit; if (x>0.0) return (size_t)x; return 0; }
static void fill(sandbox_scene *f,Pixel a,Pixel b,Pixel c,Vec color,uint32_t id) {
    Edge ab=edge(a,b);
    double area=(c.x-a.x)*ab.x+(c.y-a.y)*ab.y;
    if (!(area>0.0)) return;
    size_t x0=bound(min3(a.x,b.x,c.x),f->width),x1=bound(1.0-min3(-a.x,-b.x,-c.x),f->width);
    size_t y0=bound(min3(a.y,b.y,c.y),f->height),y1=bound(1.0-min3(-a.y,-b.y,-c.y),f->height);
    if (x0>=x1||y0>=y1) return;
    Edge ca=edge(c,a),bc=edge(b,c);
    double dq_b=(b.q-a.q)/area,dq_c=(c.q-a.q)/area,dl_b=(b.light_q-a.light_q)/area,dl_c=(c.light_q-a.light_q)/area;
    for (size_t y=y0;y<y1;y++) {
        double sy=(double)y+0.5,r0=bc.y*sy+bc.constant,r1=ca.y*sy+ca.constant,r2=ab.y*sy+ab.constant;
        size_t row=y*f->width;
        for (size_t x=x0;x<x1;x++) {
            double sx=(double)x+0.5,w0=bc.x*sx+r0,w1=ca.x*sx+r1,w2=ab.x*sx+r2;
            if (w0<0.0||(w0==0.0&&!bc.inclusive)||w1<0.0||(w1==0.0&&!ca.inclusive)||w2<0.0||(w2==0.0&&!ab.inclusive)) continue;
            double q=a.q+w1*dq_b+w2*dq_c;
            float z=(float)q; size_t i=row+x;
            if (z>f->depth[i]) {
                double distance=1.0/q;
                float light=(float)((a.light_q+w1*dl_b+w2*dl_c)*distance);
                float shade=unit(light)*unit((32.0f-(float)distance)/28.0f)*255.0f;
                f->depth[i]=z; f->ids[i]=id;
                size_t p=i*4;
                f->rgba[p]=(unsigned char)(color.x*shade); f->rgba[p+1]=(unsigned char)(color.y*shade); f->rgba[p+2]=(unsigned char)(color.z*shade);
            }
        }
    }
}
static float intensity(Vec normal) {
    Vec n=normalize(normal);
    return 0.25f+0.75f*unit(n.z);
}
static void triangle(sandbox_scene *f,Vertex a,Vertex b,Vertex c,Vec color,uint32_t id,bool gouraud) {
    bool ia=a.position.z<=-0.25f,ib=b.position.z<=-0.25f,ic=c.position.z<=-0.25f;
    if (!ia&&!ib&&!ic) return;
    float la=0.0f,lb=0.0f,lc=0.0f;
    if (gouraud) {
        la=intensity(a.normal); lb=intensity(b.normal); lc=intensity(c.normal);
    } else {
        la=intensity(cross(sub(b.position,a.position),sub(c.position,a.position)));
        lb=la; lc=la;
    }
    Corner va={a.position,la},vb={b.position,lb},vc={c.position,lc};
    Vec rgb=vec(unit(color.x),unit(color.y),unit(color.z));
    if (ia&&ib&&ic) { Pixel pa=project(f,va),pb=project(f,vb),pc=project(f,vc); fill(f,pa,pb,pc,rgb,id); return; }
    Corner corners[3]={va,vb,vc},clipped[4]={va,va,va,va},prev=vc;
    size_t n=0; bool prev_in=ic;
    for (size_t i=0;i<3;i++) {
        Corner cur=corners[i]; bool cur_in=cur.pos.z<=-0.25f;
        if (prev_in!=cur_in) clipped[n++]=prev_in?near_hit(prev,cur):near_hit(cur,prev);
        if (cur_in) clipped[n++]=cur;
        prev=cur; prev_in=cur_in;
    }
    Pixel p0=project(f,clipped[0]),p2=project(f,clipped[2]),p1=project(f,clipped[1]);
    fill(f,p0,p1,p2,rgb,id);
    if (n==4) { Pixel p3=project(f,clipped[3]); fill(f,p0,p2,p3,rgb,id); }
}
static void surface(sandbox_scene *f,const Draw *d,Vec a,Vec b,Vec c,uint32_t id) {
    Vec wa=world_point(d,a),wb=world_point(d,b),wc=world_point(d,c);
    Vec normal=normalize(cross(sub(wb,wa),sub(wc,wa)));
    Vec center=scale(add(add(wa,wb),wc),0.33333333f);
    Vec light=normalize(sub(d->sun,center));
    float daylight=clamp(d->sun.y*0.12f+0.15f),diffuse=clamp(dot(normal,light));
    float shade=clamp(0.16f+daylight*(0.18f+0.66f*diffuse)+d->material.emissive);
    Vec color=scale(d->material.color,shade);
    Vec n=vec(0.0f,0.0f,1.0f);
    triangle(f,(Vertex){view_point(d,wa),n},(Vertex){view_point(d,wb),n},(Vertex){view_point(d,wc),n},color,id,true);
}
static void quad(sandbox_scene *f,const Draw *d,Vec a,Vec b,Vec c,Vec e,uint32_t id) { surface(f,d,a,b,c,id); surface(f,d,a,c,e,id); }
static void box(sandbox_scene *f,const Draw *d,uint32_t id) {
    Vec p[]={vec(-.5f,-.5f,-.5f),vec(.5f,-.5f,-.5f),vec(.5f,.5f,-.5f),vec(-.5f,.5f,-.5f),vec(-.5f,-.5f,.5f),vec(.5f,-.5f,.5f),vec(.5f,.5f,.5f),vec(-.5f,.5f,.5f)};
    quad(f,d,p[4],p[5],p[6],p[7],id); quad(f,d,p[1],p[0],p[3],p[2],id);
    quad(f,d,p[5],p[1],p[2],p[6],id); quad(f,d,p[0],p[4],p[7],p[3],id);
    quad(f,d,p[7],p[6],p[2],p[3],id); quad(f,d,p[0],p[1],p[5],p[4],id);
}
static void cylinder(sandbox_scene *f,const Draw *d,uint32_t id) {
    for (uint32_t i=0;i<12;i++) {
        float a=(float)i*0.5235987756f,b=(float)(i+1)*0.5235987756f;
        float x0=0.5f*cosine(a),z0=0.5f*sine(a),x1=0.5f*cosine(b),z1=0.5f*sine(b);
        Vec p0=vec(x0,-.5f,z0),p1=vec(x0,.5f,z0),p2=vec(x1,.5f,z1),p3=vec(x1,-.5f,z1);
        quad(f,d,p0,p1,p2,p3,id); surface(f,d,vec(0,.5f,0),p2,p1,id); surface(f,d,vec(0,-.5f,0),p0,p3,id);
    }
}
static Vec sphere_point(float lat,float lon) { float r=0.5f*cosine(lat); return vec(r*cosine(lon),0.5f*sine(lat),r*sine(lon)); }
static void sphere(sandbox_scene *f,const Draw *d,uint32_t id) {
    for (uint32_t row=0;row<8;row++) {
        float lat0=-1.5707963268f+(float)row*0.3926990817f,lat1=-1.5707963268f+(float)(row+1)*0.3926990817f;
        for (uint32_t col=0;col<12;col++) {
            float lon0=(float)col*0.5235987756f,lon1=(float)(col+1)*0.5235987756f;
            quad(f,d,sphere_point(lat0,lon0),sphere_point(lat1,lon0),sphere_point(lat1,lon1),sphere_point(lat0,lon1),id);
        }
    }
}
static Vec terrain_point(float x,float z) { return vec(x,(noise(x*0.16f,z*0.16f)-0.5f)*0.6f,z); }
static void terrain(sandbox_scene *f,const Draw *d,uint32_t id) {
    for (uint32_t z=0;z<24;z++) for (uint32_t x=0;x<24;x++) {
        float x0=(float)x-12.0f,z0=(float)z-12.0f;
        quad(f,d,terrain_point(x0,z0),terrain_point(x0,z0+1.0f),terrain_point(x0+1.0f,z0+1.0f),terrain_point(x0+1.0f,z0),id);
    }
}
static void draw_entity(sandbox_scene *f,const Entity *e,Camera camera,Vec sun,uint32_t id) {
    Material material=f->materials.terrain;
    if (e->material==MAT_HOUSE) material=f->materials.house;
    else if (e->material==MAT_TRUNK) material=f->materials.trunk;
    else if (e->material==MAT_LEAVES) material=f->materials.leaves;
    else if (e->material==MAT_CAR) material=f->materials.car;
    else if (e->material==MAT_PERSON) material=f->materials.person;
    else if (e->material==MAT_SUN) material=f->materials.sun;
    if (e->has_override) material=e->override;
    Vec r=e->transform.rotation;
    Draw d={e->transform,camera,sun,material,sine(r.x),cosine(r.x),sine(r.y),cosine(r.y),sine(r.z),cosine(r.z),sine(camera.yaw),cosine(camera.yaw),sine(camera.pitch),cosine(camera.pitch)};
    if (e->mesh==TERRAIN) terrain(f,&d,id); else if (e->mesh==BOX) box(f,&d,id); else if (e->mesh==CYLINDER) cylinder(f,&d,id); else sphere(f,&d,id);
}
static Entity entity(Mesh mesh,MaterialId material,Vec position,Vec size) {
    return (Entity){{position,{0,0,0},size},mesh,material,false,{{0,0,0},0},0,0,0,position};
}
static void update_path(Entity *e) {
    e->phase+=e->speed*0.016f;
    if (e->phase>=6.28318530718f) e->phase-=6.28318530718f;
    if (e->phase<0.0f) e->phase+=6.28318530718f;
    e->transform.position.x=e->center.x+e->radius*cosine(e->phase);
    e->transform.position.z=e->center.z+e->radius*sine(e->phase);
    e->transform.rotation.y= -e->phase;
}
static void perspective(float *m,float fov,float aspect,float near,float far) {
    if (!finite_float(aspect)) {
        float invalid=aspect-aspect;
        for (size_t i=0;i<16;i++) m[i]=invalid;
        return;
    }
    float half=fov*0.5f, focal=cosine(half)/sine(half), depth=near-far;
    const float values[16]={focal/aspect,0,0,0,0,focal,0,0,
        0,0,(far+near)/depth,(2.0f*far*near)/depth,0,0,-1,0};
    for (size_t i=0;i<16;i++) m[i]=values[i];
}
sandbox_scene *sandbox_scene_create(size_t width,size_t height) {
    if (!width||!height||width>SIZE_MAX/height) return NULL;
    size_t count=width*height;
    if (count>SIZE_MAX/4 || count>SIZE_MAX/sizeof(float) || count>SIZE_MAX/sizeof(uint32_t)) return NULL;
    sandbox_scene *f=calloc(1,sizeof(*f)); if (!f) return NULL;
    f->width=width; f->height=height; f->count=count;
    f->rgba=calloc(count,4); f->depth=calloc(count,sizeof(*f->depth)); f->ids=calloc(count,sizeof(*f->ids));
    if (!f->rgba||!f->depth||!f->ids) { sandbox_scene_destroy(f); return NULL; }
    for (size_t i=0;i<count;i++) f->rgba[i*4+3]=255;
    perspective(f->projection,1.57079632679f,(float)width/(float)height,0.25f,32.0f);
    f->entities[0]=entity(TERRAIN,MAT_TERRAIN,vec(0,-.7f,0),vec(1,1,1));
    f->entities[1]=entity(BOX,MAT_HOUSE,vec(-3.2f,.8f,-5),vec(2.4f,2.2f,2.4f));
    f->entities[2]=entity(CYLINDER,MAT_TRUNK,vec(-6,.3f,-2),vec(.5f,2.2f,.5f));
    f->entities[3]=entity(SPHERE,MAT_LEAVES,vec(-6,2,-2),vec(2,2,2));
    f->entities[4]=entity(CYLINDER,MAT_TRUNK,vec(5.5f,.3f,-7),vec(.5f,2.2f,.5f));
    f->entities[5]=entity(SPHERE,MAT_LEAVES,vec(5.5f,2,-7),vec(2,2,2));
    f->entities[6]=entity(BOX,MAT_CAR,vec(3.8f,.1f,-3),vec(1.5f,.7f,.9f));
    f->entities[7]=entity(CYLINDER,MAT_PERSON,vec(-.2f,.5f,-2),vec(.5f,1.4f,.5f));
    f->entities[8]=entity(SPHERE,MAT_SUN,vec(0,16,-12),vec(1.8f,1.8f,1.8f));
    f->materials=(Materials){{{.27f,.55f,.23f},0},{{.72f,.47f,.30f},0},
        {{.38f,.20f,.10f},0},{{.15f,.52f,.18f},0},{{.84f,.12f,.09f},0},
        {{.25f,.34f,.82f},0},{{1,.88f,.40f},1}};
    f->entities[6].speed=.45f; f->entities[6].center=vec(1.8f,.1f,-3); f->entities[6].radius=2;
    f->entities[7].speed=.8f; f->entities[7].center=vec(-1,.5f,-2); f->entities[7].radius=.8f;
    f->entities[8].speed=.002f; f->time_of_day=.25f;
    return f;
}
void sandbox_scene_step(sandbox_scene *f) {
    uint64_t k=f->frame%64u;
    Camera camera={vec(-4.0f+(float)k*0.125f,3.0f,10.0f-(float)k*0.125f),-0.25f+(float)k*0.0078125f,-0.15f};
    update_path(&f->entities[6]); update_path(&f->entities[7]);
    f->time_of_day+=f->entities[8].speed*0.016f;
    if (f->time_of_day>=1.0f) f->time_of_day-=1.0f;
    if (f->time_of_day<0.0f) f->time_of_day+=1.0f;
    float angle=(f->time_of_day-0.25f)*6.28318530718f;
    f->entities[8].transform.position=vec(-16.0f*sine(angle),16.0f*cosine(angle),-12.0f);
    for (size_t i=0;i<f->count;i++) if (f->depth[i]!=0.0f) {
        f->depth[i]=0; f->ids[i]=0; f->rgba[i*4]=0; f->rgba[i*4+1]=0; f->rgba[i*4+2]=0;
    }
    Vec sun=f->entities[8].transform.position; float daylight=clamp(sun.y*0.12f+0.15f);
    for (size_t y=0;y<f->height;y++) {
        float t=(float)y/(float)f->height;
        float red=(0.015f+daylight*(0.20f+0.25f*t))*255.0f;
        float green=(0.025f+daylight*(0.35f+0.25f*t))*255.0f;
        float blue=(0.07f+daylight*(0.55f+0.23f*t))*255.0f;
        for (size_t x=0;x<f->width;x++) { size_t p=(y*f->width+x)*4; f->rgba[p]=(unsigned char)red; f->rgba[p+1]=(unsigned char)green; f->rgba[p+2]=(unsigned char)blue; }
    }
    for (size_t i=0;i<9;i++) draw_entity(f,&f->entities[i],camera,sun,(uint32_t)i+1u);
    f->frame++;
}
uint64_t sandbox_scene_checksum(const sandbox_scene *f) {
    uint64_t hash_value=UINT64_C(14695981039346656037);
    for (size_t i=0;i<f->count*4;i++) { hash_value^=f->rgba[i]; hash_value*=UINT64_C(1099511628211); }
    return hash_value;
}
void sandbox_scene_destroy(sandbox_scene *f) { if (f) { free(f->rgba); free(f->depth); free(f->ids); free(f); } }
