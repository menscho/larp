/* Text items from standard input. An item is a view into one buffer, which is
   larger than the longest item allowed. */
typedef struct {
    uint8_t *buf;
    uint64_t cap, limit, pos, len;
    const uint8_t *item;
    uint64_t size;
    _Bool done;
} l_items;

/* Keep the unread tail, which has room behind it, and append to it. */
static void l_refill(l_items *s) {
    if (s->pos) {
        s->len -= s->pos;
        for (uint64_t i = 0; i < s->len; ++i) s->buf[i] = s->buf[s->pos + i];
        s->pos = 0;
    }
    /* A large buffer is only for long items. Filling it would cost cache. */
    const uint64_t room = s->cap - s->len;
    const uint64_t n = l_read(s->buf + s->len, room < 65536 ? room : 65536);
    s->len += n;
    s->done = !n;
}
/* 0 at the end, 1 with an item, 2 when an item exceeds the limit. */
static int l_next_line(l_items *s) {
    uint64_t seen = 0;
    for (;;) {
        const uint64_t have = s->len - s->pos;
        const uint64_t n = seen + l_find_u8(s->buf + s->pos + seen, have - seen, '\n');
        s->item = s->buf + s->pos;
        s->size = n - (n && s->item[n - 1] == '\r');
        if (s->size > s->limit) return 2;
        if (n < have || (s->done && have)) {
            s->pos += n < have ? n + 1 : n;
            return 1;
        }
        if (s->done) return 0;
        seen = have;
        l_refill(s);
    }
}
#define L_SPACE(c) ((c) == ' ' || (c) == '\n' || (c) == '\r' || (c) == '\t')
/* The first white space at or after n, or the end. */
static inline uint64_t l_word_end(const uint8_t *p, uint64_t n, uint64_t end) {
#ifdef L_HOST_AVX2
    if (end - n >= 32 && avx2()) return n + find256(p+n,end-n,' ',1);
#endif
#if defined(__SSE2__) && !defined(LARP_SMALL)
    typedef char block __attribute__((vector_size(16)));
    for (; end - n >= 16; n += 16) {
        block v;
        __builtin_memcpy(&v, p + n, 16);
        const unsigned marks = (unsigned)__builtin_ia32_pmovmskb128((block)((v == ' ') | (v == '\n') | (v == '\r') | (v == '\t')));
        if (marks) return n + (unsigned)__builtin_ctz(marks);
    }
#endif
    while (n < end && !L_SPACE(p[n])) ++n;
    return n;
}
static int l_next_word(l_items *s) {
    uint64_t n = 0;
    for (;;) {
        const uint8_t *p = s->buf + s->pos;
        const uint64_t have = s->len - s->pos;
        if (!n) {
            uint64_t skip = 0;
            while (skip < have && L_SPACE(p[skip])) ++skip;
            if (skip) { s->pos += skip; continue; }
        }
        n = l_word_end(p, n, have);
        if (n > s->limit) return 2;
        if (n < have || (s->done && n)) {
            s->item = p;
            s->size = n;
            s->pos += n;
            return 1;
        }
        if (s->done) return 0;
        l_refill(s);
    }
}
