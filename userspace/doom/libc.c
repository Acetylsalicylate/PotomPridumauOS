/* C runtime subset used by the Doom platform port. */
#include "platform.h"

#include <ctype.h>
#include <fcntl.h>
#include <limits.h>
#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <strings.h>
#include <sys/stat.h>
#include <unistd.h>

extern unsigned char __heap_start[];
extern const char *doom_wad_dir;

typedef struct Block {
    size_t size;
    struct Block *next;
    unsigned free;
} __attribute__((aligned(16))) Block;

static Block *heap;

void *malloc(size_t size)
{
    Block *block;
    if (size > DOOM_HEAP_BYTES - sizeof(Block)) return NULL;
    size = ((size ? size : 1) + 15) & ~(size_t)15;
    if (!heap) {
        heap = (Block *)__heap_start;
        *heap = (Block){DOOM_HEAP_BYTES - sizeof(Block), NULL, 1};
    }
    for (block = heap; block; block = block->next) {
        if (!block->free || block->size < size) continue;
        if (block->size - size >= sizeof(Block) + 16) {
            Block *tail = (Block *)((unsigned char *)(block + 1) + size);
            *tail = (Block){block->size - size - sizeof(Block), block->next, 1};
            block->next = tail;
            block->size = size;
        }
        block->free = 0;
        return block + 1;
    }
    return NULL;
}

void free(void *ptr)
{
    Block *block;
    if (!ptr) return;
    ((Block *)ptr - 1)->free = 1;
    for (block = heap; block && block->next;) {
        if (block->free && block->next->free) {
            block->size += sizeof(Block) + block->next->size;
            block->next = block->next->next;
        } else {
            block = block->next;
        }
    }
}

void *realloc(void *ptr, size_t size)
{
    void *replacement;
    size_t old;
    if (!ptr) return malloc(size);
    if (size == 0) { free(ptr); return NULL; }
    old = ((Block *)ptr - 1)->size;
    if (size <= old) return ptr;
    replacement = malloc(size);
    if (replacement) {
        memcpy(replacement, ptr, old);
        free(ptr);
    }
    return replacement;
}

void *memcpy(void *dest, const void *src, size_t length)
{
    unsigned char *out = dest;
    const unsigned char *in = src;
    for (size_t i = 0; i < length; ++i) out[i] = in[i];
    return dest;
}

void *memset(void *dest, int value, size_t length)
{
    unsigned char *out = dest;
    for (size_t i = 0; i < length; ++i) out[i] = (unsigned char)value;
    return dest;
}

size_t strlen(const char *str)
{
    const char *s = str;
    while (*s) ++s;
    return s - str;
}

char *strcpy(char *dest, const char *src) { return memcpy(dest, src, strlen(src) + 1); }
char *strcat(char *dest, const char *src) { strcpy(dest + strlen(dest), src); return dest; }

char *strncpy(char *dest, const char *src, size_t length)
{
    size_t i = 0;
    while (i < length && src[i]) { dest[i] = src[i]; ++i; }
    while (i < length) dest[i++] = 0;
    return dest;
}

static int lower_ascii(int byte)
{
    return byte >= 'A' && byte <= 'Z' ? byte + ('a' - 'A') : byte;
}

static int compare(const char *a, const char *b, size_t count, int fold)
{
    while (count--) {
        int left = (unsigned char)*a++, right = (unsigned char)*b++;
        int difference = fold ? lower_ascii(left) - lower_ascii(right) : left - right;
        if (difference || left == 0) return difference;
    }
    return 0;
}

int strcmp(const char *a, const char *b) { return compare(a, b, SIZE_MAX, 0); }
int strncmp(const char *a, const char *b, size_t n) { return compare(a, b, n, 0); }
int strcasecmp(const char *a, const char *b) { return compare(a, b, SIZE_MAX, 1); }
int strncasecmp(const char *a, const char *b, size_t n) { return compare(a, b, n, 1); }

const int32_t **__ctype_toupper_loc(void)
{
    static int32_t table[384];
    static const int32_t *base = table + 128;
    if (!table['A' + 128]) {
        for (int i = -128; i < 256; ++i)
            table[i + 128] = i >= 'a' && i <= 'z' ? i - ('a' - 'A') : i;
    }
    return &base;
}

char *getenv(const char *name)
{
    if (!strcmp(name, "HOME")) return "/data";
    if (!strcmp(name, "DOOMWADDIR")) return (char *)doom_wad_dir;
    return NULL;
}

int abs(int n) { return n < 0 ? (int)(0u - (unsigned)n) : n; }

static int whitespace(unsigned char c)
{
    return c == ' ' || (c >= '\t' && c <= '\r');
}

