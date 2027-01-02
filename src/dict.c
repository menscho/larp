/* Keys of any length in insertion order, found through an open-addressing
   index. One block holds the header, the index, the end of each key and the
   key bytes. Nothing moves, so a view of a key stays valid. */
typedef uint32_t __attribute__((may_alias)) l_u32;
enum { L_LEN, L_CAP, L_ROOM, L_MASK, L_INDEX };
#define L_ENDS(d) ((l_u32 *)((d) + L_INDEX) + (d)[L_MASK] + 1)

/* The index must be zero already. */
static inline void l_dict(uint64_t *d, uint64_t cap, uint64_t room, uint64_t mask) {
    d[L_LEN] = 0;
    d[L_CAP] = cap;
    d[L_ROOM] = room;
    d[L_MASK] = mask;
}
static inline uint64_t l_load8(const uint8_t *p) {
    uint64_t v;
    __builtin_memcpy(&v, p, 8);
    return v;
}
static inline uint64_t l_load4(const uint8_t *p) {
    uint32_t v;
    __builtin_memcpy(&v, p, 4);
    return v;
}
/* Short keys end with loads that overlap, so their length costs one
   prediction instead of a loop over single bytes. The last mix spreads the
   top bits of a load, which hold the digits of `user_0042`, over the index. */
static inline uint64_t l_mix(uint64_t h, uint64_t v) {
    h = (h ^ v) * 0x9e3779b97f4a7c15ULL;
    return h ^ h >> 32;
}
static inline uint64_t l_hash(const uint8_t *p, uint64_t n) {
    uint64_t h = n;
    for (; n > 16; p += 8, n -= 8) h = l_mix(h, l_load8(p));
    if (n >= 8) h = l_mix(l_mix(h, l_load8(p)), l_load8(p + n - 8));
    else if (n >= 4) h = l_mix(l_mix(h, l_load4(p)), l_load4(p + n - 4));
    else if (n) h = l_mix(h, p[0] | (uint64_t)p[n >> 1] << 8 | (uint64_t)p[n - 1] << 16);
    return l_mix(h, 0);
}
static inline _Bool l_same(const uint8_t *a, const uint8_t *b, uint64_t n) {
    for (; n > 16; a += 8, b += 8, n -= 8) if (l_load8(a) != l_load8(b)) return 0;
    if (n >= 8) return !((l_load8(a) ^ l_load8(b)) | (l_load8(a + n - 8) ^ l_load8(b + n - 8)));
    if (n >= 4) return !((l_load4(a) ^ l_load4(b)) | (l_load4(a + n - 4) ^ l_load4(b + n - 4)));
    return !n || (a[0] == b[0] && a[n >> 1] == b[n >> 1] && a[n - 1] == b[n - 1]);
}
static inline const uint8_t *l_key_at(uint64_t *d, uint64_t i, uint64_t *n) {
    const l_u32 *ends = L_ENDS(d);
    const uint64_t from = i ? ends[i - 1] : 0;
    *n = ends[i] - from;
    return (const uint8_t *)(ends + d[L_CAP]) + from;
}
/* The position of a key. A missing key is added, and ~0 means no space, or
   else it yields the number of keys. The bits that an entry does not need
   for its position hold a part of the hash, so few comparisons ever touch a
   different key. */
static uint64_t l_slot(uint64_t *d, const uint8_t *key, uint64_t n, _Bool add) {
    const uint64_t h = l_hash(key, n), mask = d[L_MASK], len = d[L_LEN];
    const uint32_t tag = (uint32_t)(h >> 32) & ~(uint32_t)mask;
    l_u32 *index = (l_u32 *)(d + L_INDEX);
    for (uint64_t i = h & mask;; i = (i + 1) & mask) {
        const uint32_t entry = index[i];
        if (!entry) {
            if (!add) return len;
            l_u32 *ends = L_ENDS(d);
            const uint64_t used = len ? ends[len - 1] : 0;
            if (len == d[L_CAP] || n > d[L_ROOM] - used) return ~0ULL;
            uint8_t *to = (uint8_t *)(ends + d[L_CAP]) + used;
            for (uint64_t k = 0; k < n; ++k) to[k] = key[k];
            ends[len] = (uint32_t)(used + n);
            index[i] = tag | (uint32_t)(len + 1);
            return d[L_LEN] = len + 1, len;
        }
        const uint64_t at = (entry & (uint32_t)mask) - 1;
        if ((entry ^ tag) & ~(uint32_t)mask) continue;
        uint64_t size;
        const uint8_t *old = l_key_at(d, at, &size);
        if (size == n && l_same(old, key, n)) return at;
    }
}
