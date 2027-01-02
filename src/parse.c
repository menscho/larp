/* Decimal integers: 0 with a value, 1 for other text, 2 outside the type. */
static int l_parse_int(const uint8_t *p, uint64_t len, unsigned bits, _Bool is_signed, uint64_t *out) {
    const uint8_t *end = p + len;
    const _Bool minus = is_signed && p < end && *p == '-';
    p += minus;
    uint64_t v = 0;
    _Bool over = 0;
    *out = 0;
    if (p == end) return 1;
    if ((uint64_t)(end - p) <= 19) {
        for (; p < end; ++p) {
            const unsigned d = *p - '0';
            if (d > 9) return 1;
            v = v * 10 + d;
        }
    } else {
        for (; p < end; ++p) {
            const unsigned d = *p - '0';
            if (d > 9) return 1;
            over |= __builtin_mul_overflow(v, 10, &v);
            over |= __builtin_add_overflow(v, d, &v);
        }
    }
    if (over || v > (is_signed ? (1ULL << (bits - 1)) - !minus : ~0ULL >> (64 - bits))) return 2;
    *out = minus ? 0 - v : v;
    return 0;
}