long strtol(const char *str, char **end, int radix)
{
    const char *begin = str;
    unsigned long value = 0;
    int negative, any = 0, digit;
    while (whitespace(*str)) ++str;
    negative = *str == '-';
    if (*str == '-' || *str == '+') ++str;
    if ((radix == 0 || radix == 16) && str[0] == '0' && lower_ascii(str[1]) == 'x') {
        str += 2;
        radix = 16;
    } else if (!radix) {
        radix = *str == '0' ? 8 : 10;
    }
    while ((digit = (unsigned char)*str) != 0) {
        digit = digit >= '0' && digit <= '9' ? digit - '0' : lower_ascii(digit) - 'a' + 10;
        if (digit < 0 || digit >= radix || (!(*str >= '0' && *str <= '9') &&
            (lower_ascii(*str) < 'a' || lower_ascii(*str) > 'z'))) break;
        value = value * (unsigned)radix + (unsigned)digit;
        ++str;
        any = 1;
    }
    if (end) *end = (char *)(any ? str : begin);
    return negative ? (long)(0UL - value) : (long)value;
}

void exit(int status)
{
    kernel_call(1, (unsigned)status, 0, 0, 0);
    __builtin_trap();
}

/* Path and I/O calls use the host C headers for their public types. */
int open(const char *path, int flags, ...)
{
    unsigned bits = 0;
    if ((flags & O_ACCMODE) != O_WRONLY) bits |= 2;
    if ((flags & O_ACCMODE) != O_RDONLY) bits |= 4;
    if (flags & O_APPEND) bits |= 8;
    if (flags & O_CREAT) bits |= 16;
    if (flags & O_TRUNC) bits |= 32;
    if (flags & O_EXCL) bits |= 64;
    long result = kernel_call(6, (uintptr_t)path, strlen(path), bits, 0);
    return result < 0 ? -1 : (int)result;
}

int close(int fd) { return kernel_call(7, fd, 0, 0, 0) < 0 ? -1 : 0; }

static ssize_t transfer(int fd, uintptr_t bytes, size_t length, int writing)
{
    size_t done = 0;
    while (done < length) {
        size_t count = length - done;
        long result;
        if (count > 4096) count = 4096;
        if (writing && (fd == 1 || fd == 2))
            result = kernel_call(0, bytes + done, count, 0, 0);
        else
            result = kernel_call(writing ? 21 : 8, fd, bytes + done, count, 0);
        if (result == -11 && writing && (fd == 1 || fd == 2)) { pause_ms(1); continue; }
        if (result < 0) return done ? (ssize_t)done : -1;
        if (!result) break;
        done += result;
    }
    return done;
}

ssize_t read(int fd, void *buffer, size_t count) { return transfer(fd, (uintptr_t)buffer, count, 0); }
ssize_t write(int fd, const void *buffer, size_t count) { return transfer(fd, (uintptr_t)buffer, count, 1); }

off_t lseek(int fd, off_t offset, int origin)
{
    long result = kernel_call(9, fd, offset, origin, 0);
    return result < 0 ? (off_t)-1 : (off_t)result;
}

int fstat(int fd, struct stat *info)
{
    long result = kernel_call(11, fd, 0, 0, 0);
    if (result < 0) return -1;
    memset(info, 0, sizeof *info);
    info->st_size = (uint32_t)result;
    return 0;
}

int access(const char *path, int mode)
{
    (void)mode;
    return kernel_call(10, (uintptr_t)path, strlen(path), 0, 0) < 0 ? -1 : 0;
}

int mkdir(const char *path, mode_t mode)
{
    (void)mode;
    return kernel_call(24, (uintptr_t)path, strlen(path), 0, 0) < 0 ? -1 : 0;
}

typedef struct { int fd, eof; } Stream;
static Stream console_in = {0, 0}, console_out = {1, 0}, console_error = {2, 0};
FILE *stdin = (FILE *)&console_in, *stdout = (FILE *)&console_out, *stderr = (FILE *)&console_error;

FILE *fopen(const char *path, const char *mode)
{
    int fd = open(path, mode[0] == 'w' ? O_WRONLY | O_CREAT | O_TRUNC : O_RDONLY);
    Stream *stream;
    if (fd < 0) return NULL;
    stream = malloc(sizeof *stream);
    if (!stream) { close(fd); return NULL; }
    *stream = (Stream){fd, 0};
    return (FILE *)stream;
}

int fclose(FILE *file)
{
    int result;
    if (file == stdin || file == stdout || file == stderr) return 0;
    result = close(((Stream *)file)->fd);
    free(file);
    return result;
}

size_t fread(void *buffer, size_t size, size_t count, FILE *file)
{
    Stream *stream = (Stream *)file;
    if (!size || count > SIZE_MAX / size) return 0;
    ssize_t result = read(stream->fd, buffer, count * size);
    if (result >= 0 && (size_t)result < count * size) stream->eof = 1;
    return result < 0 ? 0 : (size_t)result / size;
}

int getc(FILE *file)
{
    unsigned char byte;
    return fread(&byte, 1, 1, file) ? byte : EOF;
}

int fseek(FILE *file, long offset, int origin)
{
    Stream *stream = (Stream *)file;
    if (lseek(stream->fd, offset, origin) < 0) return -1;
    stream->eof = 0;
    return 0;
}

