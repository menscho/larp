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
uint64_t host_show(uint8_t *p, uint64_t v, uint64_t digits) {
    return digits > 18 ? l_show(p, v, 0) : l_fixed(p, l_from_bits64(v), (unsigned)digits);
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
uint64_t host_utf8(const uint8_t *p, uint64_t n) { return l_utf8(p, n); }

__declspec(noreturn) void host_trap(const uint8_t *text, uint64_t n) { l_write(2, text, n); l_exit(101); }
__declspec(noreturn) void host_exit(uint64_t status) { l_flush(); l_exit((unsigned)status); }
