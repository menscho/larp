/* Memory that grows. Its address space is reserved at the start, and the first
   access to a page commits it. Growth in order commits a megabyte at a time. */
static void l_exhausted(void) { l_write(2, "R_MEMORY\n", 9); l_exit(101); }
#ifdef L_WASI
#include "wasi.c"
#elif defined(L_LINUX) || defined(L_MAC_X64) || defined(L_ARM)
#ifdef L_LINUX
/* The system maps untouched pages when they are first used. */
static void *l_map(uint64_t bytes) {
    register int64_t r10 __asm__("r10") = 0x4022, r8 __asm__("r8") = -1, r9 __asm__("r9") = 0;
    int64_t at;
    __asm__ volatile("syscall" : "=a"(at) : "a"(9), "D"(0), "S"(bytes), "d"(3), "r"(r10), "r"(r8), "r"(r9)
                     : "rcx", "r11", "memory", "cc");
    if (at < 0) l_exhausted();
    return (void *)at;
}
#else
void *unix_map(uint64_t);
static void *l_map(uint64_t bytes) {
    void *p = unix_map(bytes);
    if ((int64_t)p < 0) l_exhausted();
    return p;
}
#endif
void host_arena(void **to, uint64_t bytes) { *to = l_map(bytes); }
/* The stack of a deep recursion, as the address where it starts. */
uint64_t host_stack(uint64_t pages) { return (uint64_t)l_map(pages << 12) + (pages << 12) - 64; }
#else
typedef struct {
    unsigned code, flags;
    void *next, *at;
    unsigned count;
    uint64_t info[2];
} l_record;
typedef struct { uint8_t *base, *allocation; uint64_t protect, size; unsigned state, now, kind; } l_pages;
OS void *__stdcall VirtualAlloc(void *, uint64_t, unsigned, unsigned);
OS uint64_t __stdcall VirtualQuery(const void *, l_pages *, uint64_t);
OS void *__stdcall AddVectoredExceptionHandler(unsigned, long (__stdcall *)(l_record **));
static uint8_t *l_arena;
static uint64_t l_reserved;

static long __stdcall l_commit(l_record **what) {
    const uint64_t at = (*what)->info[1] - (uint64_t)l_arena;
    if ((*what)->code != 0xc0000005 || at >= l_reserved) return 0;
    const uint64_t page = at & ~4095ULL;
    l_pages before;
    const _Bool more = page && VirtualQuery(l_arena + page - 1, &before, sizeof before) && before.state == 0x1000;
    uint64_t n = more ? 1 << 20 : 1 << 14;
    if (n > l_reserved - page) n = l_reserved - page;
    if (!VirtualAlloc(l_arena + page, n, 0x1000, 4)) l_exhausted();
    return -1;
}
void host_arena(uint8_t **to, uint64_t bytes) {
    l_reserved = bytes;
    *to = l_arena = VirtualAlloc(0, bytes, 0x2000, 4);
    if (!l_arena || !AddVectoredExceptionHandler(1, l_commit)) l_exhausted();
}
#endif

/* A dict that grows has the same header, but fixed places for its parts. See
   ir.rs for the sizes. The index doubles before it is more than half full. */
