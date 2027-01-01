/* Runtime bundled into each translation unit. Unused operations disappear at -O3. */
#include <stdint.h>
#include <stddef.h>

#if defined(L_LINUX) || defined(L_ARM) || defined(L_MAC_X64)
#if defined(L_ARM) || defined(L_MAC_X64)
int64_t l_syscall(int, int, const void *, uint64_t);
_Noreturn void l_exit(unsigned);
#else
uintptr_t *linux_stack;
/* The kernel supplies a 16-byte aligned stack. Block SIGPIPE so a closed
   pipe returns EPIPE to l_raw. Reserve the Win64 home space before call. */
__attribute__((naked)) void linux_start(void) {
    __asm__("movq %rsp, linux_stack(%rip)\n"
            "pushq $4096\n"
            "movl $14, %eax\n"  /* rt_sigprocmask(SIG_BLOCK, &mask, NULL, 8) */
            "xorl %edi, %edi\n"
            "movq %rsp, %rsi\n"
            "xorl %edx, %edx\n"
            "movl $8, %r10d\n"
            "syscall\n"
            "subq $40, %rsp\n"
            "callq start\n");
}
static int64_t l_syscall(int64_t nr, int fd, const void *buf, uint64_t len) {
    int64_t n;
    do {
        __asm__ volatile("syscall" : "=a"(n) : "a"(nr), "D"(fd), "S"(buf), "d"(len)
                         : "rcx", "r11", "memory", "cc");
    } while (n == -4); /* EINTR */
    return n;
}
_Noreturn static void l_exit(unsigned status) {
    l_syscall(231, (int)status, 0, 0);
    __builtin_unreachable();
}
#endif
static void l_raw(int fd, const void *buf, uint64_t len) {
    const uint8_t *p = buf;
    while (len) {
        int64_t n = l_syscall(1, fd, p, len);
        if (n <= 0) l_exit(fd == 2 ? 101 : 102);
        p += n;
        len -= (uint64_t)n;
    }
}
#elif defined(L_WASI)
#define WASI(name) __attribute__((import_module("wasi_snapshot_preview1"), import_name(#name)))
typedef struct { const void *buf; size_t len; } l_iovec;
WASI(fd_read) int l_fd_read(int, const l_iovec *, int, size_t *);
WASI(fd_write) int l_fd_write(int, const l_iovec *, int, size_t *);
WASI(proc_exit) _Noreturn void l_exit(unsigned);
WASI(args_sizes_get) int l_sizes(size_t *, size_t *);
WASI(args_get) int l_args(char **, char *);

static void l_raw(int fd, const void *buf, uint64_t len) {
    const uint8_t *p = buf;
    while (len) {
        l_iovec v = {p, (size_t)len};
        size_t n;
        int e = l_fd_write(fd, &v, 1, &n);
        if (e == 27) continue; /* INTR */
        if (e || !n || n > len) l_exit(fd == 2 ? 101 : 102);
        p += n;
        len -= n;
    }
}
#elif defined(_WIN32)
#ifdef LARP_WINDOWS_LINK
/* Keep the debug directory and unwind records, but share the file and
   page alignment of the existing read-only section. */
#pragma comment(linker, "/merge:.buildid=.rdata")
#pragma comment(linker, "/merge:.pdata=.rdata")
#endif
#define OS __declspec(dllimport)
#ifdef L_WINSDK
#define WIN32_LEAN_AND_MEAN
#define UNICODE
#define _WIN32_WINNT 0x0A00
#include <windows.h>
typedef DWORD l_dword;
#else
typedef unsigned l_dword;
OS void * __stdcall GetStdHandle(unsigned);
OS int __stdcall ReadFile(void *, void *, unsigned, unsigned *, void *);
OS int __stdcall WriteFile(void *, const void *, unsigned, unsigned *, void *);
OS unsigned __stdcall GetLastError(void);
OS __declspec(noreturn) void __stdcall ExitProcess(unsigned);
#endif
#define l_exit ExitProcess
#if defined(L_WINSDK) || defined(L_RECORDS)
/* Freestanding Win64 may lower large aggregate initialization to libcalls. */
void *memset(void *dst,int c,size_t n){
    uint8_t *p=dst;
    for(size_t i=0;i<n;++i)p[i]=(uint8_t)c;
    return dst;
}
void *memcpy(void *restrict dst,const void *restrict src,size_t n){
    uint8_t *d=dst;const uint8_t *s=src;
    for(size_t i=0;i<n;++i)d[i]=s[i];
    return dst;
}
#endif

