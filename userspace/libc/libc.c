/* C runtime subset used by the Doom platform port. */
#include "platform.h"

#include <ctype.h>
#include <errno.h>
#include <time.h>
#include <fcntl.h>
#include <limits.h>
#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <strings.h>
#include <sys/stat.h>
#include <sys/mman.h>
#include <unistd.h>

extern unsigned char __heap_start[];
extern unsigned char __heap_size[];

void *mmap(void *hint, size_t len, int prot, int flags, int fd, off_t offset)
{
    if (fd != -1 || offset != 0) { errno = ENOTSUP; return MAP_FAILED; }
    int64_t result = potom_mmap((uintptr_t)hint, len, prot, flags);
    if (result < 0) { errno = -result; return MAP_FAILED; }
    return (void *)(uintptr_t)result;
}

int munmap(void *address, size_t len)
{
    int64_t result = potom_munmap((uintptr_t)address, len);
    if (result < 0) { errno = -result; return -1; }
    return 0;
}

// Only the first block of a dynamic arena carries its mapping length.
// Never coalesce across arena boundaries, even for adjacent mappings.
typedef struct Block {
    size_t size, mapped;
    struct Block *next, *prev;
    unsigned free;
} __attribute__((aligned(16))) Block;

static Block *heap;

static void prepend_arena(Block *first, size_t bytes, size_t mapped)
{
    *first = (Block){bytes - sizeof(Block), mapped, heap, NULL, 1};
    if (heap) heap->prev = first;
    heap = first;
}

