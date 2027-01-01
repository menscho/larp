/* Text for binary floats without a C library: the shortest digits that read
   back exactly, exactly rounded fixed decimals, and correctly rounded parsing.
   tools/test_float.py checks all three against Python's exact arithmetic. */
typedef unsigned __int128 l_wide;

/* Powers of ten with 128 leading bits, rounded up. Every 26th is stored. The
   others follow from a power of five and a two-bit correction. */
static const uint64_t l_tens[] = {
    0xe1afa13afbd14d6d,0x82189c09a3a1ec21,0x91d8a02bb6c10594,0x79071b9b8a4be869,
    0xbc807527ed3e12bc,0xc605083704f5ecf2,0xf3a20279ed56d48a,0x6b43527578c1110f,
    0x9d71ac8fada6c9b5,0x6f773fc3603db4a9,0xcb7ddcdda26da268,0xa9942f5dcf7dfd09,
    0x8380dea93da4bc60,0x4247cb9e59f71e6d,0xa9f6d30a038d1dbc,0x5e9fcf4ccd211f4c,
    0xdbac6c247d62a583,0xdf45f746b74abf39,0x8df5efabc5979c8f,0xca8d3ffa1ef463c1,
    0xb77ada0617e3bbcb,0x09ce6ebb40173744,0xed246723473e3813,0x290123e9aab23b68,
    0x993fe2c6d07b7fab,0xe546a8038efe4029,0xc612062576589dda,0x95364afe032a819d,
    0x8000000000000000,0x0000000000000000,0xa56fa5b99019a5c8,0x0000000000000000,
    0xd5d238a4abe98068,0x72a4904598d6d880,0x8a2dbf142dfcc7ab,0x6e3569326c784337,
    0xb2977ee300c50fe7,0x58edec91ec2cb657,0xe6d3102ad96cec1d,0xa60dc059157491e5,
    0x952ab45cfa97a0b2,0xdd945a747bf26183,0xc0cb28a98fcf3c7f,0x84576a1bb416a7dd,
    0xf92e0c3537826145,0xa7709a56ccdf8a82,0xa1075a24e4421730,0xb24cf65b8612f81f,
    0xd01fef10a657842c,0x2d2b7569b0432d85,0x867f59a9d4bed6c0,0x49ed8eabcccc485d,
    0xadd57a27d29339f6,0x79c5db9af1f9b563,
};
static const uint64_t l_fives[] = {
    1ULL,5ULL,25ULL,125ULL,625ULL,
    3125ULL,15625ULL,78125ULL,390625ULL,1953125ULL,
    9765625ULL,48828125ULL,244140625ULL,1220703125ULL,6103515625ULL,
    30517578125ULL,152587890625ULL,762939453125ULL,3814697265625ULL,19073486328125ULL,
    95367431640625ULL,476837158203125ULL,2384185791015625ULL,11920928955078125ULL,59604644775390625ULL,
    298023223876953125ULL,
};
static const uint8_t l_fixes[] = {
    86,166,170,170,166,169,169,110,85,105,105,90,85,85,85,85,89,149,85,85,85,85,149,85,
    90,89,150,102,106,165,106,89,149,86,89,89,166,169,169,150,86,85,101,89,85,86,85,85,
    85,85,85,149,86,165,170,170,170,170,106,106,165,169,86,86,170,166,86,166,86,153,170,170,
    101,85,85,85,89,149,89,85,149,86,85,89,85,21,0,0,0,0,0,0,0,0,0,0,
    0,0,0,64,85,85,85,85,85,149,165,85,149,150,85,90,106,105,101,106,169,170,149,150,
    154,169,166,166,105,170,154,105,105,106,154,166,170,230,170,170,170,107,165,85,102,105,101,101,
    165,169,170,149,170,153,106,85,85,85,85,85,85,85,166,149,170,150,153,90,86,169,170,
};
/* floor(log2(10^k)) */
static inline int l_log2(int k) { return (k * 1741647) >> 19; }
static l_wide l_power(int k) { /* -343 <= k <= 324 */
    const unsigned at = (unsigned)(k + 364), n = at % 26, i = at - 21;
    const uint64_t *base = l_tens + at / 26 * 2;
    l_wide v = (l_wide)base[0] << 64 | base[1];
    if (n) {
        const l_wide low = (l_wide)base[1] * l_fives[n];
        const l_wide high = (l_wide)base[0] * l_fives[n] + (uint64_t)(low >> 64);
        const int up = __builtin_clzll((uint64_t)(high >> 64));
        v = high << up | (uint64_t)low >> (64 - up);
    }
    return v + ((l_fixes[i >> 2] >> (i & 3) * 2) & 3);
}

