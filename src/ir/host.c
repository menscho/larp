/* Services for the built-in code generator. tools/host.py compiles this file
   to host.obj, which is part of the compiler, so running a program needs no C
   toolchain. Up to four integer arguments, Windows x64 calling convention.
   Further results are left in host_more. */
#define L_BUFFER
#define L_FLOAT_PRINT
#define L_MAX_OUTPUT UINT64_MAX
#include "../runtime.c"
#include "../count.c"
#include "../decimal.c"
#include "../items.c"
#include "../sort.c"
#include "../parse.c"
#include "../float.c"
#include "../args.c"
#include "../text.c"
#include "../hex.c"
#include "../dict.c"
#include "../cut.c"

/* Memory that grows. Its address space is reserved at the start, and the first
   access to a page commits it. Growth in order commits a megabyte at a time. */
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

static __declspec(noreturn) void l_exhausted(void) { l_write(2, "R_MEMORY\n", 9); l_exit(101); }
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

uint64_t host_more[2];
/* A program inside the compiler's process gets its own command line. */
const uint16_t *host_command;

void host_start(uint64_t limit, uint64_t args) {
    l_remaining = limit;
    if (args) l_split_args(host_command ? host_command : GetCommandLineW());
}

void host_write(uint64_t fd, const uint8_t *p, uint64_t n) { l_write((int)fd, p, n); }
void host_put_u(uint64_t fd, uint64_t v, uint64_t last) { l_print_u((int)fd, v, last != 0); }
void host_put_i(uint64_t fd, int64_t v, uint64_t last) { l_print_i((int)fd, v, last != 0); }
void host_put_b(uint64_t fd, uint64_t v, uint64_t last) { l_print_b((int)fd, v != 0, last != 0); }
void host_put_s(uint64_t fd, const uint8_t *p, uint64_t n, uint64_t last) { l_print_s((int)fd, p, n, last != 0); }
void host_put_f64(uint64_t fd, uint64_t v, uint64_t last) { l_print_bits((int)fd, v, 0, last != 0); }
void host_put_f32(uint64_t fd, uint64_t v, uint64_t last) { l_print_bits((int)fd, (uint32_t)v, 1, last != 0); }
void host_put_fixed(uint64_t fd, uint64_t v, uint64_t digits, uint64_t last) {
    l_print_fixed((int)fd, l_from_bits64(v), (unsigned)digits, last != 0);
}
void host_hex(const uint8_t *p, uint64_t n) { l_print_hex(p, n); }
void host_flush(void) { l_flush(); }
uint64_t host_read(uint8_t *p, uint64_t n) { return l_read(p, n); }

static inline __attribute__((always_inline))
uint64_t digits(l_digits *s, uint8_t *p, uint64_t cap, unsigned bits, _Bool is_signed) {
    if (!s->buf) { s->buf = p; s->cap = cap; }
    const int status = l_scan(s, host_more, bits, is_signed);
    return status < 0 ? 2 : (uint64_t)status;
}
uint64_t host_digits(l_digits *s, uint8_t *p, uint64_t cap) { return digits(s, p, cap, 0, 0); }
uint64_t host_digits_u(l_digits *s, uint8_t *p, uint64_t cap, uint64_t bits) { return digits(s, p, cap, (unsigned)bits, 0); }
uint64_t host_digits_i(l_digits *s, uint8_t *p, uint64_t cap, uint64_t bits) { return digits(s, p, cap, (unsigned)bits, 1); }

static uint64_t item(l_items *s, int status) {
    host_more[0] = (uint64_t)s->item;
    host_more[1] = s->size;
    return (uint64_t)status;
}
uint64_t host_line(l_items *s, uint8_t *p, uint64_t cap, uint64_t limit) {
    if (!s->buf) { s->buf = p; s->cap = cap; s->limit = limit; }
    return item(s, l_next_line(s));
}
uint64_t host_word(l_items *s, uint8_t *p, uint64_t cap, uint64_t limit) {
    if (!s->buf) { s->buf = p; s->cap = cap; s->limit = limit; }
    return item(s, l_next_word(s));
}
uint64_t host_parse_u(const uint8_t *p, uint64_t n, uint64_t bits) { return (uint64_t)l_parse_int(p, n, (unsigned)bits, 0, host_more); }
uint64_t host_parse_i(const uint8_t *p, uint64_t n, uint64_t bits) { return (uint64_t)l_parse_int(p, n, (unsigned)bits, 1, host_more); }
uint64_t host_parse_f(const uint8_t *p, uint64_t n, uint64_t bits) { return (uint64_t)l_parse_float(p, n, bits == 32, host_more); }
void host_sort(void *p, uint64_t n, uint64_t bits, uint64_t kind) { l_sort(p, n, (unsigned)bits, (unsigned)kind); }

uint64_t host_arg_count(void) { return l_arg_count(); }
uint64_t host_arg(uint64_t i) { return (uint64_t)l_arg(i, host_more); }

