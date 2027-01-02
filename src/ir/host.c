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
#ifdef _WIN32
#undef L_TRAP
#define L_TRAP(msg) io_trap((const uint8_t *)msg "\n", sizeof(msg))
#endif
#include "../float.c"
#include "../args.c"
#include "../text.c"
#include "../hex.c"

uint64_t host_more[2];
/* A program inside the compiler's process gets its own command line. */
const uint16_t *host_command;

#ifdef L_MAC_X64
void host_start(uint64_t limit, uint64_t args) { l_spent = ~limit; }
#elif defined(L_ARM)
void host_start(uint64_t argc, char **argv, uint64_t limit) {
    l_spent = ~limit;
    l_argc = (int)argc;
    l_argv = argv;
}
#else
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

#endif
#ifdef L_MAC_X64
#include "unix_io.c"
#endif
void host_write(uint64_t fd, const uint8_t *p, uint64_t n) { l_write((int)fd, p, n); }
void host_put_u(uint64_t fd, uint64_t v, uint64_t last) { l_print_u((int)fd, v, last != 0); }
void host_put_i(uint64_t fd, int64_t v, uint64_t last) { l_print_i((int)fd, v, last != 0); }
void host_put_b(uint64_t fd, uint64_t v, uint64_t last) { l_print_b((int)fd, v != 0, last != 0); }
void host_put_s(uint64_t fd, const uint8_t *p, uint64_t n, uint64_t last) { l_print_s((int)fd, p, n, last != 0); }
void host_put_f64(uint64_t fd, uint64_t v, uint64_t last) { l_print_bits((int)fd, v, 0, last != 0); }
void host_put_f32(uint64_t fd, uint64_t v, uint64_t last) { l_print_bits((int)fd, (uint32_t)v, 1, last != 0); }
__attribute__((minsize)) void host_put_fixed(uint64_t fd, uint64_t v, uint64_t digits, uint64_t last) {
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
#include "../parse.c"
#if defined(__x86_64__) && !defined(L_MAC_X64)
#define L_HOST_AVX2 __attribute__((target("avx2")))
#ifdef L_LINUX
static int has_avx2(void) {
    unsigned a,b,c,d;
    __asm__ volatile ("cpuid" : "=a"(a),"=b"(b),"=c"(c),"=d"(d) : "a"(0),"c"(0));
    if (a < 7) return 0;
    __asm__ volatile ("cpuid" : "=a"(a),"=b"(b),"=c"(c),"=d"(d) : "a"(1),"c"(0));
    /* OSXSAVE, AVX and POPCNT. XCR0 must preserve both XMM and YMM. */
    if ((c & 0x18800000) != 0x18800000) return 0;
    __asm__ volatile ("xgetbv" : "=a"(a),"=d"(d) : "c"(0));
    if ((a & 6) != 6) return 0;
    __asm__ volatile ("cpuid" : "=a"(a),"=b"(b),"=c"(c),"=d"(d) : "a"(7),"c"(0));
    return (b & 32) != 0;
}
#else
OS int __stdcall IsProcessorFeaturePresent(unsigned);
static int has_avx2(void) { return IsProcessorFeaturePresent(40); }
#endif
static int cpu;
void host_baseline(void) { cpu = -1; }
static inline _Bool avx2(void) {
    int mode = __atomic_load_n(&cpu, __ATOMIC_RELAXED);
    if (!mode) {
        mode = has_avx2() ? 1 : -1;
        __atomic_store_n(&cpu,mode,__ATOMIC_RELAXED);
    }
    return mode > 0;
}
typedef char block32 __attribute__((vector_size(32)));
#endif
#include "../count.c"
#include "../decimal.c"
#include "../items.c"
#include "../sort.c"
#include "../dict.c"
#include "../cut.c"

#if defined(__x86_64__) && !defined(L_MAC_X64)
L_HOST_AVX2 static int scan256(l_digits *s, unsigned bits, _Bool sign) {
    return l_scan_mode(s, host_more, bits, sign, 1);
}
#endif
static uint64_t digits(l_digits *s, uint8_t *p, uint64_t cap, unsigned bits, _Bool is_signed) {
    if (!s->buf) { s->buf = p; s->cap = cap; }
#ifndef L_HOST_AVX2
    const int status = l_scan(s, host_more, bits, is_signed);
#else
    const int status = avx2() ? scan256(s, bits, is_signed) :
                                l_scan_mode(s, host_more, bits, is_signed, 0);
#endif
    return status < 0 ? 2 : (uint64_t)status;
}
uint64_t host_digits(l_digits *s, uint8_t *p, uint64_t cap) { return digits(s, p, cap, 0, 0); }
uint64_t host_digits_u(l_digits *s, uint8_t *p, uint64_t cap, uint64_t bits) { return digits(s, p, cap, (unsigned)bits, 0); }
uint64_t host_digits_i(l_digits *s, uint8_t *p, uint64_t cap, uint64_t bits) { return digits(s, p, cap, (unsigned)bits, 1); }

#if defined(__x86_64__) && !defined(L_MAC_X64)
/* Sum a whole unchecked stream. Only a token split across reads needs
   a decimal carry. A separator can terminate an arbitrarily long token. */
L_HOST_AVX2 static uint64_t sum256(uint8_t *p, uint64_t cap, uint64_t total) {
    uint64_t carry = 0;
    for (;;) {
        uint64_t n = l_read(p, cap), first = 0;
        if (!n) {
            host_more[0] = total + carry;
            return 0;
        }
        while (carry && first < n && (unsigned)p[first]-48 < 10)
            carry = carry * 10 + p[first++] - 48;
        if (first == n) continue;
        total += carry;
        carry = 0;
        for (uint64_t i = first; n-i >= 64; i += 64) {
            uint64_t marks = l_separators(p+i);
            while (marks) {
                uint64_t end = i + (unsigned)__builtin_ctzll(marks);
                marks &= marks-1;
                if (!L_SPACE(p[end])) return 2;
                if (first != end) total += l_full_token(p, first, end);
                first = end + 1;
            }
        }
        for (; first < n; ++first) {
            unsigned c = p[first];
            if (c-48 < 10) carry = carry*10 + c-48;
            else if (L_SPACE(c)) { total += carry; carry = 0; }
            else return 2;
        }
    }
}
uint64_t host_sum_digits(l_digits *s, uint8_t *p, uint64_t cap, uint64_t total) {
    if (avx2()) return sum256(p,cap,total);
    uint64_t status;
    while ((status = host_digits(s,p,cap)) == 1) total += host_more[0];
    host_more[0] = total;
    return status;
}

#endif
static uint64_t item(l_items *s, int status) {
    host_more[0] = (uint64_t)s->item;
    host_more[1] = s->size;
    return (uint64_t)status;
}
uint64_t host_line(l_items *s, uint8_t *p, uint64_t cap, uint64_t limit) {
#if defined(__SSE2__) && !defined(LARP_SMALL)
    const uint64_t have = s->len - s->pos;
    if (have >= 16) {
        typedef char bytes16 __attribute__((vector_size(16)));
        const uint8_t *start = s->buf + s->pos;
        bytes16 v;
        __builtin_memcpy(&v, start, 16);
        unsigned marks = (unsigned)__builtin_ia32_pmovmskb128((bytes16)(v == '\n'));
        if (!marks && have >= 32) {
            __builtin_memcpy(&v, start + 16, 16);
            marks = (unsigned)__builtin_ia32_pmovmskb128((bytes16)(v == '\n')) << 16;
        }
        if (marks) {
            const uint64_t n = (unsigned)__builtin_ctz(marks);
            const uint64_t size = n - (n && start[n - 1] == '\r');
            if (size <= s->limit) {
                s->pos += n + 1;
                host_more[0] = (uint64_t)start;
                host_more[1] = size;
                return 1;
            }
        }
    }
#endif
    if (!s->buf) { s->buf = p; s->cap = cap; s->limit = limit; }
    return item(s, l_next_line(s));
}
static __attribute__((noinline)) uint64_t next_word(l_items *s, uint8_t *p, uint64_t cap, uint64_t limit) {
    if (!s->buf) { s->buf = p; s->cap = cap; s->limit = limit; }
    int status = l_next_word(s);
    if (status == 1 && s->pos < s->len) ++s->pos;
    return item(s, status);
}
uint64_t host_word(l_items *s, uint8_t *p, uint64_t cap, uint64_t limit) {
#ifdef __SSE2__
    /* Keep short, already buffered words out of the refill path. */
    if (s->len - s->pos >= 16) {
        const uint8_t *start = s->buf + s->pos;
        const uint64_t n = l_word_end(start, 0, 16);
        if (n && n < 16 && n <= s->limit) {
            s->pos += n + 1;
            host_more[0] = (uint64_t)start;
            host_more[1] = n;
            return 1;
        }
    }
#endif
    return next_word(s, p, cap, limit);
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
#ifndef L_HOST_AVX2
void host_zero(uint8_t *p, uint64_t n) { l_zero(p,n); }
void host_copy(const uint8_t *from, uint64_t n, uint8_t *to) { (void)l_copy(from,n,to,n); }
#else
L_HOST_AVX2 static void zero256(uint8_t *p, uint64_t n) { l_zero(p, n); }
L_HOST_AVX2 static void copy256(const uint8_t *p, uint64_t n, uint8_t *to) { (void)l_copy(p, n, to, n); }
void host_zero(uint8_t *p, uint64_t n) {
    if (n >= 128 && avx2()) zero256(p, n);
    else l_zero(p, n);
}
void host_copy(const uint8_t *from, uint64_t n, uint8_t *to) {
    if (n >= 128 && avx2()) copy256(from, n, to);
    else (void)l_copy(from, n, to, n);
}
#endif
uint64_t host_equal(const uint8_t *a, uint64_t n, const uint8_t *b, uint64_t m) { return l_equal(a, n, b, m); }
#if defined(__x86_64__) && !defined(L_MAC_X64)
static inline __attribute__((always_inline))
uint64_t popcounts(const uint64_t *a, const uint64_t *b, uint64_t n) {
    uint64_t total = 0;
    for (uint64_t i = 0; i < n; ++i)
        total += (unsigned)__builtin_popcountll(a[i] ^ (b ? b[i] : 0));
    return total;
}
L_HOST_AVX2 static uint64_t popcounts256(const uint64_t *a, const uint64_t *b, uint64_t n) {
    return popcounts(a,b,n);
}
uint64_t host_popcounts(const uint64_t *a, const uint64_t *b, uint64_t n, uint64_t lag) {
    return avx2() ? popcounts256(a+lag,b,n-lag) : popcounts(a+lag,b,n-lag);
}

/* One view, naturally aligned. Find compares a block before visiting
   the tail. A floating sum starts at the caller's value and stays ordered. */
#define LANES(name, T, Sum) \
uint64_t name(T *p, uint64_t n, uint64_t bits, uint64_t mode) { \
    T key; \
    __builtin_memcpy(&key,&bits,sizeof(key)); \
    uint64_t count = 0, i = 0; \
    switch (mode) { \
    case 0: for (; i < n; ++i) p[i] = key; break; \
    case 1: for (; i < n; ++i) p[i] += key; break; \
    case 2: for (; i < n; ++i) p[i] -= key; break; \
    case 3: for (; i < n; ++i) p[i] *= key; break; \
    case 4: for (; i < n; ++i) count += p[i] == key; break; \
    case 5: \
        for (; i+16/sizeof(T) <= n; i += 16/sizeof(T)) { \
            T v __attribute__((vector_size(16))); \
            __builtin_memcpy(&v,p+i,16); \
            unsigned hits = (unsigned)__builtin_ia32_pmovmskb128((l_bytes)(v == key)); \
            if (hits) return i + (unsigned)__builtin_ctz(hits)/sizeof(T); \
        } \
        while (i < n && p[i] != key) ++i; \
        return i; \
    case 6: { \
        Sum sum; \
        __builtin_memcpy(&sum,&bits,8); \
        for (; i < n; ++i) sum += p[i]; \
        __builtin_memcpy(&count,&sum,8); \
        break; \
    } \
    } \
    return count; \
}
LANES(host_u32, uint32_t, uint64_t)
LANES(host_u64, uint64_t, uint64_t)
LANES(host_f32, float, double)
LANES(host_f64, double, double)
#undef LANES

uint64_t host_compare8(const uint8_t *p, uint64_t n, uint64_t key, uint64_t mode) {
    if (mode == 4) return n - l_count_u8(p,n,(uint8_t)key);
    key += mode & 1;
    if (key == 256) return mode & 2 ? 0 : n;
    typedef unsigned char bytes __attribute__((vector_size(16)));
    l_lanes acc = {0};
    uint64_t i = 0;
    for (; i+16 <= n; i += 16) {
        bytes v = (bytes)l_load(p+i);
        acc += (l_lanes)L_SAD((l_bytes)(v < (uint8_t)key), (l_bytes){0});
    }
    uint64_t count = l_horizontal(acc) / 255;
    for (; i < n; ++i) count += p[i] < key;
    return mode & 2 ? n-count : count;
}

/* The low five index bits repeat every vector. At most 2*31*255
   per pair, so the signed saturating add is exact. */
L_HOST_AVX2 static uint64_t weighted256(const uint8_t *p, uint64_t n, uint64_t mask, uint64_t total) {
    typedef short pairs __attribute__((vector_size(32)));
    typedef int words __attribute__((vector_size(32)));
    const block32 lanes = {0,1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,
                            16,17,18,19,20,21,22,23,24,25,26,27,28,29,30,31};
    while (n >= 32) {
        words sum = {0};
        unsigned groups = n >= 65536 ? 2048 : (unsigned)n/32;
        n -= 32*groups;
        do {
            block32 v;
            __builtin_memcpy(&v,p,32);
            pairs w = __builtin_ia32_pmaddubsw256(v,lanes & (char)mask);
            sum += __builtin_ia32_pmaddwd256(w,(pairs){0}+1);
            p += 32;
        } while (--groups);
        for (unsigned j = 0; j < 8; ++j) total += sum[j];
    }
    for (uint64_t i = 0; i < n; ++i) total += (i & mask)*p[i];
    return total;
}
uint64_t host_weighted(const uint8_t *p, uint64_t n, uint64_t mask, uint64_t total) {
    if (avx2()) return weighted256(p,n,mask,total);
    for (uint64_t i = 0; i < n; ++i) total += (i & mask)*p[i];
    return total;
}

L_HOST_AVX2 static void map256(uint8_t *p, uint64_t n, uint8_t key, _Bool add) {
    typedef unsigned char bytes __attribute__((vector_size(32)));
    for (; n >= 32; n -= 32, p += 32) {
        bytes v = {0};
        if (add) __builtin_memcpy(&v,p,32);
        v += key;
        __builtin_memcpy(p,&v,32);
    }
    for (uint64_t i = 0; i < n; ++i) p[i] = (add ? p[i] : 0) + key;
}
void host_map8(uint8_t *p, uint64_t n, uint64_t key, uint64_t add) {
    if (n >= 32 && avx2()) map256(p,n,(uint8_t)key,add!=0);
    else for (uint64_t i = 0; i < n; ++i) p[i] = (add ? p[i] : 0) + key;
}

static inline void hex_scalar(const uint8_t *src, uint64_t n, uint8_t *dst, uint8_t lo, uint8_t hi) {
    for (uint64_t i = 0; i < n; ++i) {
        const uint8_t b = src[i], h = b >> 4, l = b & 15;
        dst[2 * i] = (uint8_t)(h < 10 ? h + lo : h + hi);
        dst[2 * i + 1] = (uint8_t)(l < 10 ? l + lo : l + hi);
    }
}
/* Encode each byte as two ASCII characters using two affine ranges over 0..15. */
void host_hex_encode(const uint8_t *src, uint64_t n, uint8_t *dst, uint64_t offsets) {
    const uint8_t lo = (uint8_t)offsets, hi = (uint8_t)(offsets >> 8);
#if defined(__SSE2__) && !defined(LARP_SMALL)
    if (n >= 16 && n <= (1ULL << 60) &&
        ((uintptr_t)dst >= (uintptr_t)src + n || (uintptr_t)src >= (uintptr_t)dst + 2 * n)) {
        typedef char bytes16 __attribute__((vector_size(16)));
        typedef short words8 __attribute__((vector_size(16)));
        const bytes16 v0f = (bytes16){0} + 15;
        const bytes16 v9 = (bytes16){0} + 9;
        const bytes16 vlo = (bytes16){0} + (char)lo;
        const bytes16 vdelta = (bytes16){0} + (char)(uint8_t)(hi - lo);
        uint64_t i = 0;
        for (; i + 16 <= n; i += 16) {
            bytes16 b;
            __builtin_memcpy(&b, src + i, 16);
            bytes16 h = (bytes16)__builtin_ia32_psrlwi128((words8)b, 4) & v0f;
            bytes16 l = b & v0f;
            h += vlo + ((h > v9) & vdelta);
            l += vlo + ((l > v9) & vdelta);
            bytes16 p0 = __builtin_shufflevector(h, l, 0, 16, 1, 17, 2, 18, 3, 19, 4, 20, 5, 21, 6, 22, 7, 23);
            bytes16 p1 = __builtin_shufflevector(h, l, 8, 24, 9, 25, 10, 26, 11, 27, 12, 28, 13, 29, 14, 30, 15, 31);
            __builtin_memcpy(dst + 2 * i, &p0, 16);
            __builtin_memcpy(dst + 2 * i + 16, &p1, 16);
        }
        hex_scalar(src + i, n - i, dst + 2 * i, lo, hi);
        return;
    }
#endif
    hex_scalar(src, n, dst, lo, hi);
}

static inline void rev_scalar(const uint8_t *src, uint64_t n, uint8_t *dst) {
    for (uint64_t i = 0; i < n; ++i) dst[i] = src[n - 1 - i];
}
/* Reverse n bytes from src into dst, matching scalar order on overlap. */
void host_reverse8(const uint8_t *src, uint64_t n, uint8_t *dst) {
#if defined(__SSE2__) && !defined(LARP_SMALL)
    if (n >= 16 && n <= (1ULL << 60) &&
        ((uintptr_t)dst >= (uintptr_t)src + n || (uintptr_t)src >= (uintptr_t)dst + n)) {
        typedef unsigned char u8x16 __attribute__((vector_size(16)));
        uint64_t i = 0;
        for (; i + 16 <= n; i += 16) {
            u8x16 v;
            __builtin_memcpy(&v, src + n - 16 - i, 16);
            v = __builtin_shufflevector(v, v, 15,14,13,12,11,10,9,8,7,6,5,4,3,2,1,0);
            __builtin_memcpy(dst + i, &v, 16);
        }
        if (i < n) {
            u8x16 v;
            __builtin_memcpy(&v, src, 16);
            v = __builtin_shufflevector(v, v, 15,14,13,12,11,10,9,8,7,6,5,4,3,2,1,0);
            __builtin_memcpy(dst + n - 16, &v, 16);
        }
        return;
    }
#endif
    rev_scalar(src, n, dst);
}

static inline void box3_scalar(const uint8_t *r0, const uint8_t *r1, const uint8_t *r2,
                               uint8_t *dst, uint64_t n, uint64_t div) {
    for (uint64_t x = 0; x < n; ++x) {
        uint32_t s = (uint32_t)r0[x] + r0[x + 1] + r0[x + 2]
                   + r1[x] + r1[x + 1] + r1[x + 2]
                   + r2[x] + r2[x + 1] + r2[x + 2];
        dst[x] = (uint8_t)(s / (uint32_t)div);
    }
}
#if defined(__SSE2__) && !defined(LARP_SMALL)
static void box3_div9(const uint8_t *__restrict r0, const uint8_t *__restrict r1,
                      const uint8_t *__restrict r2, uint8_t *__restrict dst, uint64_t n) {
    typedef unsigned char u8x16 __attribute__((vector_size(16)));
    typedef unsigned short u16x8 __attribute__((vector_size(16)));
    typedef short i16x8 __attribute__((vector_size(16)));
    const u8x16 zero = {0};
    const i16x8 mult = {7282, 7282, 7282, 7282, 7282, 7282, 7282, 7282};
    uint64_t x = 0;
    for (; x + 8 <= n; x += 8) {
        u8x16 a0 = {0}, a1 = {0}, a2 = {0}, b0 = {0}, b1 = {0}, b2 = {0}, c0 = {0}, c1 = {0}, c2 = {0};
        __builtin_memcpy(&a0, r0 + x, 8); __builtin_memcpy(&a1, r0 + x + 1, 8); __builtin_memcpy(&a2, r0 + x + 2, 8);
        __builtin_memcpy(&b0, r1 + x, 8); __builtin_memcpy(&b1, r1 + x + 1, 8); __builtin_memcpy(&b2, r1 + x + 2, 8);
        __builtin_memcpy(&c0, r2 + x, 8); __builtin_memcpy(&c1, r2 + x + 1, 8); __builtin_memcpy(&c2, r2 + x + 2, 8);
        #define W16(v) ((u16x8)__builtin_shufflevector((v), zero, 0,16, 1,17, 2,18, 3,19, 4,20, 5,21, 6,22, 7,23))
        u16x8 s = (W16(a0) + W16(a1) + W16(a2)) + (W16(b0) + W16(b1) + W16(b2)) + (W16(c0) + W16(c1) + W16(c2));
        #undef W16
        u16x8 q = (u16x8)__builtin_ia32_pmulhuw128((i16x8)s, mult);
        u8x16 p = __builtin_shufflevector((u8x16)q, zero, 0,2,4,6,8,10,12,14, 16,16,16,16,16,16,16,16);
        __builtin_memcpy(dst + x, &p, 8);
    }
    for (; x < n; ++x) {
        uint32_t s = (uint32_t)r0[x] + r0[x + 1] + r0[x + 2]
                   + r1[x] + r1[x + 1] + r1[x + 2]
                   + r2[x] + r2[x + 1] + r2[x + 2];
        dst[x] = (uint8_t)((s * 7282u) >> 16);
    }
}
#ifdef L_HOST_AVX2
L_HOST_AVX2 static void box3_div9_256(const uint8_t *__restrict r0, const uint8_t *__restrict r1,
                                      const uint8_t *__restrict r2, uint8_t *__restrict dst, uint64_t n) {
    typedef unsigned char u8x16 __attribute__((vector_size(16)));
    typedef unsigned short u16x16 __attribute__((vector_size(32)));
    typedef short i16x16 __attribute__((vector_size(32)));
    const i16x16 mult = {7282,7282,7282,7282,7282,7282,7282,7282, 7282,7282,7282,7282,7282,7282,7282,7282};
    #define W32(v) ((u16x16)__builtin_convertvector((v), u16x16))
    #define COL16(off) ({ \
        u8x16 _a, _b, _c; \
        __builtin_memcpy(&_a, r0 + (off), 16); \
        __builtin_memcpy(&_b, r1 + (off), 16); \
        __builtin_memcpy(&_c, r2 + (off), 16); \
        W32(_a) + W32(_b) + W32(_c); \
    })
    uint64_t x = 0;
    if (n >= 30) {
        u16x16 cur = COL16(0);
        for (; x + 30 <= n; x += 16) {
            u16x16 next = COL16(x + 16);
            u16x16 c1 = __builtin_shufflevector(cur, next, 1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16);
            u16x16 c2 = __builtin_shufflevector(cur, next, 2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17);
            u16x16 s = cur + c1 + c2;
            u16x16 q = (u16x16)__builtin_ia32_pmulhuw256((i16x16)s, mult);
            u8x16 p = __builtin_convertvector(q, u8x16);
            __builtin_memcpy(dst + x, &p, 16);
            cur = next;
        }
    }
    #undef COL16
    #undef W32
    box3_div9(r0 + x, r1 + x, r2 + x, dst + x, n - x);
}
#endif
#endif
/* 3x3 box sum divided by div over one output row. src points to (y-1, x-1). */
void host_box3_u8(const uint8_t *src, uint8_t *dst, uint64_t n, uint64_t stride, uint64_t div) {
    if (!n || !div) return;
    const uint8_t *r0 = src, *r1 = src + stride, *r2 = src + 2 * stride;
#if defined(__SSE2__) && !defined(LARP_SMALL)
    if (div == 9 && n >= 16 && n <= (1ULL << 60) && stride <= (1ULL << 58)) {
        const uint64_t span = 2 * stride + n + 2;
        if ((uintptr_t)dst >= (uintptr_t)src + span || (uintptr_t)src >= (uintptr_t)dst + n) {
#ifdef L_HOST_AVX2
            if (n >= 32 && avx2()) { box3_div9_256(r0, r1, r2, dst, n); return; }
#endif
            box3_div9(r0, r1, r2, dst, n);
            return;
        }
    }
#endif
    box3_scalar(r0, r1, r2, dst, n, div);
}

