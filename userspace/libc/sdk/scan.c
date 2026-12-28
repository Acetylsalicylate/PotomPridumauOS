/* One scanner for guest strings, files and the terminal. Keep a single
   lookahead byte so a conversion never consumes the following delimiter. */
#include <ctype.h>
#include <errno.h>
#include <limits.h>
#include <stdarg.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

typedef struct {
    FILE *file;
    const unsigned char *text;
    size_t used;
    int next;
} Input;

enum { EMPTY = -2 };

static int peek(Input *in)
{
    if (in->text) return *in->text ? *in->text : EOF;
    if (in->next == EMPTY) in->next = getc(in->file);
    return in->next;
}

static int take(Input *in)
{
    int c = peek(in);
    if (c != EOF) {
        if (in->text) ++in->text;
        else in->next = EMPTY;
        ++in->used;
    }
    return c;
}

static int matches(Input *in, size_t left, const char *choices)
{
    if (!left) return 0;
    int c = peek(in);
    return c > 0 && strchr(choices, c) != NULL;
}

enum Length { DEFAULT, SHORT, BYTE, LONG, LLONG, EXTENDED };

static void store_integer(va_list args, enum Length length, char kind, unsigned long value)
{
    if (kind == 'p') {
        *va_arg(args, void **) = (void *)(uintptr_t)value;
    } else if (kind == 'd' || kind == 'i' || kind == 'n') {
        switch (length) {
            case BYTE: *va_arg(args, signed char *) = value; break;
            case SHORT: *va_arg(args, short *) = value; break;
            case LONG: *va_arg(args, long *) = value; break;
            case LLONG: *va_arg(args, long long *) = value; break;
            default: *va_arg(args, int *) = value;
        }
    } else {
        switch (length) {
            case BYTE: *va_arg(args, unsigned char *) = value; break;
            case SHORT: *va_arg(args, unsigned short *) = value; break;
            case LONG: *va_arg(args, unsigned long *) = value; break;
            case LLONG: *va_arg(args, unsigned long long *) = value; break;
            default: *va_arg(args, unsigned *) = value;
        }
    }
}

static int integer(Input *in, size_t left, char kind, unsigned long *out)
{
    int base = kind == 'o' ? 8 : kind == 'i' ? 0 : strchr("xXp", kind) ? 16 : 10;
    int negative = 0, digits = 0, overflow = 0;
    if (matches(in, left, "+-")) { negative = take(in) == '-'; --left; }
    if ((!base || base == 16) && matches(in, left, "0")) {
        take(in);
        --left;
        if (matches(in, left, "xX")) {
            take(in);
            --left;
            base = 16;
        } else {
            digits = 1;
            if (!base) base = 8;
        }
    }
    if (!base) base = 10;
    unsigned long value = 0;
    while (left && isxdigit(peek(in))) {
        int c = tolower(peek(in));
        unsigned digit = isdigit(c) ? c - '0' : 10 + c - 'a';
        if (digit >= (unsigned)base) break;
        if (value > (ULONG_MAX - digit) / (unsigned)base) overflow = 1;
        value = value * base + digit;
        digits = 1;
        take(in);
        --left;
    }
    if (overflow) errno = ERANGE;
    *out = overflow ? ULONG_MAX : negative ? 0UL - value : value;
    return digits;
}

static int floating(Input *in, size_t left, long double *out)
{
    // Keep the same decimal rounding and hexadecimal conversion as strtold.
    char *token;
    size_t n;
    FILE *stream = open_memstream(&token, &n);
    if (!stream) return 0;
    int hex = 0;
    if (matches(in, left, "+-")) { putc(take(in), stream); --left; }
    if (matches(in, left, "0")) {
        putc(take(in), stream);
        --left;
        if (matches(in, left, "xX")) { putc(take(in), stream); --left; hex = 1; }
    }
    const char *digits = hex ? "0123456789abcdefABCDEF" : "0123456789";
    while (matches(in, left, digits)) { putc(take(in), stream); --left; }
    if (matches(in, left, ".")) {
        putc(take(in), stream);
        --left;
        while (matches(in, left, digits)) { putc(take(in), stream); --left; }
    }
    if (matches(in, left, hex ? "pP" : "eE")) {
        putc(take(in), stream);
        --left;
        if (matches(in, left, "+-")) { putc(take(in), stream); --left; }
        while (left && isdigit(peek(in))) { putc(take(in), stream); --left; }
    }
    int error = ferror(stream);
    fclose(stream);
    char *end;
    *out = strtold(token, &end);
    int ok = !error && n && end == token + n;
    free(token);
    return ok;
}

static const char *scanset(const char *fmt, unsigned char set[256])
{
    int invert = *fmt == '^';
    if (invert) ++fmt;
    memset(set, invert, 256);
    if (*fmt == ']') { set[']'] = !invert; ++fmt; }
    while (*fmt && *fmt != ']') {
        unsigned first = (unsigned char)*fmt++;
        unsigned last = first;
        if (*fmt == '-' && fmt[1] && fmt[1] != ']' && (unsigned char)fmt[1] >= first) {
            last = (unsigned char)fmt[1];
            fmt += 2;
        }
        for (unsigned i = first; i <= last; ++i) set[i] = !invert;
    }
    return *fmt ? fmt + 1 : NULL;
}