void *malloc(size_t size)
{
    if (size > SIZE_MAX - sizeof(Block) - 4095) { errno = ENOMEM; return NULL; }
    size = ((size ? size : 1) + 15) & ~(size_t)15;
    if (!heap) prepend_arena((Block *)__heap_start, (size_t)__heap_size, 0);
    Block *block = heap;
    while (block && (!block->free || block->size < size)) block = block->next;
    if (!block) {
        size_t bytes = (size + sizeof(Block) + 4095) & ~(size_t)4095;
        if (bytes < 1024 * 1024) bytes = 1024 * 1024;
        block = mmap(NULL, bytes, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
        if (block == MAP_FAILED) return NULL;
        prepend_arena(block, bytes, bytes);
    }
    if (block->size - size >= sizeof(Block) + 16) {
        Block *tail = (Block *)((unsigned char *)(block + 1) + size);
        *tail = (Block){block->size - size - sizeof(Block), 0, block->next, block, 1};
        if (tail->next) tail->next->prev = tail;
        block->next = tail;
        block->size = size;
    }
    block->free = 0;
    return block + 1;
}

static void merge_next(Block *block)
{
    Block *next = block->next;
    if (!next || !next->free || next->mapped || next == (Block *)__heap_start) return;
    block->size += sizeof(Block) + next->size;
    block->next = next->next;
    if (block->next) block->next->prev = block;
}

void free(void *ptr)
{
    if (!ptr) return;
    Block *block = (Block *)ptr - 1;
    block->free = 1;
    merge_next(block);
    if (!block->mapped && block != (Block *)__heap_start && block->prev->free) {
        block = block->prev;
        merge_next(block);
    }
    if (block->mapped && block->mapped == sizeof(Block) + block->size) {
        Block *prev = block->prev, *next = block->next;
        if (!munmap(block, block->mapped)) {
            if (prev) prev->next = next;
            else heap = next;
            if (next) next->prev = prev;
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
        unsigned long limit = (unsigned long)LONG_MAX + negative;
        if (value > (limit - (unsigned)digit) / (unsigned)radix) {
            value = limit;
            errno = ERANGE;
        } else {
            value = value * (unsigned)radix + (unsigned)digit;
        }
        ++str;
        any = 1;
    }
    if (end) *end = (char *)(any ? str : begin);
    return negative ? (long)(0UL - value) : (long)value;
}

void exit(int status)
{
#ifdef POTOM_CXX
    extern void potom_finalize(void);
    extern void (*__fini_array_start[])(void), (*__fini_array_end[])(void);
    potom_finalize();
    for (void (**p)(void) = __fini_array_end; p != __fini_array_start;) (*--p)();
#endif
    potom_exit(status);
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
    int64_t result = potom_open(path, strlen(path), bits);
    if (result < 0) { errno = -result; return -1; }
    return (int)result;
}

int close(int fd) { return potom_close(fd) < 0 ? -1 : 0; }

static ssize_t transfer(int fd, uintptr_t bytes, size_t length, int writing)
{
    size_t done = 0;
    while (done < length) {
        size_t count = length - done;
        int64_t result;
        if (count > 4096) count = 4096;
        if (writing)
            result = potom_write(fd, (const void *)(bytes + done), count);
        else
            result = potom_read(fd, (void *)(bytes + done), count);
        if (result == -11 && writing && (fd == 1 || fd == 2)) { potom_pause_ms(1); continue; }
        if (result < 0) { errno = -result; return done ? (ssize_t)done : -1; }
        if (!result) break;
        done += result;
        if (!writing && fd == STDIN_FILENO) break;
    }
    return done;
}

ssize_t read(int fd, void *buffer, size_t count) { return transfer(fd, (uintptr_t)buffer, count, 0); }
ssize_t write(int fd, const void *buffer, size_t count) { return transfer(fd, (uintptr_t)buffer, count, 1); }

off_t lseek(int fd, off_t offset, int origin)
{
    int64_t result = potom_seek(fd, offset, origin);
    return result < 0 ? (off_t)-1 : (off_t)result;
}

int fstat(int fd, struct stat *info)
{
    int64_t result = potom_fstat(fd);
    if (result < 0) return -1;
    memset(info, 0, sizeof *info);
    info->st_size = (uint32_t)result;
    return 0;
}

int access(const char *path, int mode)
{
    (void)mode;
    return potom_stat(path, strlen(path)) < 0 ? -1 : 0;
}

int mkdir(const char *path, mode_t mode)
{
    (void)mode;
    return potom_mkdir(path, strlen(path)) < 0 ? -1 : 0;
}

typedef struct {
    int fd, eof, error, pushed;
    char **bytes;
    size_t *length, capacity, position;
} Stream;

FILE *open_memstream(char **bytes, size_t *length)
{
    Stream *stream = malloc(sizeof *stream);
    if (!stream) return NULL;
    *bytes = malloc(1);
    if (!*bytes) { free(stream); return NULL; }
    **bytes = 0;
    *length = 0;
    *stream = (Stream){.fd = -1, .bytes = bytes, .length = length, .capacity = 1};
    return (FILE *)stream;
}

int fileno(FILE *file) { return ((Stream *)file)->fd; }
int fgetc(FILE *file) { return getc(file); }

int ungetc(int c, FILE *file)
{
    Stream *stream = (Stream *)file;
    if (c == EOF || stream->pushed) return EOF;
    stream->eof = 0;
    stream->pushed = (unsigned char)c + 1;
    return stream->pushed - 1;
}

char *fgets(char *s, int n, FILE *file)
{
    if (n <= 0) return NULL;
    int i = 0;
    while (i < n - 1) {
        int c = getc(file);
        if (c == EOF) {
            if (!i || ferror(file)) return NULL;
            break;
        }
        s[i++] = c;
        if (c == '\n') break;
    }
    s[i] = 0;
    return s;
}

static Stream console_in = {.fd = 0}, console_out = {.fd = 1}, console_error = {.fd = 2};
FILE *stdin = (FILE *)&console_in, *stdout = (FILE *)&console_out, *stderr = (FILE *)&console_error;

FILE *fopen(const char *path, const char *mode)
{
    int fd = open(path, (strchr(mode, '+') ? O_RDWR : mode[0] == 'r' ? O_RDONLY : O_WRONLY)
                  | (mode[0] == 'w' ? O_CREAT | O_TRUNC : mode[0] == 'a' ? O_CREAT | O_APPEND : 0));
    if (fd < 0) return NULL;
    FILE *stream = fdopen(fd, mode);
    if (!stream) close(fd);
    return stream;
}

FILE *fdopen(int fd, const char *mode)
{
    (void)mode;
    Stream *stream;
    if (fd < 0) return NULL;
    stream = malloc(sizeof *stream);
    if (!stream) { errno = ENOMEM; return NULL; }
    *stream = (Stream){.fd = fd};
    return (FILE *)stream;
}

int fclose(FILE *file)
{
    int result;
    if (file == stdin || file == stdout || file == stderr) return 0;
    result = ((Stream *)file)->bytes ? 0 : close(fileno(file));
    free(file);
    return result;
}

size_t fread(void *buffer, size_t size, size_t count, FILE *file)
{
    Stream *stream = (Stream *)file;
    if (!size || !count || count > SIZE_MAX / size) return 0;
    size_t prefix = 0;
    if (stream->pushed) {
        *(unsigned char *)buffer = stream->pushed - 1;
        stream->pushed = 0;
        prefix = 1;
    }
    ssize_t result = read(stream->fd, (char *)buffer + prefix, count * size - prefix);
    if (result < 0) stream->error = 1;
    if (result >= 0 && (size_t)result + prefix < count * size) stream->eof = 1;
    if (result >= 0) result += prefix;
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
    if (stream->bytes) {
        long base = origin == SEEK_SET ? 0 : origin == SEEK_CUR ? stream->position : *stream->length;
        if (__builtin_add_overflow(base, offset, &offset) || offset < 0) return -1;
        stream->position = offset;
        return 0;
    }
    if (origin == SEEK_CUR && stream->pushed && __builtin_sub_overflow(offset, 1L, &offset))
        return -1;
    if (lseek(stream->fd, offset, origin) < 0) return -1;
    stream->pushed = 0;
    stream->eof = 0;
    return 0;
}

long ftell(FILE *file)
{
    Stream *s = (Stream *)file;
    if (s->bytes) return (long)s->position;
    long pos = lseek(s->fd, 0, SEEK_CUR);
    return pos > 0 && s->pushed ? pos - 1 : pos;
}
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

extern int potom_format_float(char *, size_t, double, int, unsigned, int)
    __attribute__((weak));

static int build_print(char *buffer, size_t capacity, const char *format, va_list args)
{
    Print out = {buffer, capacity ? capacity - 1 : 0, 0};
    while (*format) {
        if (*format != '%') { emit(&out, *format++); continue; }
        ++format;
        int plus = *format == '+';
        if (plus) ++format;
        int alternate = *format == '#';
        if (alternate) ++format;
        char padding = *format == '0' ? '0' : ' ';
        unsigned width = 0, precision = 0;
        int has_precision;
        while (*format >= '0' && *format <= '9') width = width * 10 + *format++ - '0';
        if (*format == '*') { int w = va_arg(args, int); width = w > 0 ? w : 0; ++format; }
        has_precision = *format == '.';
        if (has_precision) {
            ++format;
            if (*format == '*') {
                int n = va_arg(args, int);
                has_precision = n >= 0;
                precision = n;
                ++format;
            }
            while (*format >= '0' && *format <= '9') precision = precision * 10 + *format++ - '0';
        }
        int extended = *format == 'L';
        if (extended) ++format;
        int wide = 0;
        if (*format == 'l' || *format == 'z' || *format == 't' || *format == 'j') {
            char modifier = *format++;
            wide = 1;
            if (modifier == 'l' && *format == 'l') ++format;
        } else if (*format == 'h') {
            if (*++format == 'h') ++format;
        }
        char kind = *format;
        if (!kind) break;
        ++format;
        if (kind == '%') { emit(&out, '%'); continue; }
        if (kind == 's') {
            const char *text = va_arg(args, const char *);
            if (!text) text = "(null)";
            while (*text && (!has_precision || precision--)) emit(&out, *text++);
            continue;
        }
        if (kind == 'c') { emit(&out, va_arg(args, int)); continue; }
        if (kind == 'f' || kind == 'F' || kind == 'e' || kind == 'E'
            || kind == 'g' || kind == 'G' || kind == 'a' || kind == 'A') {
            double value = extended ? (double)va_arg(args, long double) : va_arg(args, double);
            char number[384];
            int length = potom_format_float
                ? potom_format_float(number, sizeof(number), value, kind,
                                     has_precision ? precision : 6, has_precision)
                : -1;
            if (length < 0) { emit(&out, '?'); continue; }
            while (width > (unsigned)length) { emit(&out, padding); --width; }
            for (int i = 0; i < length; ++i) emit(&out, number[i]);
            continue;
        }
        unsigned base = kind == 'x' || kind == 'X' || kind == 'p' ? 16 : kind == 'o' ? 8 : 10;
        unsigned long number;
        int negative = 0;
        if (kind == 'p') {
            number = (uintptr_t)va_arg(args, void *);
            emit(&out, '0'); emit(&out, 'x');
        } else if (kind == 'i' || kind == 'd') {
            long signed_number = wide ? va_arg(args, long) : va_arg(args, int);
            negative = signed_number < 0;
            number = negative ? 0UL - (unsigned long)signed_number : (unsigned long)signed_number;
        } else if (kind == 'o' || kind == 'u' || kind == 'x' || kind == 'X') {
            number = wide ? va_arg(args, unsigned long) : va_arg(args, unsigned);
        } else {
            emit(&out, '?');
            continue;
        }
        if (plus && !negative && (kind == 'd' || kind == 'i')) emit(&out, '+');
        if (alternate && number && base == 16) { emit(&out, '0'); emit(&out, kind); }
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
    va_list copy;
    va_copy(copy, args);
    int count = build_print(bytes, sizeof bytes, format, copy);
    va_end(copy);
    if (count < 0) return -1;
    char *data = bytes;
    if ((size_t)count >= sizeof bytes) {
        data = malloc((size_t)count + 1);
        if (!data) return -1;
        build_print(data, (size_t)count + 1, format, args);
    }
    int ok = fwrite(data, 1, count, file) == (size_t)count;
    if (data != bytes) free(data);
    return ok ? count : -1;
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

static int process_errno;
int *__errno_location(void) { return &process_errno; }
long long strtoll(const char *s, char **end, int base) { return strtol(s, end, base); }
int atoi(const char *s) { return (int)strtol(s, NULL, 10); }

#undef isspace
#undef isprint
#undef isdigit
#undef isalpha
#undef isalnum
int isspace(int c) { return whitespace(c); }
int isprint(int c) { return c >= 32 && c < 127; }
int isdigit(int c) { return c >= '0' && c <= '9'; }
int isalpha(int c) { c = lower_ascii(c); return c >= 'a' && c <= 'z'; }
int isalnum(int c) { return isalpha(c) || isdigit(c); }

void *memmove(void *dest, const void *src, size_t n)
{
    unsigned char *out = dest;
    const unsigned char *in = src;
    if ((uintptr_t)out <= (uintptr_t)in) return memcpy(dest, src, n);
    while (n) { --n; out[n] = in[n]; }
    return dest;
}
char *strchr(const char *s, int c)
{
    while (*s && *s != (char)c) ++s;
    return *s == (char)c ? (char *)s : NULL;
}
char *strrchr(const char *s, int c)
{
    const char *last = NULL;
    do { if (*s == (char)c) last = s; } while (*s++);
    return (char *)last;
}
char *strstr(const char *s, const char *needle)
{
    size_t length = strlen(needle);
    if (!length) return (char *)s;
    for (; *s; ++s) if (strncmp(s, needle, length) == 0) return (char *)s;
    return NULL;
}
#undef putc
int fputc(int c, FILE *file)
{
    unsigned char byte = c;
    return fwrite(&byte, 1, 1, file) == 1 ? byte : EOF;
}
int putchar(int c) { return fputc(c, stdout); }
int ferror(FILE *file) { return ((Stream *)file)->error; }

size_t fwrite(const void *buffer, size_t size, size_t count, FILE *file)
{
    Stream *stream = (Stream *)file;
    if (!size || !count || count > SIZE_MAX / size) return 0;
    if (stream->bytes) {
        size_t len = size * count;
        if (len >= SIZE_MAX - stream->position) { stream->error = 1; return 0; }
        size_t end = stream->position + len;
        if (end >= stream->capacity) {
            size_t cap = end < SIZE_MAX / 2 ? 2 * (end + 1) : end + 1;
            char *p = realloc(*stream->bytes, cap);
            if (!p) { stream->error = 1; return 0; }
            *stream->bytes = p;
            stream->capacity = cap;
        }
        char *p = *stream->bytes;
        if (stream->position > *stream->length)
            memset(p + *stream->length, 0, stream->position - *stream->length);
        memcpy(p + stream->position, buffer, len);
        stream->position = end;
        if (end > *stream->length) *stream->length = end;
        p[*stream->length] = 0;
        return count;
    }
    ssize_t result = write(stream->fd, buffer, size * count);
    if (result < 0 || (size_t)result < size * count) stream->error = 1;
    return result < 0 ? 0 : (size_t)result / size;
}

ssize_t getline(char **line, size_t *capacity, FILE *file)
{
    size_t used = 0;
    for (;;) {
        if (!*line || used + 1 >= *capacity) {
            size_t size = *line ? *capacity * 2 : 128;
            char *buffer = size > used + 1 ? realloc(*line, size) : NULL;
            if (!buffer) {
                errno = ENOMEM;
                ((Stream *)file)->error = 1;
                return -1;
            }
            *line = buffer;
            *capacity = size;
        }
        int byte = getc(file);
        while (file == stdin && byte == EOF && ferror(file) && errno == EAGAIN) {
            ((Stream *)file)->error = 0;
            potom_pause_ms(5);
            byte = getc(file);
        }
        if (byte == EOF) {
            if (ferror(file) || !used) return -1;
            break;
        }
        (*line)[used++] = byte;
        if (byte == '\n') break;
    }
    (*line)[used] = 0;
    return used;
}

int vsnprintf(char *out, size_t size, const char *format, va_list args)
{
    return build_print(out, size, format, args);
}
int snprintf(char *out, size_t size, const char *format, ...)
{
    va_list args;
    va_start(args, format);
    int result = vsnprintf(out, size, format, args);
    va_end(args);
    return result;
}

int ftruncate(int fd, off_t length)
{
    int64_t result = potom_resize(fd, length);
    if (result < 0) { errno = -result; return -1; }
    return 0;
}

time_t time(time_t *out)
{
    time_t seconds = potom_epoch();
    if (seconds < 0) seconds = potom_seconds();
    if (out) *out = seconds;
    return seconds;
}
char *strerror(int error)
{
    switch (error) {
    case ENOENT: return "No such file";
    case EROFS: return "Read-only file system";
    case ENOMEM: return "Out of memory";
    case EINVAL: return "Invalid argument";
    case ENOSPC: return "No space left";
    default: return "I/O error";
    }
}
void perror(const char *prefix)
{
    fprintf(stderr, "%s%s%s\n", prefix ? prefix : "", prefix ? ": " : "", strerror(errno));
}

int putc(int c, FILE *file) { return fputc(c, file); }
void abort(void) { potom_exit(134); }

int memcmp(const void *left, const void *right, size_t n)
{
    const unsigned char *a = left, *b = right;
    for (size_t i = 0; i < n; ++i) if (a[i] != b[i]) return a[i] - b[i];
    return 0;
}


int fputs(const char *text, FILE *file)
{
    size_t length = strlen(text);
    return fwrite(text, 1, length, file) == length ? 0 : EOF;
}

int puts(const char *text)
{
    if (fputs(text, stdout) == EOF || fputc('\n', stdout) == EOF) return EOF;
    return 0;
}

FILE *fopen64(const char *path, const char *mode) { return fopen(path, mode); }

FILE *freopen64(const char *path, const char *mode, FILE *file)
{
    if (file == stdin || file == stdout || file == stderr) {
        errno = ENOSYS;
        return NULL;
    }
    fclose(file);
    return fopen(path, mode);
}

void *calloc(size_t n, size_t size)
{
    if (size && n > SIZE_MAX / size) { errno = ENOMEM; return NULL; }
    void *p = malloc(n * size);
    return p ? memset(p, 0, n * size) : NULL;
}

size_t strnlen(const char *s, size_t limit)
{
    size_t n = 0;
    while (n < limit && s[n]) n++;
    return n;
}

char *strndup(const char *s, size_t n)
{
    n = strnlen(s, n);
    char *p = malloc(n + 1);
    if (p) { memcpy(p, s, n); p[n] = 0; }
    return p;
}

char *strdup(const char *s) { return strndup(s, SIZE_MAX); }

size_t strcspn(const char *s, const char *reject)
{
    size_t i = 0;
    while (s[i] && !strchr(reject, s[i])) i++;
    return i;
}

char *strtok(char *s, const char *sep)
{
    static char *next;
    if (!s) s = next;
    if (!s) return NULL;
    while (*s && strchr(sep, *s)) s++;
    next = s + strcspn(s, sep);
    if (*next) *next++ = 0;
    return *s ? s : NULL;
}

int stat(const char *path, struct stat *info)
{
    int64_t result = potom_stat(path, strlen(path));
    if (result < 0) { errno = -result; return -1; }
    memset(info, 0, sizeof *info);
    info->st_size = (uint32_t)result;
    info->st_mode = (result & (1LL << 32) ? S_IFDIR : S_IFREG) | 0444;
    if (!(result & (1LL << 33))) info->st_mode |= 0222;
    return 0;
}

int vsprintf(char *s, const char *fmt, va_list ap)
{
    return build_print(s, SIZE_MAX, fmt, ap);
}

int vasprintf(char **s, const char *fmt, va_list ap)
{
    size_t len;
    FILE *out = open_memstream(s, &len);
    if (!out) return -1;
    int result = vfprintf(out, fmt, ap);
    fclose(out);
    if (result < 0) { free(*s); *s = NULL; }
    return result;
}

int getpagesize(void) { return 4096; }

void *memchr(const void *buffer, int character, size_t length)
{
    const unsigned char *bytes = buffer;
    for (size_t i = 0; i < length; ++i)
        if (bytes[i] == (unsigned char)character) return (void *)(bytes + i);
    return NULL;
}