uint64_t host_bit(const uint8_t *p, uint64_t i) { return l_bit_get(p,i); }
void host_put_bit(uint8_t *p, uint64_t i, uint64_t v) { l_bit_put(p,i,v!=0); }
uint64_t host_count_bits(const uint8_t *p, uint64_t n, uint64_t key) {
    uint64_t ones = l_count_bits(p,0,n);
    return key ? ones : n-ones;
}
uint64_t host_mark_bytes(uint8_t *p, uint64_t i, uint64_t end, uint64_t step) {
    do {
        p[i] = 1;
        i += step;
    } while (i < end);
    return i;
}
uint64_t host_mark(uint8_t *p, uint64_t i, uint64_t end, uint64_t step) {
    if (step && step <= 64 && i < end && end-i >= 16384) {
        /* A tile covers a whole number of periods, including at the seam. */
        while ((i & 7) >= step) {
            l_bit_put(p,i,1);
            i += step;
        }
        uint64_t tile[64];
        unsigned words = (unsigned)step * (64 / (unsigned)step);
        l_zero(tile,words*8);
        uint64_t span = 64 * words, base = i & ~7ULL;
        for (uint64_t k = i-base; k < span; k += step)
            tile[k>>6] |= 1ULL << (k & 63);
        while (end-base >= span) {
            for (unsigned k = 0; k < words; ++k) {
                uint64_t v;
                __builtin_memcpy(&v,p+(base>>3)+8*k,8);
                v |= tile[k];
                __builtin_memcpy(p+(base>>3)+8*k,&v,8);
            }
            base += span;
            i += span;
        }
        if (i >= end) return i;
    }
    if (step > 32 && step <= 0x7fffffff && i < end) {
        /* Eight strides preserve every bit position. Compute the eight
           masks once, then advance only the byte address. */
        uint64_t off[8];
        uint8_t mask[8];
#pragma clang loop unroll(full)
        for (unsigned k = 0; k < 8; ++k) {
            off[k] = (i+k*step)>>3;
            mask[k] = (uint8_t)(1U << ((i+k*step)&7));
        }
        uint64_t j = 0;
        for (; end-i >= 8*step; i += 8*step, j += step) {
#pragma clang loop unroll(full)
            for (unsigned k = 0; k < 8; ++k) p[j+off[k]] |= mask[k];
        }
        if (i >= end) return i;
    }
    do {
        l_bit_put(p,i,1);
        i += step;
    } while (i < end);
    return i;
}
/* Leave the last iteration to the existing branch on a miss. */
uint64_t host_next_clear(const uint8_t *p, uint64_t i, uint64_t end, uint64_t cap) {
    if (cap < end) end = cap;
    if (i < end) {
        i = l_skip_bits(p,i,end,1);
        if (i == end) --i;
    }
    host_more[0] = l_bit_get(p,i);
    return i;
}