long ftell(FILE *file) { return lseek(((Stream *)file)->fd, 0, SEEK_CUR); }
int feof(FILE *file) { return ((Stream *)file)->eof; }
int fflush(FILE *file) { (void)file; return 0; }
void setbuf(FILE *file, char *buffer) { (void)file; (void)buffer; }

/* The config reader uses one bounded key/value pair per line. */
int fscanf(FILE *file, const char *format, ...)
{
    va_list args;
    char *key, *value;
    int c;
    size_t n = 0;
    if (strcmp(format, "%79s %99[^\n]\n")) return EOF;
    do { c = getc(file); } while (c >= 0 && whitespace(c));
    if (c < 0) return EOF;
    va_start(args, format);
    key = va_arg(args, char *);
    value = va_arg(args, char *);
    va_end(args);
    do {
        if (n < 79) key[n++] = c;
        c = getc(file);
    } while (c >= 0 && !whitespace(c));
    key[n] = '\0';
    while (c == ' ' || c == '\t') c = getc(file);
    n = 0;
    while (c >= 0 && c != '\n' && c != '\r') {
        if (n < 99) value[n++] = c;
        c = getc(file);
    }
    value[n] = '\0';
    return n ? 2 : 1;
}

int sscanf(const char *str, const char *format, ...)
{
    va_list args;
    char *end;
    long value = strtol(str, &end, !strcmp(format, "%x") ? 16 : 0);
    if (end == str) return 0;
    va_start(args, format);
    *va_arg(args, int *) = (int)value;
    va_end(args);
    return 1;
}

typedef struct { char *bytes; size_t capacity, length; } Print;

static void emit(Print *out, char ch)
{
    if (out->length < out->capacity) out->bytes[out->length] = ch;
    ++out->length;
}

static int build_print(char *buffer, size_t capacity, const char *format, va_list args)
{
    Print out = {buffer, capacity ? capacity - 1 : 0, 0};
    while (*format) {
        if (*format != '%') { emit(&out, *format++); continue; }
        ++format;
        char padding = *format == '0' ? '0' : ' ';
        unsigned width = 0, precision = 0;
        while (*format >= '0' && *format <= '9') width = width * 10 + *format++ - '0';
        if (*format == '.') {
            ++format;
            while (*format >= '0' && *format <= '9') precision = precision * 10 + *format++ - '0';
        }
        int wide = *format == 'l';
        if (wide) ++format;
        char kind = *format;
        if (!kind) break;
        ++format;
        if (kind == '%') { emit(&out, '%'); continue; }
        if (kind == 's') {
            const char *text = va_arg(args, const char *);
            if (!text) text = "(null)";
            while (*text) emit(&out, *text++);
            continue;
        }
        if (kind == 'c') { emit(&out, va_arg(args, int)); continue; }
        unsigned base = kind == 'x' || kind == 'X' || kind == 'p' ? 16 : 10;
        unsigned long number;
        int negative = 0;
        if (kind == 'p') {
            number = (uintptr_t)va_arg(args, void *);
            emit(&out, '0'); emit(&out, 'x');
        } else if (kind == 'i' || kind == 'd') {
            long signed_number = wide ? va_arg(args, long) : va_arg(args, int);
            negative = signed_number < 0;
            number = negative ? 0UL - (unsigned long)signed_number : (unsigned long)signed_number;
        } else if (kind == 'u' || kind == 'x' || kind == 'X') {
            number = wide ? va_arg(args, unsigned long) : va_arg(args, unsigned);
        } else {
            emit(&out, '?');
            continue;
        }
        char digits[32];
        unsigned n = 0;
        const char *alphabet = kind == 'X' ? "0123456789ABCDEF" : "0123456789abcdef";
        do { digits[n++] = alphabet[number % base]; number /= base; } while (number);
        unsigned padded = n > precision ? n : precision;
        if (padding == ' ') {
            while (width > padded + negative) { emit(&out, ' '); --width; }
        }
        if (negative) emit(&out, '-');
        if (padding == '0' && width > padded + negative) padded = width - negative;
        while (padded > n) { emit(&out, '0'); --padded; }
        while (n) emit(&out, digits[--n]);
    }
    if (capacity) buffer[out.length < capacity ? out.length : capacity - 1] = '\0';
    return (int)out.length;
}

int vfprintf(FILE *file, const char *format, va_list args)
{
    char bytes[2048];
    int count = build_print(bytes, sizeof bytes, format, args);
    size_t length = count < (int)sizeof bytes ? count : sizeof bytes - 1;
    return write(((Stream *)file)->fd, bytes, length) == (ssize_t)length ? count : -1;
}

int fprintf(FILE *file, const char *format, ...)
{
    va_list args;
    va_start(args, format);
    int result = vfprintf(file, format, args);
    va_end(args);
    return result;
}

int printf(const char *format, ...)
{
    va_list args;
    va_start(args, format);
    int result = vfprintf(stdout, format, args);
    va_end(args);
    return result;
}

int sprintf(char *out, const char *format, ...)
{
    va_list args;
    va_start(args, format);
    int result = build_print(out, SIZE_MAX, format, args);
    va_end(args);
    return result;
}
