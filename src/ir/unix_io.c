/* Raw Linux system calls and the libSystem boundary for Mach-O. */
#include <stdint.h>
#ifdef L_MAC_X64
#define ABI __attribute__((sysv_abi))
_Noreturn void start(void);
#else
#define ABI
_Noreturn void start(uint64_t argc, char **argv);
#endif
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
void *unix_map(uint64_t bytes) {
    register uint64_t at __asm__("x0") = 0, size __asm__("x1") = bytes;
    register uint64_t prot __asm__("x2") = 3, flags __asm__("x3") = 0x4022;
    register uint64_t fd __asm__("x4") = -1, off __asm__("x5") = 0, id __asm__("x8") = 222;
    __asm__ volatile ("svc #0" : "+r"(at) : "r"(size), "r"(prot), "r"(flags),
                      "r"(fd), "r"(off), "r"(id) : "memory", "cc");
    return (void *)at;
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
int64_t l_syscall(int write, int fd, const void *p, uint64_t len) {
    int64_t n;
    do { n = call(63 + write, fd, p, len); } while (n == -4);
    return n;
}
#else
#define OS ABI __declspec(dllimport)
OS int64_t read(int, void *, uint64_t);
OS int64_t write(int, const void *, uint64_t);
OS int *__error(void);
OS void *mmap(void *, uint64_t, int, int, int, int64_t);
void *unix_map(uint64_t bytes) { return mmap(0, bytes, 3, 0x1002, -1, 0); }
OS _Noreturn void _exit(int);
OS void *signal(int, void *);
ABI _Noreturn void mac_start(int argc, char **argv) {
    signal(13, (void *)1);
#ifdef L_MAC_X64
    l_argc = argc;
    l_argv = argv;
    start();
#else
    start(argc, argv);
#endif
}
_Noreturn void l_exit(unsigned status) { _exit(status); }
int64_t l_syscall(int out, int fd, const void *p, uint64_t len) {
    int64_t n;
    do { n = out ? write(fd, p, len) : read(fd, (void *)p, len); } while (n < 0 && *__error() == 4);
    return n;
}
#endif