/* No restrict: overlapping views must retain forward scalar dependencies.
   tools/host.py disables contraction in both versions. */
static inline __attribute__((always_inline))
void axpy(double *dst, const double *src, uint64_t n, uint64_t bits) {
    double scale;
    __builtin_memcpy(&scale,&bits,8);
#pragma clang loop vectorize(enable) interleave_count(4)
    for (uint64_t i = 0; i < n; ++i) dst[i] += scale * src[i];
}
L_HOST_AVX2 static void axpy256(double *dst, const double *src, uint64_t n, uint64_t bits) {
    axpy(dst,src,n,bits);
}
void host_axpy(double *dst, const double *src, uint64_t n, uint64_t bits) {
    if (avx2()) axpy256(dst,src,n,bits);
    else axpy(dst,src,n,bits);
}

#endif
void host_dict(uint64_t *d, uint64_t keys, uint64_t bytes, uint64_t mask) {
    for (uint64_t i = 0; i <= mask / 2; ++i) d[L_INDEX + i] = 0;
    l_dict(d, keys, bytes, mask);
}
uint64_t host_slot(uint64_t *d, const uint8_t *key, uint64_t n, uint64_t add) { return l_slot(d, key, n, add != 0); }
uint64_t host_less(const uint8_t *a, uint64_t n, const uint8_t *b, uint64_t m) {
    for (uint64_t i = 0; i < n && i < m; ++i)
        if (a[i] != b[i]) return a[i] < b[i];
    return n < m;
}
#ifndef L_WASI
uint64_t host_cut(const uint8_t *p, uint64_t n, uint64_t sep, uint64_t i) {
    return (uint64_t)l_cut(p, n, (unsigned)sep, i, host_more);
}
#endif
uint64_t host_key(uint64_t *d, uint64_t i) { return (uint64_t)l_key_at(d, i, host_more); }
#ifndef L_HOST_AVX2
uint64_t host_utf8(const uint8_t *p, uint64_t n) { return l_utf8(p,n); }
#else
L_HOST_AVX2 static uint64_t utf256(const uint8_t *p, uint64_t n) {
    typedef unsigned char bytes __attribute__((vector_size(32)));
    uint64_t count = 0, need = 0;
    /* One byte of lookahead suffices for overlong, surrogate and range
       checks. Shift the lead masks to predict every continuation byte. */
    while (n > 32) {
        bytes v;
        __builtin_memcpy(&v,p,32);
#define MASK(x) ((uint32_t)__builtin_ia32_pmovmskb256((block32)(x)))
        if (need || MASK(v)) {
            bytes next;
            __builtin_memcpy(&next,p+1,32);
            bytes bad = (bytes)((v == 192) | (v == 193) | (v > 244) |
                ((v == 224) & (next < 160)) | ((v == 237) & (next >= 160)) |
                ((v == 240) & (next < 144)) | ((v == 244) & (next >= 144)));
            uint32_t cont = MASK((v & 192) == 128);
            need |= ((uint64_t)MASK(v >= 192) << 1) |
                    ((uint64_t)MASK(v >= 224) << 2) |
                    ((uint64_t)MASK(v >= 240) << 3);
            if (MASK(bad) || (uint32_t)need != cont) return UINT64_MAX;
            need >>= 32;
            count += 32 - (unsigned)__builtin_popcount(cont);
        } else count += 32;
#undef MASK
        p += 32;
        n -= 32;
    }
    while (need) {
        if (!n || (*p & 192) != 128) return UINT64_MAX;
        ++p;
        --n;
        need >>= 1;
    }
    uint64_t rest = l_utf8(p,n);
    return rest == UINT64_MAX ? rest : count + rest;
}
uint64_t host_utf8(const uint8_t *p, uint64_t n) {
    return n >= 32 && avx2() ? utf256(p,n) : l_utf8(p,n);
}

