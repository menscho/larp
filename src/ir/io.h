/* The linker picks one implementation for all printers, reads and exits. */
void io_drain(void) { l_flush(); }
void io_idle(void) {}
void io_line(int fd, const void *p, uint64_t n) { l_write(fd,p,n); }
void io_piece(int fd, const void *p, uint64_t n) { l_put(fd,p,n); }
void io_raw(int fd, const void *p, uint64_t n) { l_raw(fd,p,n); }

void io_flush(void);
void io_write(int, const void *, uint64_t);
void io_put(int, const void *, uint64_t);
/* Of the program, or of one thread in a parallel call. */
_Noreturn void io_trap(const uint8_t *, uint64_t);
#define l_flush io_flush
#define l_write io_write
#define l_put io_put
