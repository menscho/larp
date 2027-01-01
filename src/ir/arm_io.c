/* OS boundary for the common AArch64 runtime. Both platforms use the
   integer subset of AAPCS64 here. */
#include <stdint.h>
_Noreturn void start(uint64_t argc, char **argv);
#ifdef L_LINUX
__attribute__((naked)) void linux_start(void) {
    __asm__("mov x0, #4096\n"   /* rt_sigprocmask(SIG_BLOCK, SIGPIPE) */
            "str x0, [sp, #-16]!\n"
            "mov x0, #0\n"
            "mov x1, sp\n"
            "mov x2, #0\n"
            "mov x3, #8\n"
            "mov x8, #135\n"
            "svc #0\n"
            "ldr x0, [sp, #16]\n"
            "add x1, sp, #24\n"
            "b start\n");
}
static int64_t call(int nr, int fd, const void *buf, uint64_t len) {
    register int64_t n __asm__("x0") = fd;
    register const void *p __asm__("x1") = buf;
    register uint64_t size __asm__("x2") = len;
    register int64_t id __asm__("x8") = nr;
    __asm__ volatile ("svc #0" : "+r"(n) : "r"(p), "r"(size), "r"(id) : "memory", "cc");
    return n;
}
_Noreturn void l_exit(unsigned status) {
    call(94, status, 0, 0);
    __builtin_unreachable();
}
int64_t l_syscall(int write, int fd, void *p, uint64_t len) {
    int64_t n;
    do { n = call(63 + write, fd, p, len); } while (n == -4);
    return n;
}
#else
#define OS __declspec(dllimport)
OS int64_t read(int, void *, uint64_t);
OS int64_t write(int, const void *, uint64_t);
OS int *__error(void);
OS _Noreturn void _exit(int);
OS void *signal(int, void *);
_Noreturn void mac_start(int argc, char **argv) {
    signal(13, (void *)1);
    start(argc, argv);
}
_Noreturn void l_exit(unsigned status) { _exit(status); }
int64_t l_syscall(int out, int fd, void *p, uint64_t len) {
    int64_t n;
    do { n = out ? write(fd, p, len) : read(fd, p, len); } while (n < 0 && *__error() == 4);
    return n;
}
#endif