/* Schubfach: pick the shortest decimal digits * 10^exp inside the rounding
   interval of c * 2^q, and the closest one among those. */
static inline uint64_t l_odd(l_wide g, uint64_t c) {
    const l_wide v = (g >> 64) * c + (uint64_t)((l_wide)(uint64_t)g * c >> 64);
    return (uint64_t)(v >> 64) | ((uint64_t)v > 1);
}
static uint64_t l_shortest(uint64_t c, int q, _Bool narrow, int *exp) {
    if (q <= 0 && q > -53 && !(c & ((1ULL << -q) - 1))) {
        *exp = 0;
        return c >> -q;
    }
    const unsigned odd = c & 1;
    const int k = (q * 1262611 - (narrow ? 524031 : 0)) >> 22;
    const int h = q + l_log2(-k) + 1;
    const l_wide g = l_power(-k);
    const uint64_t low = l_odd(g, (4 * c - 2 + narrow) << h) + odd;
    const uint64_t mid = l_odd(g, 4 * c << h);
    const uint64_t high = l_odd(g, (4 * c + 2) << h) - odd;
    const uint64_t s = mid / 4, t = s / 10;
    if (s >= 10) {
        const _Bool under = low <= 40 * t, over = 40 * t + 40 <= high;
        if (under != over) {
            *exp = k + 1;
            return t + over;
        }
    }
    *exp = k;
    const _Bool under = low <= 4 * s, over = 4 * s + 4 <= high;
    if (under != over) return s + over;
    return s + (mid > 4 * s + 2 || (mid == 4 * s + 2 && (s & 1)));
}

/* Split a float into c * 2^q. A single keeps its own, shorter digits. */
static uint64_t l_split(uint64_t bits, _Bool single, int *q, _Bool *narrow) {
    const int width = single ? 23 : 52;
    const uint64_t part = bits & ((1ULL << width) - 1);
    const int field = (int)(bits >> width) & (single ? 255 : 2047);
    *q = (field ? field : 1) - (single ? 150 : 1075);
    *narrow = !part && field > 1;
    return field ? part | 1ULL << width : part;
}
static unsigned l_word(uint8_t *out, const char *s) {
    unsigned n = 0;
    for (; s[n]; ++n) out[n] = (uint8_t)s[n];
    return n;
}
/* Sign, infinity and NaN. Returns 0 when digits must follow. */
static unsigned l_special(uint8_t *out, uint64_t *bits, _Bool single, _Bool *minus) {
    const uint64_t top = single ? 0x7f800000ULL : 0x7ffULL << 52;
    *minus = *bits >> (single ? 31 : 63);
    *bits &= single ? 0x7fffffffULL : ~0ULL >> 1;
    if (*bits < top) return 0;
    return l_word(out, *bits > top ? "nan" : *minus ? "-inf" : "inf");
}

/* At most 25 bytes. Exponents below -4 or above 16 use scientific form. */
static unsigned l_show(uint8_t *out, uint64_t bits, _Bool single) {
    _Bool minus, narrow;
    unsigned n = l_special(out, &bits, single, &minus);
    if (n) return n;
    if (minus) out[n++] = '-';
    if (!bits) { out[n++] = '0'; return n; }
    int q, exp;
    const uint64_t c = l_split(bits, single, &q, &narrow);
    uint64_t v = l_shortest(c, q, narrow, &exp);
    for (; v % 10 == 0; v /= 10) ++exp;
    uint8_t text[20];
    int len = 0;
    for (; v; v /= 10) text[19 - len++] = (uint8_t)('0' + v % 10);
    const uint8_t *digit = text + 20 - len;
    const int top = exp + len - 1;
    int point = top >= -4 && top < 17 ? top : 0;
    if (point < 0) {
        out[n++] = '0';
        out[n++] = '.';
        for (int i = -1; i > point; --i) out[n++] = '0';
        point = len - 1;
    }
    for (int i = 0; i < len || i <= point; ++i) {
        if (i == point + 1) out[n++] = '.';
        out[n++] = i < len ? digit[i] : '0';
    }
    if (top < -4 || top >= 17) {
        unsigned e = (unsigned)(top < 0 ? -top : top);
        out[n++] = 'e';
        out[n++] = top < 0 ? '-' : '+';
        if (e >= 100) out[n++] = (uint8_t)('0' + e / 100);
        out[n++] = (uint8_t)('0' + e / 10 % 10);
        out[n++] = (uint8_t)('0' + e % 10);
    }
    return n;
}