#endif
#include "grow.c"
#ifdef L_LINUX
/* Internal declarations in std/linux supply the syscall number and checked
   pointer arguments. Never retry close, which already consumed the fd. */
int64_t host_linux(int64_t nr, uint64_t a, uint64_t b, uint64_t c) {
    int64_t result;
    do {
        __asm__ volatile ("syscall" : "=a"(result) : "a"(nr), "D"(a), "S"(b), "d"(c)
                          : "rcx", "r11", "memory", "cc");
    } while (result == -4 && nr != 3 && nr != 35);
    return result;
}
static int64_t l_transfer(int nr, int64_t fd, const uint8_t *p, uint64_t n) {
    register int64_t flags __asm__("r10") = 0x4040, addr __asm__("r8") = 0, len __asm__("r9") = 0;
    int64_t result;
    do {
        __asm__ volatile ("syscall" : "=a"(result) : "a"(nr), "D"(fd), "S"(p), "d"(n),
                          "r"(flags), "r"(addr), "r"(len) : "rcx", "r11", "memory", "cc");
    } while (result == -4);
    return result;
}
int64_t host_receive(int64_t fd, uint8_t *p, uint64_t n) { return l_transfer(45, fd, p, n); }
int64_t host_send(int64_t fd, const uint8_t *p, uint64_t n) { return l_transfer(44, fd, p, n); }
#endif
#if defined(_WIN32) || defined(L_LINUX)
/* A list has a page-aligned base. Leave the address range reserved so that
   views, including views made before a pop, keep pointing to the same bytes. */
