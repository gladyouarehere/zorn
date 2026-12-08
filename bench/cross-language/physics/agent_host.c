/* Fixture setup and output happen outside the guarded, timed cell activation. */
#define main bench_host_original_main
#include "../../harness/bench_host.c"
#undef main
struct run { bench_t bench; uint32_t mode; FILE *input; uint64_t elapsed; zorn_seq_t *v[7]; };
static void *field(bench_t *b, const char *name, uint32_t kind) {
    const zorn_type_desc_t *state=&b->d->types[b->d->state_type];
    if (state->kind != ZORN_K_STRUCT) return NULL;
    for (uint32_t i=0;i<state->count;i++) {
        const zorn_field_desc_t *f=&state->fields[i]; const zorn_type_desc_t *t=&b->d->types[f->type];
        if (!strcmp(f->name,name) && t->kind==kind && (kind!=ZORN_K_SEQ || b->d->types[t->elem].kind==ZORN_K_F64))
            return (unsigned char *)b->state+f->offset;
    }
    return NULL;
}
static void *run_thread(void *arg) {
    struct run *r=arg; bench_t *b=&r->bench; zorn_guard_t *guard=zorn_guard_create(&b->ctx,0);
    if (!guard) { b->error="cannot arm guard"; return NULL; }
    if (!cell_start(b,guard)) goto done;
    uint32_t *mode=field(b,"mode",ZORN_K_U32);
    if (!mode) { b->error="missing mode"; goto done; } *mode=r->mode;
    size_t n=b->input_size, count=r->mode ? n : n*n;
    for (int i=0;i<7;i++) {
        char name[2]={(char)('a'+i),0}; zorn_seq_t *s=field(b,name,ZORN_K_SEQ); r->v[i]=s;
        if (!s || !(s->data=zorn_domain_alloc(b->domain,count*sizeof(double),_Alignof(double)))) { b->error="allocation failed"; goto done; }
        memset(s->data,0,count*sizeof(double)); s->len=(uint32_t)count; s->cap=(uint32_t)count;
        if (i<(r->mode ? 5 : 1) && fread(s->data,sizeof(double),count,r->input)!=count) { b->error="short input"; goto done; }
    }
    if (fgetc(r->input)!=EOF) { b->error="trailing input"; goto done; }
    uint64_t start=now_ns();
    if (!guarded(b,guard,call_step,"physics kernel")) goto done;
    r->elapsed=now_ns()-start;
done:
    zorn_guard_destroy(guard); return NULL;
}
int main(int argc, char **argv) {
    if (argc!=6) return fail("usage","agent_host SO MODE SIZE INPUT OUTPUT");
    char *end; unsigned long mode=strtoul(argv[2],&end,10); if (*end || mode>1) return 2;
    unsigned long n=strtoul(argv[3],&end,10); if (*end || n<2 || n>(mode ? 10000u : 512u)) return 2;
    struct run r={.bench={.has_size=true,.input_size=(uint32_t)n,.invariant=-1},.mode=(uint32_t)mode};
    r.input=fopen(argv[4],"rb"); if (!r.input) return fail("input","cannot open fixture");
    void *dl=dlopen(argv[1],RTLD_NOW|RTLD_LOCAL); if (!dl) return fail("dlopen","cannot load cell");
    const char *why=NULL; if (!load_cell(&r.bench,dl,&why)) return fail("load",why);
    int rc=zorn_host_run_cell_thread(0,run_thread,&r,NULL);
    if (fclose(r.input) || rc || r.bench.error) {
        char detail[sizeof r.bench.detail+128];
        snprintf(detail,sizeof detail,"%s %s",r.bench.error ? r.bench.error : "thread or input error",r.bench.detail);
        return fail("physics",detail);
    }
    FILE *f=fopen(argv[5],"wb"); if (!f) return fail("output","cannot open result");
    for (int i=0;i<(mode ? 4 : 1);i++) if (fwrite(r.v[i]->data,sizeof(double),r.v[i]->len,f)!=r.v[i]->len) return fail("output","cannot write result");
    if (fclose(f)) return fail("output","cannot close result");
    printf("{\"elapsed_ns\":%" PRIu64 "}\n",r.elapsed);
    zorn_resources_destroy(&r.bench.resources); zorn_domain_destroy(r.bench.domain); free(r.bench.imports); dlclose(dl); return 0;
}
