/* Included once for int64_t and once for owned text values. */
#define JOIN0(a,b) a##b
#define JOIN(a,b) JOIN0(a,b)
#define K(name) JOIN(PREFIX,name)

#ifndef SORT_ZIG
static void K(quick)(TYPE *a, size_t lo, size_t hi) {
    if (hi - lo < 2) return;
    TYPE pivot = a[lo + (hi - lo) / 2];
    size_t lt = lo, i = lo, gt = hi;
    while (i < gt) {
        int order = CMP(a[i], pivot);
        if (order < 0) { TYPE tmp = a[lt]; a[lt++] = a[i]; a[i++] = tmp; }
        else if (order > 0) { TYPE tmp = a[--gt]; a[gt] = a[i]; a[i] = tmp; }
        else ++i;
    }
    K(quick)(a, lo, lt); K(quick)(a, gt, hi);
}
static void K(merge_sort)(TYPE **array, TYPE **buffer, size_t n) {
    TYPE *a = *array, *b = *buffer;
    for (size_t width = 1; width < n; width *= 2) {
        for (size_t start = 0; start < n;) {
            size_t mid = start + width < n ? start + width : n;
            size_t end = mid + width < n ? mid + width : n;
            size_t left = start, right = mid, out = start;
            while (left < mid && right < end) b[out++] = CMP(a[left], a[right]) <= 0 ? a[left++] : a[right++];
            while (left < mid) b[out++] = a[left++];
            while (right < end) b[out++] = a[right++];
            start = end;
        }
        TYPE *tmp = a; a = b; b = tmp;
    }
    *array = a; *buffer = b;
}
static void K(sift)(TYPE *a, size_t root, size_t end) {
    while (root * 2 + 1 < end) {
        size_t child = root * 2 + 1;
        if (child + 1 < end && CMP(a[child], a[child + 1]) < 0) ++child;
        if (CMP(a[root], a[child]) >= 0) return;
        TYPE tmp = a[root]; a[root] = a[child]; a[child] = tmp; root = child;
    }
}
static void K(heap_sort)(TYPE *a, size_t n) {
    for (size_t start = n / 2; start > 0;) K(sift)(a, --start, n);
    for (size_t end = n; end > 1;) {
        --end; TYPE tmp = a[0]; a[0] = a[end]; a[end] = tmp; K(sift)(a, 0, end);
    }
}
static void K(radix_sort)(TYPE **array, TYPE **buffer, size_t n) {
    TYPE *a = *array, *b = *buffer;
    for (size_t pass = 0; pass < PASSES; ++pass) {
        size_t count[256] = {0};
        for (size_t i = 0; i < n; ++i) ++count[DIGIT(a[i], pass)];
        size_t pos = 0;
        for (size_t d = 0; d < 256; ++d) { size_t len = count[d]; count[d] = pos; pos += len; }
        for (size_t i = 0; i < n; ++i) { size_t d = DIGIT(a[i], pass); b[count[d]++] = a[i]; }
        TYPE *tmp = a; a = b; b = tmp;
    }
    *array = a; *buffer = b;
}
static void K(searches)(TYPE const *a, size_t n, size_t *answers) {
    for (size_t q = 0; q < n; ++q) {
        TYPE key = q % 2 == 0 ? a[(q * 7919) % n] : SENTINEL;
        size_t lo = 0, hi = n;
        while (lo < hi) {
            size_t mid = lo + (hi - lo) / 2;
            if (CMP(a[mid], key) < 0) lo = mid + 1; else hi = mid;
        }
        answers[q] = lo;
    }
}
#endif
static void K(verify)(TYPE const *a, size_t n, const size_t *answers, uint64_t expected) {
    uint32_t x = 0, sum = 0;
    for (size_t i = 0; i < n; ++i) {
        if (i && CMP(a[i - 1], a[i]) > 0) die("not sorted");
        uint32_t h = HASH(a[i]); x ^= h; sum += h;
        if (answers) {
            size_t answer = answers[i];
            if (i % 2) { if (answer != n) die("missing key found"); }
            else {
                TYPE key = a[(i * 7919) % n];
                if (answer >= n || CMP(a[answer], key) != 0 || (answer && CMP(a[answer - 1], key) >= 0))
                    die("invalid lower bound");
            }
        }
    }
    if (((uint64_t)x << 32 | sum) != expected) die("permutation mismatch");
}
static void K(run)(const char *algorithm, const char *path, unsigned warmup, unsigned samples, uint64_t expected) {
    FILE *f = fopen(path, "r");
    if (!f) die("cannot open input");
    char line[128]; size_t n = 0;
    while (fgets(line, sizeof line, f)) ++n;
    if (!n || ferror(f)) die("cannot read input");
    rewind(f);
    TYPE *source = calloc(n, sizeof *source);
    uint64_t *times = calloc(samples, sizeof *times);
    if (!source || !times) die("allocation failed");
    for (size_t i = 0; i < n; ++i) {
        if (!fgets(line, sizeof line, f)) die("short input");
        source[i] = PARSE(line);
    }
    fclose(f);
    for (unsigned iteration = 0; iteration < warmup + samples; ++iteration) {
        TYPE *a = malloc(n * sizeof *a), *b = calloc(n, sizeof *b);
        size_t *answers = !strcmp(algorithm, "binary_search") ? calloc(n, sizeof *answers) : NULL;
        if (!a || !b || (!strcmp(algorithm, "binary_search") && !answers)) die("allocation failed");
        memcpy(a, source, n * sizeof *a);
        uint64_t start = nsec();
#ifdef SORT_ZIG
        int op = !strcmp(algorithm, "quicksort") ? 0 : !strcmp(algorithm, "mergesort") ? 1 :
                 !strcmp(algorithm, "heapsort") ? 2 : !strcmp(algorithm, "radix") ? 3 :
                 !strcmp(algorithm, "binary_search") ? 4 : -1;
        if (op < 0) die("unknown algorithm");
        ZIG_EXEC(&a, &b, n, (uint32_t)op, answers);
#else
        if (!strcmp(algorithm, "quicksort")) K(quick)(a, 0, n);
        else if (!strcmp(algorithm, "mergesort")) K(merge_sort)(&a, &b, n);
        else if (!strcmp(algorithm, "heapsort")) K(heap_sort)(a, n);
        else if (!strcmp(algorithm, "radix")) K(radix_sort)(&a, &b, n);
        else if (!strcmp(algorithm, "binary_search")) K(searches)(a, n, answers);
        else die("unknown algorithm");
#endif
        uint64_t elapsed = nsec() - start;
        K(verify)(a, n, answers, expected);
        if (iteration >= warmup) times[iteration - warmup] = elapsed;
        free(a); free(b); free(answers);
    }
    printf("{\"checksum\":\"%" PRIu64 "\",\"ns_per_step\":[", expected);
    for (unsigned i = 0; i < samples; ++i) printf("%s%" PRIu64, i ? "," : "", times[i]);
    puts("]}");
    for (size_t i = 0; i < n; ++i) DESTROY(source[i]);
    free(source); free(times);
}
#undef K
#undef JOIN
#undef JOIN0