#ifdef _WIN32
OS int __stdcall VirtualFree(void *, uint64_t, unsigned);
#endif
void host_release(uint8_t *p, uint64_t n) {
    uint64_t pages = n & ~4095ULL;
    if (pages) {
#ifdef _WIN32
        if (!VirtualFree(p, pages, 0x4000)) pages = 0;
#else
        int64_t result;
        __asm__ volatile ("syscall" : "=a"(result) : "a"(28), "D"(p), "S"(pages), "d"(4)
                          : "rcx", "r11", "memory", "cc");
        if (result) pages = 0;
#endif
    }
    l_zero(p + pages, n - pages);
}
#endif
#ifdef _WIN32
/* Threads keep a second result on the stack of the caller instead of sharing
   host_more. */
uint64_t host_worker_parse(const uint8_t *p, uint64_t n, unsigned bits, unsigned kind, uint64_t *more) {
    if (kind == 2) return l_parse_float(p,n,bits == 32,more);
    return l_parse_int(p,n,bits,kind == 1,more);
}
uint64_t host_worker_cut(const uint8_t *p, uint64_t n, unsigned sep, uint64_t i, uint64_t *more) {
    return (uint64_t)l_cut(p,n,sep,i,more);
}
uint64_t host_worker_key(uint64_t *d, uint64_t i, uint64_t a, uint64_t b, uint64_t *more) {
    return (uint64_t)(d[L_CAP] == G_MARK ? g_key(d, i, more) : l_key_at(d, i, more));
}
#endif