static int scan(Input *in, const char *fmt, va_list args)
{
    int count = 0, converted = 0;
    while (*fmt) {
        if (isspace((unsigned char)*fmt)) {
            while (isspace(peek(in))) take(in);
            ++fmt;
            continue;
        }
        if (*fmt != '%' || fmt[1] == '%') {
            if (*fmt == '%') ++fmt;
            if (peek(in) == EOF) return converted ? count : EOF;
            if (peek(in) != (unsigned char)*fmt) break;
            take(in);
            ++fmt;
            continue;
        }
        ++fmt;
        int ignore = *fmt == '*';
        if (ignore) ++fmt;
        size_t width = 0;
        while (isdigit((unsigned char)*fmt)) {
            if (width > (INT_MAX - 9) / 10) return count;
            width = width * 10 + (*fmt++ - '0');
        }
        enum Length length = DEFAULT;
        if (*fmt == 'h') {
            ++fmt;
            length = SHORT;
            if (*fmt == 'h') { length = BYTE; ++fmt; }
        } else if (*fmt && strchr("lzjt", *fmt)) {
            length = LONG;
            if (*fmt++ == 'l' && *fmt == 'l') { length = LLONG; ++fmt; }
        } else if (*fmt == 'L') { length = EXTENDED; ++fmt; }
        if (!*fmt) break;
        char kind = *fmt++;
        if (kind == 'n') {
            if (!ignore) store_integer(args, length, kind, in->used);
            continue;
        }
        if (kind != 'c' && kind != '[')
            while (isspace(peek(in))) take(in);
        if (peek(in) == EOF) return converted ? count : EOF;
        if (!width) width = kind == 'c' ? 1 : SIZE_MAX;
        if (kind == 'c' || kind == 's' || kind == '[') {
            if (length != DEFAULT) break;
            unsigned char set[256];
            if (kind == '[' && !(fmt = scanset(fmt, set))) break;
            char *dest = ignore ? NULL : va_arg(args, char *);
            size_t n = 0;
            while (n < width) {
                int c = peek(in);
                if (c == EOF || (kind == 's' && isspace(c)) || (kind == '[' && !set[c])) break;
                if (dest) dest[n] = c;
                ++n;
                take(in);
            }
            if (!n) break;
            if (kind == 'c' && n != width) return converted ? count : EOF;
            if (dest && kind != 'c') dest[n] = 0;
        } else if (strchr("fFeEgGaA", kind)) {
            long double value;
            if (!floating(in, width, &value)) break;
            if (!ignore) {
                if (length == EXTENDED) *va_arg(args, long double *) = value;
                else if (length == LONG) *va_arg(args, double *) = value;
                else *va_arg(args, float *) = value;
            }
        } else {
            unsigned long value;
            if (!strchr("diuoxXp", kind) || !integer(in, width, kind, &value)) break;
            if (!ignore) store_integer(args, length, kind, value);
        }
        converted = 1;
        if (!ignore) ++count;
    }
    return count;
}

// glibc redirects the host declarations to __isoc99_* or __isoc23_*.
// Guest headers use the unprefixed names.
int sdk_vsscanf(const char *, const char *, va_list) __asm__("vsscanf");
int sdk_sscanf(const char *, const char *, ...) __asm__("sscanf");
int sdk_vfscanf(FILE *, const char *, va_list) __asm__("vfscanf");
int sdk_fscanf(FILE *, const char *, ...) __asm__("fscanf");
int sdk_vscanf(const char *, va_list) __asm__("vscanf");
int sdk_scanf(const char *, ...) __asm__("scanf");

int sdk_vsscanf(const char *s, const char *fmt, va_list args)
{
    Input in = {.text = (const unsigned char *)s};
    return scan(&in, fmt, args);
}

int sdk_vfscanf(FILE *file, const char *fmt, va_list args)
{
    Input in = {.file = file, .next = EMPTY};
    flockfile(file);
    int result = scan(&in, fmt, args);
    if (in.next >= 0) ungetc(in.next, file);
    funlockfile(file);
    return result;
}

int sdk_vscanf(const char *fmt, va_list args) { return sdk_vfscanf(stdin, fmt, args); }

int sdk_sscanf(const char *s, const char *fmt, ...)
{
    va_list args;
    va_start(args, fmt);
    int result = sdk_vsscanf(s, fmt, args);
    va_end(args);
    return result;
}

int sdk_fscanf(FILE *file, const char *fmt, ...)
{
    va_list args;
    va_start(args, fmt);
    int result = sdk_vfscanf(file, fmt, args);
    va_end(args);
    return result;
}

int sdk_scanf(const char *fmt, ...)
{
    va_list args;
    va_start(args, fmt);
    int result = sdk_vscanf(fmt, args);
    va_end(args);
    return result;
}
