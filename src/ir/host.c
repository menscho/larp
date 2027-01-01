/* Services for the built-in code generator. tools/host.py compiles this file
   into the embedded runtimes. Up to four integer or pointer arguments.
   Further results are left in host_more. */
#define L_BUFFER
#define L_FLOAT_PRINT
#define L_JSON
#define L_MAX_OUTPUT UINT64_MAX
#ifdef _WIN32
#define L_HOST_IO
#pragma clang attribute push(__attribute__((minsize)), apply_to=function)
#endif
#include "../runtime.c"
#include "../parse.c"
#include "../float.c"
#include "../args.c"
#include "../text.c"
#include "../hex.c"

uint64_t host_more[2];
/* A program inside the compiler's process gets its own command line. */
const uint16_t *host_command;

void host_start(uint64_t limit, uint64_t args) {
    l_spent = ~limit;
#ifdef L_LINUX
    l_argc = (int)*linux_stack;
    l_argv = (char **)(linux_stack + 1);
#elif defined(L_WASI)
    if (args) {
        size_t count, bytes;
        if (l_sizes(&count, &bytes)) l_exit(101);
        uint64_t size = (uint64_t)count * sizeof(char *) + bytes;
        size_t page = __builtin_wasm_memory_grow(0, (size + 65535) >> 16);
        if (page == (size_t)-1) l_exit(101);
        l_argc = (int)count;
        l_argv = (char **)(page << 16);
        if (l_args(l_argv, (char *)(l_argv + count))) l_exit(101);
    }
#else
    if (args) l_split_args(host_command ? host_command : GetCommandLineW());
#endif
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

_Noreturn void host_trap(const uint8_t *text, uint64_t n) { l_write(2, text, n); l_exit(101); }
_Noreturn void host_exit(uint64_t status) { l_flush(); l_exit((unsigned)status); }

uint64_t host_json_valid(const uint8_t *p, uint64_t n) {
    return l_parse_json(p,n,0,0,0,0) != UINT64_MAX;
}
uint64_t host_json_get(const uint8_t *p, uint64_t n, const uint8_t *key, uint64_t size,
                      uint8_t *out, uint64_t cap) {
    return l_parse_json(p,n,key,size,out,cap);
}
uint64_t host_json_quote(const uint8_t *p, uint64_t n, uint8_t *out, uint64_t cap) {
    return l_quote(p,n,out,cap);
}
uint64_t host_json_unquote(const uint8_t *p, uint64_t n, uint8_t *out, uint64_t cap) {
    return l_unquote(p,n,out,cap);
}

#ifdef _WIN32
#pragma clang attribute pop
#endif
#include "../count.c"
#include "../decimal.c"
#include "../items.c"
#include "../sort.c"
#include "../dict.c"
#include "../cut.c"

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
void host_sort_u16(void *p, uint64_t n) { l_sort(p, n, 16, 0); }
void host_sort_u32(void *p, uint64_t n) { l_sort(p, n, 32, 0); }
void host_sort_u64(void *p, uint64_t n) { l_sort(p, n, 64, 0); }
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

/* Pure workers can parse and split literals concurrently. Keep their second
   result on the caller's stack instead of sharing host_more. */
uint64_t host_worker_parse(const uint8_t *p, uint64_t n, unsigned bits, unsigned kind, uint64_t *more) {
    if (kind == 2) return l_parse_float(p,n,bits == 32,more);
    return l_parse_int(p,n,bits,kind == 1,more);
}
uint64_t host_worker_cut(const uint8_t *p, uint64_t n, unsigned sep, uint64_t i, uint64_t *more) {
    return (uint64_t)l_cut(p,n,sep,i,more);
}