static unsigned l_number(uint8_t *out, uint64_t v, unsigned width) {
    uint8_t text[20];
    unsigned n = 0;
    do text[19 - n++] = (uint8_t)('0' + v % 10); while (v /= 10);
    while (n < width) text[19 - n++] = '0';
    for (unsigned i = 0; i < n; ++i) out[i] = text[20 - n + i];
    return n;
}
/* Exact halves round to an even last digit. At most 330 bytes, 17 digits. */
static unsigned l_fixed(uint8_t *out, double x, unsigned digits) {
    uint64_t bits;
    __builtin_memcpy(&bits, &x, 8);
    _Bool minus, narrow;
    unsigned n = l_special(out, &bits, 0, &minus);
    if (n) return n;
    if (minus) out[n++] = '-';
    int q;
    const uint64_t c = l_split(bits, 0, &q, &narrow);
    uint64_t scale = 1, part = 0;
    for (unsigned i = 0; i < digits; ++i) scale *= 10;
    if (q < 0) {
        const unsigned s = (unsigned)-q;
        uint64_t whole = s < 64 ? c >> s : 0;
        const l_wide rest = (l_wide)(s < 64 ? c & ((1ULL << s) - 1) : c) * scale;
        if (s < 128) {
            part = (uint64_t)(rest >> s);
            const l_wide tail = rest & (((l_wide)1 << s) - 1), half = (l_wide)1 << (s - 1);
            const uint64_t last = digits ? part : whole;
            part += tail > half || (tail == half && (last & 1));
        }
        if (part == scale) { part = 0; ++whole; }
        n += l_number(out + n, whole, 1);
    } else {
        /* Peel nine digits at a time off an integer below 2^1024. */
        uint32_t big[34], group[36];
        for (int i = 0; i < 34; ++i) big[i] = 0;
        const int at = q / 32;
        const l_wide v = (l_wide)c << q % 32;
        for (int i = 0; i < 3; ++i) if (at + i < 34) big[at + i] = (uint32_t)(v >> 32 * i);
        int top = 33, count = 0;
        do {
            uint64_t left = 0;
            while (top > 0 && !big[top]) --top;
            for (int i = top; i >= 0; --i) {
                left = left << 32 | big[i];
                big[i] = (uint32_t)(left / 1000000000);
                left %= 1000000000;
            }
            group[count++] = (uint32_t)left;
        } while (top || big[0]);
        for (int i = count - 1; i >= 0; --i)
            n += l_number(out + n, group[i], i == count - 1 ? 1 : 9);
    }
    if (digits) {
        out[n++] = '.';
        n += l_number(out + n, part, digits);
    }
    return n;
}

#ifdef L_FLOAT_PRINT
static void l_print_bits(int fd, uint64_t bits, _Bool single, _Bool last) {
    uint8_t text[32];
    unsigned n = l_show(text, bits, single);
    if (last) text[n++] = '\n';
    l_piece(fd, text, n, last);
}
static void l_print_f64(int fd, double x, _Bool last) {
    uint64_t bits;
    __builtin_memcpy(&bits, &x, 8);
    l_print_bits(fd, bits, 0, last);
}
static void l_print_f32(int fd, float x, _Bool last) {
    uint32_t bits;
    __builtin_memcpy(&bits, &x, 4);
    l_print_bits(fd, bits, 1, last);
}
static void l_print_fixed(int fd, double x, unsigned digits, _Bool last) {
    uint8_t text[332];
    unsigned n = l_fixed(text, x, digits);
    if (last) text[n++] = '\n';
    l_piece(fd, text, n, last);
}
#endif

/* Parsing. An interval of 128-bit products decides almost every case. Exact
   integers settle what is left. */
