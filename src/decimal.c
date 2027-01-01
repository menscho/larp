/* Buffered, zero-allocation unsigned decimal scanner. Each successful call
   finishes one token. The carry is local even if a number crosses many reads. */
#ifdef L_HOST_AVX2
#define L_SCAN_TARGET L_HOST_AVX2
#else
#define L_SCAN_TARGET
#endif
#if (defined(__AVX2__) || defined(L_HOST_AVX2)) && !defined(LARP_SMALL)
#define L_SIMD_SCAN
typedef char l_s16 __attribute__((vector_size(16)));
typedef short l_i16x8 __attribute__((vector_size(16)));
typedef int l_i32x4 __attribute__((vector_size(16)));
#endif
typedef struct {
    uint8_t *buf;
    uint64_t cap, pos, len;
#if defined(L_SIMD_SCAN)
    /* Separators not yet consumed in the block at base, and the next block. */
    uint64_t scan, base, ends;
#endif
} l_digits;

#if defined(__BYTE_ORDER__) && __BYTE_ORDER__ == __ORDER_LITTLE_ENDIAN__ && !defined(LARP_SMALL)
#define L_WORD_SCAN
/* Treat the low nibble of each of eight digits as a decimal lane, then
   reduce adjacent pairs to two-, four- and eight-digit values. */
static inline uint64_t l_decimal8(uint64_t v) {
    v &= 0x0f0f0f0f0f0f0f0fULL;
    v = (v * 10 + (v >> 8)) & 0x00ff00ff00ff00ffULL;
    v = (v * 100 + (v >> 16)) & 0x0000ffff0000ffffULL;
    return (uint32_t)v * 10000ULL + (v >> 32);
}
#endif

#if defined(L_SIMD_SCAN)
/* Mark all separators at once. Defer checking their values until consumption
   so breaking out of a loop cannot report an error in a later token. */
L_SCAN_TARGET static inline uint64_t l_separators(const uint8_t *p) {
#if defined(__AVX512BW__)
    typedef unsigned char block __attribute__((vector_size(64)));
    block v;
    __builtin_memcpy(&v,p,64);
    return __builtin_ia32_ucmpb512_mask(v - 48, (block){0} + 9, 6, ~0ULL);
#else
    typedef unsigned char block __attribute__((vector_size(32)));
    block a,b;
    __builtin_memcpy(&a,p,32);
    __builtin_memcpy(&b,p+32,32);
    unsigned x = (unsigned)__builtin_ia32_pmovmskb256((a - 48) > 9);
    unsigned y = (unsigned)__builtin_ia32_pmovmskb256((b - 48) > 9);
    return x | ((uint64_t)y << 32);
#endif
}

/* end is inside a fully loaded 64-byte block. Any partial group can
   therefore be read from either side without crossing a buffer boundary. */
L_SCAN_TARGET static inline uint64_t l_full_token(const uint8_t *p, uint64_t first, uint64_t end) {
    uint64_t word;
    unsigned n = (unsigned)(end - first);
    if (n <= 16 && end >= 16) {
        /* Load up to the separator without including it. Mask away the
           previous token, then reduce pairs of digits in parallel. Each
           four-digit group fits in a signed 16-bit lane without saturation. */
        const l_s16 rev = {15,14,13,12,11,10,9,8,7,6,5,4,3,2,1,0};
        l_s16 v;
        __builtin_memcpy(&v,p+end-16,16);
        v &= (l_s16)(rev < (char)n) & 15;
        const l_i16x8 pairs = __builtin_ia32_pmaddubsw128(v,(l_s16)((l_i16x8){0}+0x010a));
        const l_i32x4 groups = __builtin_ia32_pmaddwd128(pairs,(l_i16x8)((l_i32x4){0}+0x00010064));
        const l_i16x8 words = __builtin_ia32_packssdw128(groups,groups);
        const l_i32x4 big = __builtin_ia32_pmaddwd128(words,(l_i16x8)((l_i32x4){0}+0x00012710));
        return (uint32_t)big[0] * 100000000ULL + (uint32_t)big[1];
    }
    unsigned head = (n - 1) % 8 + 1;
    if (n <= 8 && end >= 8) {
        __builtin_memcpy(&word, p + end - 8, 8);
        word &= UINT64_MAX << ((8 - head) * 8);
    } else {
        __builtin_memcpy(&word, p + first, 8);
        word <<= (8 - head) * 8;
    }
    uint64_t value = l_decimal8(word);
    for (first += head; first < end; first += 8) {
        __builtin_memcpy(&word, p + first, 8);
        value = value * 100000000 + l_decimal8(word);
    }
    return value;
}
#endif