static void l_raw(int fd, const void *buf, uint64_t len) {
    const uint8_t *p = buf;
    void *h = GetStdHandle((unsigned)(fd == 1 ? -11 : -12));
    while (len) {
        l_dword n;
        unsigned chunk = (unsigned)(len > 65536 ? 65536 : len);
        if (!WriteFile(h, p, chunk, &n, 0) || n == 0) l_exit(fd == 2 ? 101 : 102);
        p += n;
        len -= n;
    }
}
#else
#include <unistd.h>
#include <errno.h>
#define l_exit _exit
static void l_raw(int fd, const void *buf, uint64_t len) {
    const uint8_t *p = buf;
    while (len) {
        ssize_t n = write(fd, p, len);
        if (n < 0 && errno == EINTR) continue;
        if (n <= 0) l_exit(102);
        p += n;
        len -= (uint64_t)n;
    }
}
#endif


#ifdef L_BUFFER
static uint8_t l_out[8192];
static unsigned l_used;
static int l_redirected;
#if defined(_WIN32) && !defined(L_WINSDK)
OS int __stdcall GetConsoleMode(void *,unsigned *);
#endif
static void l_flush(void) {
    if (l_used) {l_raw(1,l_out,l_used); l_used=0;}
}
#else
#define l_flush() ((void)0)
#endif
#ifdef L_MAX_OUTPUT
/* Bias the count so the unlimited runtime starts in zero-filled storage. */
static uint64_t l_spent=UINT64_MAX-L_MAX_OUTPUT;
#endif
/* Write one piece of a longer line. Only l_write shows it on a console. */
static void l_put(int fd, const void *buf, uint64_t len) {
    if (fd!=1) {l_flush(); l_raw(fd,buf,len); return;}
#ifdef L_MAX_OUTPUT
    if (len>~l_spent) {
        l_flush(); l_raw(2,"R_OUTPUT\n",9); l_exit(101);
    }
    l_spent+=len;
#endif
#ifdef L_BUFFER
    if (!l_redirected) {
#if defined(L_LINUX) || defined(L_WASI) || defined(L_ARM) || defined(L_MAC_X64)
        l_redirected=1;
#elif defined(_WIN32)
        l_dword mode;
        l_redirected=GetConsoleMode(GetStdHandle((unsigned)-11),&mode) ? -1 : 1;
#else
        l_redirected=isatty(1) ? -1 : 1;
#endif
    }
    if (len>sizeof(l_out)-l_used) l_flush();
    if (len<sizeof(l_out)) {
        const uint8_t *p=buf;
        for (unsigned i=0;i<len;i++) l_out[l_used+i]=p[i];
        l_used+=(unsigned)len;
        return;
    }
#endif
    l_raw(1,buf,len);
}
static void l_write(int fd, const void *buf, uint64_t len) {
    l_put(fd,buf,len);
#ifdef L_BUFFER
    if (l_redirected<0) l_flush();
#endif
}
#ifdef L_HOST_IO
#include "ir/io.h"
#endif
#define L_TRAP(msg) do { l_write(2, msg "\n", sizeof(msg)); l_exit(101); } while (0)

static uint64_t l_read(uint8_t *buf, uint64_t len) {
    l_flush();
#if defined(L_LINUX) || defined(L_ARM) || defined(L_MAC_X64)
    int64_t n = l_syscall(0, 0, buf, len);
    if (n >= 0) return (uint64_t)n;
#elif defined(L_WASI)
    l_iovec v = {buf, (size_t)len};
    size_t n;
    int e;
    do { e = l_fd_read(0, &v, 1, &n); } while (e == 27);
    if (!e && n <= len) return n;
#elif defined(_WIN32)
    l_dword n;
    if (ReadFile(GetStdHandle((unsigned)-10), buf, (unsigned)len, &n, 0)) {
        if (n <= len) return n;
    } else if (GetLastError() == 109) return 0; /* end of a pipe */
#else
    ssize_t n;
    do { n = read(0, buf, len); } while (n < 0 && errno == EINTR);
    if (n >= 0 && (uint64_t)n <= len) return (uint64_t)n;
#endif
    L_TRAP("R_READ");
}

static void l_zero(void *buf, size_t n) {
    uint8_t *p = buf;
    for (size_t i = 0; i < n; i++) p[i] = 0;
}

static void l_wipe(volatile uint8_t *buf, uint64_t n) {
    while (n--) *buf++ = 0;
}

/* A NaN operand yields the other operand, and -0 orders below +0, so the
   result never depends on argument order. */
#define L_MINMAX(T, B) \
static inline T l_min##B(T x, T y) { \
    return x < y ? x : y < x ? y : x != x ? y : y != y ? x : __builtin_signbit(x) ? x : y; \
} \
static inline T l_max##B(T x, T y) { \
    return x > y ? x : y > x ? y : x != x ? y : y != y ? x : __builtin_signbit(x) ? y : x; \
}
L_MINMAX(double, 64)
L_MINMAX(float, 32)
static inline _Bool l_narrows(double x) {
    const double size = __builtin_fabs(x);
    return !(size > 0x1.fffffep127) || size == __builtin_inf();
}

static inline _Bool l_bit_get(const uint8_t *p, uint64_t bit) {
    return (p[bit >> 3] >> (bit & 7)) & 1;
}

