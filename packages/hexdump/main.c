#include <stdio.h>

int main(int argc, char **argv) {
    if (argc != 2) { puts("Usage: hexdump FILE"); return 1; }
    FILE *file = fopen(argv[1], "rb");
    if (!file) { puts("Cannot open file"); return 1; }
    unsigned char bytes[16];
    unsigned long offset = 0;
    size_t n;
    while ((n = fread(bytes, 1, sizeof bytes, file))) {
        printf("%08lx  ", offset);
        for (size_t i = 0; i < 16; ++i) {
            if (i < n) printf("%02x ", (unsigned)bytes[i]);
            else printf("   ");
        }
        printf(" |");
        for (size_t i = 0; i < n; ++i)
            putchar(bytes[i] >= 32 && bytes[i] < 127 ? bytes[i] : '.');
        puts("|");
        offset += n;
    }
    int error = ferror(file);
    fclose(file);
    return error;
}
