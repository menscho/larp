static const char l_hex_chars[] = "0123456789abcdef";
static void l_print_hex(const uint8_t *p, uint64_t n) {
    char text[257];
    do {
        unsigned used = 0;
        while (n && used < 256) {
            uint8_t byte = *p++;
            --n;
            text[used++] = l_hex_chars[byte >> 4];
            text[used++] = l_hex_chars[byte & 15];
        }
        if (!n) text[used++] = '\n';
        l_write(1, text, used);
    } while (n);
}
