/* Ascending in-place sorting. Signed and floating keys are mapped to unsigned
   integers and back, so one routine serves all types of a width. NaN goes last
   and -0 before +0. Each pass splits by up to eight bits that differ, so the
   work per element is bounded by the key width and no input is a bad case. */
#define L_SORT(B) \
static void l_radix##B(uint##B##_t *a, uint64_t n) { \
    while (n > 32) { \
        /* Distribute by the highest bits that differ. */ \
        uint##B##_t diff = 0; \
        for (uint64_t i = 1; i < n; ++i) diff |= (uint##B##_t)(a[i] ^ a[0]); \
        if (!diff) return; \
        const unsigned high = 64 - (unsigned)__builtin_clzll(diff), size = 64 - (unsigned)__builtin_clzll(n); \
        unsigned bits = size > 12 ? 8 : size - 4; \
        if (bits > high) bits = high; \
        const unsigned shift = high - bits, mask = (1u << bits) - 1; \
        uint32_t next[256], end[256]; \
        for (unsigned k = 0; k <= mask; ++k) end[k] = 0; \
        for (uint64_t i = 0; i < n; ++i) ++end[a[i] >> shift & mask]; \
        uint32_t sum = 0; \
        for (unsigned k = 0; k <= mask; ++k) { next[k] = sum; end[k] = sum += end[k]; } \
        /* Each step places one element. Steps do not wait for each other. */ \
        for (_Bool more = 1; more;) { \
            more = 0; \
            for (unsigned k = 0; k <= mask; ++k) { \
                const uint32_t stop = end[k]; \
                for (uint32_t i = next[k]; i < stop; ++i) { \
                    const uint##B##_t v = a[i]; \
                    const uint32_t to = next[v >> shift & mask]++; \
                    a[i] = a[to]; \
                    a[to] = v; \
                } \
                more |= next[k] < stop; \
            } \
        } \
        if (!shift) return; \
        uint32_t from = 0; \
        for (unsigned k = 0; k < mask; ++k) { \
            if (end[k] - from > 1) l_radix##B(a + from, end[k] - from); \
            from = end[k]; \
        } \
        a += from; \
        n -= from; \
    } \
    for (uint64_t i = 1; i < n; ++i) { \
        uint##B##_t v = a[i]; \
        for (uint64_t j = 0; j < i; ++j) { \
            const uint##B##_t t = a[j]; \
            a[j] = t < v ? t : v; \
            v = t < v ? v : t; \
        } \
        a[i] = v; \
    } \
}
L_SORT(16)
L_SORT(32)
L_SORT(64)

/* kind: 0 unsigned, 1 signed, 2 float */
static uint64_t l_key(uint64_t v, unsigned bits, unsigned kind, _Bool back) {
    const uint64_t sign = 1ULL << (bits - 1);
    if (kind == 1) return v ^ sign;
    if (back) return v & sign ? v ^ sign : ~v;
    if ((v & (sign - 1)) > (bits == 64 ? 0x7ffULL << 52 : 0x7f800000ULL)) v = sign - 1;
    return v & sign ? ~v : v ^ sign;
}
static void l_sort(void *data, uint64_t n, unsigned bits, unsigned kind) {
    if (bits == 8) {
        uint8_t *p = data;
        const uint8_t flip = kind ? 128 : 0;
        uint64_t seen[256];
        for (unsigned i = 0; i < 256; ++i) seen[i] = 0;
        for (uint64_t i = 0; i < n; ++i) ++seen[p[i] ^ flip];
        for (unsigned i = 0; i < 256; ++i)
            for (uint64_t k = seen[i]; k; --k) *p++ = (uint8_t)(i ^ flip);
        return;
    }
#define L_ORDER(B) do { \
        uint64_t k = 1; \
        while (k < n && ((uint##B##_t *)data)[k - 1] <= ((uint##B##_t *)data)[k]) ++k; \
        if (k < n) l_radix##B(data, n); \
    } while (0)
#define L_KEYS(T, back) for (uint64_t i = 0; kind && i < n; ++i) ((T *)data)[i] = (T)l_key(((T *)data)[i], bits, kind, back)
    if (bits == 16) { L_KEYS(uint16_t, 0); L_ORDER(16); L_KEYS(uint16_t, 1); }
    else if (bits == 32) { L_KEYS(uint32_t, 0); L_ORDER(32); L_KEYS(uint32_t, 1); }
    else { L_KEYS(uint64_t, 0); L_ORDER(64); L_KEYS(uint64_t, 1); }
}
/* Packed flags: count the set ones, then write both runs. */
static void l_sort_bits(uint8_t *p, uint64_t bit, uint64_t n) {
    const uint64_t zeros = n - l_count_bits(p, bit, n);
    for (uint64_t i = 0; i < n; ++i) l_bit_put(p, bit + i, i >= zeros);
}