#define G_MARK (1ULL << 63)
#define G_KEYS (1ULL << 26)
#define G_ROOM (1ULL << 30)
#ifdef L_WASI
/* The small header stays in place. Its three arrays grow independently. */
#define G_PART(d, i, bytes) reserve((block *)(uintptr_t)(d)[L_ROOM] + (i), (bytes))
#define G_INDEX(d) ((l_u32 *)G_PART(d, 0, 4 * (1 + (d)[L_MASK])))
#define G_ENDS(d) ((l_u32 *)G_PART(d, 1, 4 * (1 + (d)[L_LEN])))
#define G_BYTES(d, ends, n) G_PART(d, 2, n)
#else
#define G_INDEX(d) ((l_u32 *)((d) + L_INDEX))
#define G_ENDS(d) ((l_u32 *)((uint8_t *)(d) + (1 << 30)))
#define G_BYTES(d, ends, n) ((uint8_t *)((ends) + G_KEYS))
#endif
static const uint8_t *g_key(const uint64_t *d, uint64_t i, uint64_t *n) {
    const l_u32 *ends = G_ENDS(d);
    const uint64_t from = i ? ends[i - 1] : 0;
    *n = ends[i] - from;
    return G_BYTES(d, ends, ends[i]) + from;
}
static void g_enter(uint64_t *d, uint64_t h, uint64_t at) {
    l_u32 *index = G_INDEX(d);
    const uint64_t mask = d[L_MASK];
    uint64_t i = h & mask;
    while (index[i]) i = (i + 1) & mask;
    index[i] = ((uint32_t)(h >> 32) & ~(uint32_t)mask) | (uint32_t)(at + 1);
}
static __attribute__((noinline)) void g_grow(uint64_t *d) {
    const uint64_t mask = d[L_MASK] = 2 * d[L_MASK] + 1;
    l_zero(G_INDEX(d), 4 * (mask + 1));
    for (uint64_t i = 0; i < d[L_LEN]; ++i) {
        uint64_t n;
        const uint8_t *key = g_key(d, i, &n);
        g_enter(d, l_hash(key, n), i);
    }
}
static uint64_t g_slot(uint64_t *d, const uint8_t *key, uint64_t n, _Bool add) {
    const uint64_t h = l_hash(key, n), mask = d[L_MASK], len = d[L_LEN];
    const uint32_t tag = (uint32_t)(h >> 32) & ~(uint32_t)mask;
    const l_u32 *index = G_INDEX(d);
    for (uint64_t i = h & mask; index[i]; i = (i + 1) & mask) {
        if ((index[i] ^ tag) & ~(uint32_t)mask) continue;
        const uint64_t at = (index[i] & (uint32_t)mask) - 1;
        uint64_t size;
        const uint8_t *old = g_key(d, at, &size);
        if (size == n && l_same(old, key, n)) return at;
    }
    if (!add) return len;
    l_u32 *ends = G_ENDS(d);
    const uint64_t used = len ? ends[len - 1] : 0;
    if (len == G_KEYS || n > G_ROOM - used) return ~0ULL;
    uint8_t *to = G_BYTES(d, ends, used + n) + used;
    for (uint64_t k = 0; k < n; ++k) to[k] = key[k];
    ends[len] = (uint32_t)(used + n);
    d[L_LEN] = len + 1;
    if (2 * len >= mask) g_grow(d);
    else g_enter(d, h, len);
    return len;
}
void host_table(uint64_t *d) {
#ifdef L_WASI
    if (!d[L_ROOM]) d[L_ROOM] = (uintptr_t)alloc(3 * sizeof(block));
    l_dict(d, G_MARK, d[L_ROOM], 15);
    l_zero(G_INDEX(d), 64);
#else
    l_zero(d + L_INDEX, 64);
    l_dict(d, G_MARK, 0, 15);
#endif
}
uint64_t host_slot_any(uint64_t *d, const uint8_t *key, uint64_t n, uint64_t add) {
    return d[L_CAP] == G_MARK ? g_slot(d, key, n, add != 0) : host_slot(d, key, n, add);
}
uint64_t host_key_any(uint64_t *d, uint64_t i) {
    return (uint64_t)(d[L_CAP] == G_MARK ? g_key(d, i, host_more) : l_key_at(d, i, host_more));
}

/* Numbers as text in memory. */
static uint64_t show(uint8_t *to, uint64_t u, _Bool minus) {
    uint8_t text[24];
    uint64_t n = 0, k = 0;
    do text[n++] = (uint8_t)('0' + u % 10); while (u /= 10);
    if (minus) to[k++] = '-';
    while (n) to[k++] = text[--n];
    return k;
}
uint64_t host_show_u(uint8_t *to, uint64_t v) { return show(to, v, 0); }
uint64_t host_show_i(uint8_t *to, int64_t v) { return show(to, v < 0 ? 0 - (uint64_t)v : (uint64_t)v, v < 0); }
uint64_t host_show_b(uint8_t *to, uint64_t v) {
    const char *text = v ? "true" : "false";
    for (uint64_t i = 0; i < 5 - v; ++i) to[i] = (uint8_t)text[i];
    return 5 - v;
}
uint64_t host_show_f64(uint8_t *to, uint64_t v) { return l_show(to, v, 0); }
uint64_t host_show_f32(uint8_t *to, uint64_t v) { return l_show(to, (uint32_t)v, 1); }
uint64_t host_show_fixed(uint8_t *to, uint64_t v, uint64_t digits) {
    return l_fixed(to, l_from_bits64(v), (unsigned)digits);
}