/* Constant arguments select one of two scanners. Without a type, values wrap
   modulo 2^64. With one, a sign and the range are checked. */
static inline __attribute__((always_inline))
int l_scan_mode(l_digits *s, uint64_t *out, const unsigned bits, const _Bool is_signed, _Bool simd) {
    uint64_t value = 0;
    _Bool started = 0, minus = 0, over = 0;
#define L_APPEND(scale, add) do { \
        const uint64_t more_ = (add); \
        if (bits) { \
            over |= __builtin_mul_overflow(value, (uint64_t)(scale), &value); \
            over |= __builtin_add_overflow(value, more_, &value); \
        } else value = value * (scale) + more_; \
    } while (0)
#if defined(L_SIMD_SCAN)
    /* The common token is short and ends in a block already marked. */
    if (simd && s->ends) {
        const uint64_t start = s->pos, end = s->base + __builtin_ctzll(s->ends);
        const unsigned ch = s->buf[end];
        if (end - start - 1 < 16 && end >= 16 && (ch == ' ' || ch == '\n' || ch == '\r' || ch == '\t')) {
            s->ends &= s->ends - 1;
            s->pos = end + 1;
            value = l_full_token(s->buf, start, end);
            goto done;
        }
    }
#endif
    for (;;) {
#if defined(L_SIMD_SCAN)
        if (simd && !started) {
            if (!s->ends) {
                /* Without a mark, everything before pos is consumed. */
                if (s->scan < s->pos) s->scan = s->pos;
                while (!s->ends && s->len - s->scan >= 64) {
                    s->base = s->scan;
                    s->ends = l_separators(s->buf + s->scan);
                    s->scan += 64;
                }
            }
            if (s->ends) {
                uint64_t start = s->pos;
                uint64_t end = s->base + __builtin_ctzll(s->ends);
                s->ends &= s->ends - 1;
                unsigned ch = s->buf[end];
                s->pos = end + 1;
                if (is_signed && ch == '-' && end == start && !minus) {
                    minus = 1;
                    continue;
                }
                if (ch != ' ' && ch != '\n' && ch != '\r' && ch != '\t') return -1;
                if (end == start) {
                    if (minus) return -1;
                    continue;
                }
                if (!bits || end - start < 20) value = l_full_token(s->buf, start, end);
                else for (; start < end; ++start) L_APPEND(10, s->buf[start] - '0');
                break;
            }
        }
#endif
        if (s->pos == s->len) {
            if (s->cap == 0) return 0;
            s->len = l_read(s->buf, s->cap);
            s->pos = 0;
#if defined(L_SIMD_SCAN)
            s->scan = 0;
#endif
            if (!s->len) {
                s->cap = 0;
                if (!started) return minus ? -1 : 0;
                break;
            }
            continue;
        }
        const uint8_t *p = s->buf + s->pos;
        unsigned c = *p;
#if defined(L_WORD_SCAN)
        if (s->len - s->pos >= 8) {
            uint64_t word;
            __builtin_memcpy(&word, p, 8);
            /* A digit is in [0x30,0x39]. Before the first non-digit no
               carry/borrow can cross a lane, so its index is exact. */
            uint64_t stop = ((word - 0x3030303030303030ULL) |
                             (word + 0x4646464646464646ULL)) & 0x8080808080808080ULL;
            if (!stop) {
                L_APPEND(100000000, l_decimal8(word));
                started = 1;
                s->pos += 8;
                continue;
            }
            unsigned k = (unsigned)__builtin_ctzll(stop) >> 3;
            if (k) {
                static const uint32_t powers[] = {1,10,100,1000,10000,100000,1000000,10000000};
                L_APPEND(powers[k], l_decimal8(word << ((8 - k) * 8)));
                s->pos += k;
                started = 1;
            }
            c = p[k];
        } else
#endif
        if (c - '0' <= 9U) {
            L_APPEND(10, c - '0');
            started = 1;
            ++s->pos;
            continue;
        }
        ++s->pos;
        if (is_signed && c == '-' && !started && !minus) {
            minus = 1;
            continue;
        }
        if (c != ' ' && c != '\n' && c != '\r' && c != '\t') return -1;
        if (started) break;
        if (minus) return -1;
    }
done:
    if (bits && (over || value > (is_signed ? (1ULL << (bits - 1)) - !minus : ~0ULL >> (64 - bits))))
        return -1;
    *out = minus ? 0 - value : value;
    return 1;
}
static inline int l_scan(l_digits *s, uint64_t *out, unsigned bits, _Bool sign) {
    return l_scan_mode(s, out, bits, sign, 1);
}
static inline int l_next_uint(l_digits *s, uint64_t *out) { return l_scan(s, out, 0, 0); }
