/* Windows SDK services, linked by reachable section. */
#define L_WINSDK
#define L_FILES
#include "../runtime.c"
#include "../services.c"

uint64_t win_file_read(const uint8_t *p, uint64_t n, uint8_t *dst, uint64_t cap) {
    return l_file_read(p,n,dst,cap);
}
uint64_t win_file_write(const uint8_t *p, uint64_t n, const uint8_t *src, uint64_t size) {
    return l_file_write(p,n,src,size);
}
uint64_t win_dir_create(const uint8_t *p, uint64_t n) {
    return l_dir_create(p,n);
}
uint64_t win_dir_list(const uint8_t *p, uint64_t n, uint8_t *dst, uint64_t cap) {
    return l_dir_list(p,n,dst,cap);
}
