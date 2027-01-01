/* The i-th piece of a text between separator bytes, or the i-th word if the
   separator is not a byte. An index past the last piece gives an empty view. */
static const uint8_t *l_cut(const uint8_t *p, uint64_t n, unsigned sep, uint64_t i, uint64_t *size) {
    const uint8_t *const end = p + n;
    const _Bool words = sep > 255;
#define L_END(c) (words ? (c) == ' ' || (c) == '\t' || (c) == '\r' || (c) == '\n' : (c) == sep)
    for (;; --i) {
        while (words && p < end && L_END(*p)) ++p;
        const uint8_t *q = p;
        while (q < end && !L_END(*q)) ++q;
        if (!i || q == end) {
            *size = i ? 0 : (uint64_t)(q - p);
            return i ? end : p;
        }
        p = q + 1;
    }
#undef L_END
}
