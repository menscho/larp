/* Native services. Keep reads and failures on the main host's buffered I/O. */
#include "../runtime.c"
uint64_t host_read(uint8_t *, uint64_t);
#define l_read host_read
#include "../crypto.c"
#include "../aes.c"

uint64_t sys_random(uint8_t *p, uint64_t n) {
    return !n || BCryptGenRandom(0, p, (unsigned)n, L_SYSTEM_RNG) == 0;
}
uint64_t sys_hash(const uint8_t *key, unsigned kn, const uint8_t *p, unsigned n, uint8_t *out) {
    return BCryptHash(key ? L_HMAC_SHA256 : L_SHA256, key, kn, p, n, out, 32) == 0;
}
uint64_t sys_hash_input(const uint8_t *key, unsigned kn, uint8_t *p, unsigned n, uint8_t *out) {
    return l_hash_input(key ? L_HMAC_SHA256 : L_SHA256, key, kn, p, n, out);
}
int64_t sys_gcm(uint64_t seal, const uint8_t *key, const uint8_t *src, unsigned n,
                const uint8_t *aad, unsigned size, uint8_t *out) {
    return l_gcm(seal, key, src, n, aad, size, out);
}
