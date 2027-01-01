/* Logical addresses in the arena survive memory.grow and relocation. Old
   bytes stay readable for views of immutable dict keys. */
typedef struct { uint8_t *p; uint32_t cap; } block;
static uint64_t top;

static void *alloc(uint32_t n) {
    uint64_t start = top ? top : (uint64_t)__builtin_wasm_memory_size(0) << 16;
    top = (start + n + 7) & ~7ULL;
    uint64_t pages = (top + 65535) >> 16;
    size_t have = __builtin_wasm_memory_size(0);
    if (pages > have && __builtin_wasm_memory_grow(0, pages - have) == (size_t)-1) l_exhausted();
    return (void *)(uintptr_t)start;
}
static uint8_t *reserve(block *b, uint64_t need) {
    if (!b->cap || need > b->cap) {
        if (need > 1ULL << 31) l_exhausted();
        uint32_t cap = b->cap ? b->cap : 32;
        while (cap < need) cap *= 2;
        uint8_t *p = alloc(cap);
        if (b->cap) __builtin_memcpy(p, b->p, b->cap);
        b->p = p;
        b->cap = cap;
    }
    return b->p;
}

/* Serialized by wasm.rs. A recursive declaration has one block per level. */
typedef struct { uint64_t start; uint32_t shift, frame; block levels; } area;
static area *areas;
static unsigned count;
void host_areas(area *a, unsigned n, uint64_t *base) {
    areas = a;
    count = n;
    *base = 1ULL << 46;
}
void *host_addr(uint64_t at, uint64_t n) {
    if (at < (1ULL << 46)) return (void *)(uintptr_t)at;
    at -= 1ULL << 46;
    unsigned lo = 0, hi = count;
    while (lo + 1 < hi) {
        unsigned mid = (lo + hi) / 2;
        if (areas[mid].start <= at) lo = mid;
        else hi = mid;
    }
    area *a = areas + lo;
    at -= a->start;
    uint64_t stride = a->frame ? a->frame : 1ULL << a->shift;
    uint64_t level = at / stride, offset = at % stride;
    block *v = (block *)reserve(&a->levels, (level + 1) * sizeof(block));
    return reserve(v + level, a->frame ? stride : offset + n) + offset;
}

/* A field is a view. Keep the logical address if the list grows later. */
uint64_t host_cut(uint64_t base, uint64_t n, uint64_t sep, uint64_t i) {
    const uint8_t *p = host_addr(base, n);
    return base + (l_cut(p, n, (unsigned)sep, i, host_more) - p);
}

/* A recursive call suspends the caller. Reuse its saved registers on
   subsequent visits to the same depth, even in a different call group. */
typedef struct frame {
    struct frame *up, *down;
    unsigned fn, pc;
    block saved;
} frame;
static frame root, *current = &root, *last;
static unsigned pc;
void *host_save(unsigned fn, unsigned next, unsigned bytes) {
    if (!current->down) {
        current->down = alloc(sizeof(frame));
        current->down->up = current;
    }
    current = current->down;
    current->fn = fn;
    current->pc = next;
    pc = 0;
    return reserve(&current->saved, bytes);
}
unsigned host_resume(void) {
    last = current;
    current = last->up;
    pc = last->pc;
    return last->fn;
}
unsigned host_pc(void) { return pc; }
void *host_saved(void) { return last->saved.p; }