typedef struct { uint32_t word[104]; int n; } l_big;
static void l_scale(l_big *b, uint32_t by, uint32_t add) {
    uint64_t carry = add;
    for (int i = 0; i < b->n; ++i) {
        carry += (uint64_t)b->word[i] * by;
        b->word[i] = (uint32_t)carry;
        carry >>= 32;
    }
    if (carry) b->word[b->n++] = (uint32_t)carry;
}
static void l_five(l_big *b, int64_t n) {
    for (; n >= 13; n -= 13) l_scale(b, 1220703125, 0);
    for (; n > 0; --n) l_scale(b, 5, 0);
}
static void l_lift(l_big *b, int64_t n) {
    for (; n >= 31; n -= 31) l_scale(b, 1U << 31, 0);
    if (n > 0) l_scale(b, 1U << n, 0);
}
/* Compare decimal text, times 10^exp, with v * 2^q. */
static int l_order(const uint8_t *p, const uint8_t *end, int64_t exp, uint64_t v, int64_t q) {
    l_big a, b;
    a.n = b.n = 0;
    int used = 0;
    _Bool more = 0;
    for (; p < end; ++p) {
        const unsigned d = *p - '0';
        if (d > 9) continue; /* the decimal point, already part of exp */
        if (used == 800) { more |= d; ++exp; continue; }
        if (used || d) { l_scale(&a, 10, d); ++used; }
    }
    b.word[0] = (uint32_t)v;
    b.word[1] = (uint32_t)(v >> 32);
    b.n = 2;
    l_five(exp > 0 ? &a : &b, exp > 0 ? exp : -exp);
    l_lift(exp > q ? &a : &b, exp > q ? exp - q : q - exp);
    while (b.n && !b.word[b.n - 1]) --b.n;
    if (a.n != b.n) return a.n < b.n ? -1 : 1;
    for (int i = a.n - 1; i >= 0; --i)
        if (a.word[i] != b.word[i]) return a.word[i] < b.word[i] ? -1 : 1;
    return more;
}
/* Whole units of 2^u in v * 2^e, and how the rest compares with a half. */
static uint64_t l_units(l_wide v, _Bool sticky, int s, int *half) {
    if (s > 128) { *half = -1; return 0; }
    const l_wide rest = s < 128 ? v & (((l_wide)1 << s) - 1) : v, mid = (l_wide)1 << (s - 1);
    *half = rest < mid ? -1 : rest > mid || sticky;
    return s < 128 ? (uint64_t)(v >> s) : 0;
}
static inline double l_from_bits64(uint64_t bits) {
    double x;
    __builtin_memcpy(&x, &bits, 8);
    return x;
}
static inline float l_from_bits32(uint64_t bits) {
    const uint32_t low = (uint32_t)bits;
    float x;
    __builtin_memcpy(&x, &low, 4);
    return x;
}
/* 0 with the rounded bits, 1 for other text, 2 above the finite range. */
static int l_parse_float(const uint8_t *p, uint64_t len, _Bool single, uint64_t *out) {
    const uint8_t *end = p + len;
    *out = 0;
    const _Bool minus = p < end && *p == '-';
    const uint8_t *const first = p += minus;
    uint64_t w = 0;
    int64_t exp = 0;
    int used = 0;
    _Bool more = 0;
    for (int fraction = 0; fraction < 2; ++fraction) {
        const uint8_t *from = p;
        for (; p < end && *p - '0' <= 9U; ++p) {
            const unsigned d = *p - '0';
            if (used < 19) {
                w = w * 10 + d;
                used += w != 0;
                exp -= fraction;
            } else {
                more |= d != 0;
                exp += !fraction;
            }
        }
        if (p == from) return 1;
        if (fraction || p == end || *p != '.') break;
        ++p;
    }
    const uint8_t *const last = p;
    /* The exact comparison reads every digit, so it needs its own scale. */
    int64_t shift = 0;
    if (p < end && (*p | 32) == 'e') {
        ++p;
        const _Bool down = p < end && *p == '-';
        if (p < end && (*p == '-' || *p == '+')) ++p;
        if (p == end) return 1;
        for (; p < end && *p - '0' <= 9U; ++p)
            if (shift < 1LL << 40) shift = shift * 10 + (*p - '0');
        if (down) shift = -shift;
    }
    if (p != end) return 1;
    const int width = single ? 23 : 52, least = single ? -149 : -1074;
    const uint64_t sign = (uint64_t)minus << (single ? 31 : 63);
    exp += shift;
    if (w && exp > 310) return 2;
    *out = sign;
    if (!w || exp < -343) return 0;
    const int k = (int)exp, z = __builtin_clzll(w);
    const l_wide g = l_power(k);
    const _Bool exact = k >= 0 && k <= 55 && !more;
    w <<= z;
    const l_wide low = (l_wide)(uint64_t)g * w, v = (g >> 64) * w + (uint64_t)(low >> 64);
    const int e = l_log2(k) - 63 - z, bits = v >> 127 ? 128 : 127;
    const int unit = e + bits - width - 1 > least ? e + bits - width - 1 : least;
    int above, below;
    const uint64_t most = l_units(v + (more ? (g >> (64 - z)) + 2 : 0), 1, unit - e, &above);
    uint64_t m = l_units(exact ? v : v - 1, exact && (uint64_t)low, unit - e, &below);
    if (exact) {
        m += below > 0 || (below == 0 && (m & 1));
    } else if (m == most && below == above && below) {
        m += below > 0;
    } else {
        for (p = first; p < last && *p != '.'; ++p) {}
        const int64_t scale = shift - (p < last ? last - p - 1 : 0);
        const int c = l_order(first, last, scale, 2 * m + 1, unit - 1);
        m += c > 0 || (c == 0 && (m & 1));
    }
    m += (uint64_t)(unit - least) << width;
    const _Bool finite = m < (single ? 0x7f800000ULL : 0x7ffULL << 52);
    *out = finite ? sign | m : 0;
    return finite ? 0 : 2;
}
