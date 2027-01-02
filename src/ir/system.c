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

__declspec(noreturn) void io_trap(const uint8_t *, uint64_t);
#undef L_TRAP
#define L_TRAP(msg) io_trap((const uint8_t *)msg "\n", sizeof(msg))
#include "../hex.c"
#include "../ui.c"

void sys_dpi(void) { SetProcessDpiAwarenessContext((void *)(intptr_t)-4); }
void *sys_window(const uint16_t *layout) { return l_open(layout); }
void sys_limit(void *h, int id) { SendDlgItemMessageW(h,id,L_LIMITTEXT,1024,0); }
void sys_visible(void *h) { ShowWindow(h,1); }
OS void *__stdcall GetDlgItem(void *, int);
OS int __stdcall EnableWindow(void *, int);
void sys_enable(void *h, int id, int enabled) { EnableWindow(GetDlgItem(h,id),enabled); }
uint64_t sys_next(void *h) { return l_next_event(h); }
void sys_destroy(void *h) { DestroyWindow(h); }
void sys_close(void *h) { l_notify(h,0); }
uint64_t sys_text(void *h, int id, uint8_t *p, uint64_t cap) { return l_read_text(h,id,p,cap); }
void sys_hex(void *h, int id, const uint8_t *p, uint64_t n) { l_show_hex(h,id,p,n); }
void sys_show(void *h, int id, const uint16_t *s) { l_show(h,id,s); }
void sys_int(void *h, int id, uint64_t n, int sign) { l_show_int(h,id,n,sign && (int64_t)n < 0); }
void sys_bool(void *h, int id, uint64_t v) { l_show(h,id,(const uint16_t *)(v ? L"true" : L"false")); }