uint64_t host_count8(const uint8_t *p, uint64_t n, uint64_t key) { return l_count_u8(p, n, (uint8_t)key); }
uint64_t host_find8(const uint8_t *p, uint64_t n, uint64_t key) { return l_find_u8(p, n, (uint8_t)key); }
uint64_t host_sum8(const uint8_t *p, uint64_t n) { return l_sum_u8(p, n); }
void host_zero(uint8_t *p, uint64_t n) { l_zero(p, n); }
void host_copy(const uint8_t *from, uint64_t n, uint8_t *to) { (void)l_copy(from, n, to, n); }
uint64_t host_equal(const uint8_t *a, uint64_t n, const uint8_t *b, uint64_t m) { return l_equal(a, n, b, m); }
void host_dict(uint64_t *d, uint64_t keys, uint64_t bytes, uint64_t mask) {
    for (uint64_t i = 0; i <= mask / 2; ++i) d[L_INDEX + i] = 0;
    l_dict(d, keys, bytes, mask);
}
uint64_t host_slot(uint64_t *d, const uint8_t *key, uint64_t n, uint64_t add) { return l_slot(d, key, n, add != 0); }
uint64_t host_cut(const uint8_t *p, uint64_t n, uint64_t sep, uint64_t i) {
    return (uint64_t)l_cut(p, n, (unsigned)sep, i, host_more);
}
uint64_t host_key(uint64_t *d, uint64_t i) { return (uint64_t)l_key_at(d, i, host_more); }

/* A dict that grows has the same header, but fixed places for its parts. See
   ir.rs for the sizes. The index doubles before it is more than half full. */
#define G_MARK (1ULL << 63)
#define G_KEYS (1ULL << 26)
#define G_ROOM (1ULL << 30)
#define G_ENDS(d) ((l_u32 *)((uint8_t *)(d) + (1 << 30)))
static const uint8_t *g_key(const uint64_t *d, uint64_t i, uint64_t *n) {
    const l_u32 *ends = G_ENDS(d);
    const uint64_t from = i ? ends[i - 1] : 0;
    *n = ends[i] - from;
    return (const uint8_t *)(ends + G_KEYS) + from;
}
static void g_enter(uint64_t *d, uint64_t h, uint64_t at) {
    l_u32 *index = (l_u32 *)(d + L_INDEX);
    const uint64_t mask = d[L_MASK];
    uint64_t i = h & mask;
    while (index[i]) i = (i + 1) & mask;
    index[i] = ((uint32_t)(h >> 32) & ~(uint32_t)mask) | (uint32_t)(at + 1);
}
static __attribute__((noinline)) void g_grow(uint64_t *d) {
    const uint64_t mask = d[L_MASK] = 2 * d[L_MASK] + 1;
    l_zero(d + L_INDEX, 4 * (mask + 1));
    for (uint64_t i = 0; i < d[L_LEN]; ++i) {
        uint64_t n;
        const uint8_t *key = g_key(d, i, &n);
        g_enter(d, l_hash(key, n), i);
    }
}
static uint64_t g_slot(uint64_t *d, const uint8_t *key, uint64_t n, _Bool add) {
    const uint64_t h = l_hash(key, n), mask = d[L_MASK], len = d[L_LEN];
    const uint32_t tag = (uint32_t)(h >> 32) & ~(uint32_t)mask;
    const l_u32 *index = (const l_u32 *)(d + L_INDEX);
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
    uint8_t *to = (uint8_t *)(ends + G_KEYS) + used;
    for (uint64_t k = 0; k < n; ++k) to[k] = key[k];
    ends[len] = (uint32_t)(used + n);
    d[L_LEN] = len + 1;
    if (2 * len >= mask) g_grow(d);
    else g_enter(d, h, len);
    return len;
}
void host_table(uint64_t *d) {
    l_zero(d + L_INDEX, 64);
    l_dict(d, G_MARK, 0, 15);
}
uint64_t host_slot_any(uint64_t *d, const uint8_t *key, uint64_t n, uint64_t add) {
    return d[L_CAP] == G_MARK ? g_slot(d, key, n, add != 0) : l_slot(d, key, n, add != 0);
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
uint64_t host_show_f32(uint8_t *to, uint64_t v) { return l_show(to, v, 1); }
uint64_t host_show_fixed(uint8_t *to, uint64_t v, uint64_t digits) {
    return l_fixed(to, l_from_bits64(v), (unsigned)digits);
}
uint64_t host_utf8(const uint8_t *p, uint64_t n) { return l_utf8(p, n); }

__declspec(noreturn) void host_trap(const uint8_t *text, uint64_t n) { l_write(2, text, n); l_exit(101); }
__declspec(noreturn) void host_exit(uint64_t status) { l_flush(); l_exit((unsigned)status); }

/* Pure workers can parse and split literals concurrently. Keep their second
   result on the caller's stack instead of sharing host_more. */
uint64_t host_worker_parse(const uint8_t *p, uint64_t n, unsigned bits, unsigned kind, uint64_t *more) {
    if (kind == 2) return l_parse_float(p,n,bits == 32,more);
    return l_parse_int(p,n,bits,kind == 1,more);
}
uint64_t host_worker_cut(const uint8_t *p, uint64_t n, unsigned sep, uint64_t i, uint64_t *more) {
    return (uint64_t)l_cut(p,n,sep,i,more);
}