static inline void l_bit_put(uint8_t *p, uint64_t bit, _Bool value) {
    uint8_t mask = (uint8_t)(1U << (bit & 7));
    if (value) p[bit >> 3] |= mask;
    else p[bit >> 3] &= (uint8_t)~mask;
}

/* Process a prefix of a strided bit fill and return the exact next bit.
   The source loop handles the tail and any potentially wrapping strides. */
static inline uint64_t l_fill_words(uint8_t *p, uint64_t first, uint64_t end,
                                    uint64_t step, _Bool value) {
#if defined(__BYTE_ORDER__) && __BYTE_ORDER__ == __ORDER_LITTLE_ENDIAN__ && !defined(LARP_SMALL)
    if (!step || step > 0x7fffffff || end - first < 512) return first;
    if (step > 32) {
        /* Eight strides advance by a whole number of bytes, so each
           lane has a fixed bit position and touches a distinct byte. */
        const uint64_t stride = 8 * step;
        while (end - first >= stride) {
#ifdef __clang__
#pragma clang loop unroll(full)
#endif
            for (unsigned k = 0; k < 8; ++k)
                l_bit_put(p, first + k * step, value);
            first += stride;
        }
        return first;
    }
    uint64_t base = (first + 63) & ~63ULL;
    for (; first < base; first += step) l_bit_put(p, first, value);

    uint64_t mask = 0;
    for (uint64_t k = first - base; k < 64; k += step) mask |= 1ULL << k;
    /* A periodic mask advances by 64 mod step. The two shifted copies
       overlap only at identical bits, including when step divides 64. */
    unsigned phase = (unsigned)(64 % step);
    for (; end - base >= 64; base += 64) {
        uint64_t word;
        __builtin_memcpy(&word, p + (base >> 3), 8);
        word = value ? word | mask : word & ~mask;
        __builtin_memcpy(p + (base >> 3), &word, 8);
        mask = (mask >> phase) | (mask << (step - phase));
    }
    return base + (unsigned)__builtin_ctzll(mask);
#else
    return first;
#endif
}

/* A loop body may change any following bit, so reload after every match. */
static inline uint64_t l_skip_bits(const uint8_t *p, uint64_t first, uint64_t end,
                                   _Bool skip) {
#if defined(__BYTE_ORDER__) && __BYTE_ORDER__ == __ORDER_LITTLE_ENDIAN__ && !defined(LARP_SMALL)
    uint64_t base = first & ~7ULL;
    while (end - base >= 64) {
        uint64_t word;
        __builtin_memcpy(&word, p + (base >> 3), 8);
        uint64_t keep = (skip ? ~word : word) & (UINT64_MAX << (first - base));
        if (keep) return base + (unsigned)__builtin_ctzll(keep);
        first = base += 64;
    }
#endif
    while (first < end && l_bit_get(p, first) == skip) ++first;
    return first;
}

static uint64_t l_count_bits(const uint8_t *p, uint64_t first, uint64_t len) {
    uint64_t ones = 0;
    /* Peel both ends so bits outside the requested slice never contribute. */
    while (len && (first & 7)) {
        ones += l_bit_get(p, first++);
        --len;
    }
    const uint8_t *src = p + (first >> 3);
    while (len >= 64) {
        uint64_t word;
        __builtin_memcpy(&word, src, sizeof word);
        ones += (unsigned)__builtin_popcountll(word);
        src += 8;
        len -= 64;
    }
    while (len >= 8) {
        ones += (unsigned)__builtin_popcount(*src++);
        len -= 8;
    }
    if (len) ones += (unsigned)__builtin_popcount(*src & ((1U << len) - 1U));
    return ones;
}

/* One printed item. The last one ends the line. */
static inline void l_piece(int fd, const void *p, uint64_t n, _Bool last) {
    if (last) l_write(fd, p, n);
    else l_put(fd, p, n);
}
static void l_decimal(int fd, uint64_t u, _Bool negative, _Bool last) {
    char text[22];
    char *end = text + sizeof text;
    char *p = end;
    if (last) *--p = '\n';
    do {
        *--p = (char)('0' + u % 10);
        u /= 10;
    } while (u);
    if (negative) *--p = '-';
    l_piece(fd, p, (uint64_t)(end - p), last);
}
static void l_print_i(int fd, int64_t i, _Bool last) {
    l_decimal(fd, i < 0 ? 0ULL - (uint64_t)i : (uint64_t)i, i < 0, last);
}
static void l_print_u(int fd, uint64_t u, _Bool last) { l_decimal(fd, u, 0, last); }
static void l_print_b(int fd, _Bool b, _Bool last) {
    l_piece(fd, b ? "true\n" : "false\n", (b ? 4 : 5) + last, last);
}
static void l_print_s(int fd, const void *p, uint64_t n, _Bool last) {
    l_put(fd, p, n);
    if (last) l_write(fd, "\n", 1);
}
