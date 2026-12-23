#include <errno.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <wchar.h>

typedef struct { uint32_t value; unsigned char left, width; } Decoder;
_Static_assert(sizeof(Decoder) <= sizeof(mbstate_t), "UTF-8 decoder state");

size_t mbrtowc(wchar_t *out, const char *s, size_t n, mbstate_t *state)
{
    static mbstate_t internal;
    if (!state) state = &internal;
    if (!s) return mbrtowc(NULL, "", 1, state);
    Decoder d;
    memcpy(&d, state, sizeof d);
    size_t used = 0;
    while (used < n) {
        unsigned char c = s[used++];
        if (d.left) {
            if ((c & 0xc0) != 0x80) goto invalid;
            d.value = (d.value << 6) | (c & 63);
            --d.left;
        } else if (c < 0x80) {
            d.value = c;
        } else {
            if (c < 0xc2 || c > 0xf4) goto invalid;
            d.width = c < 0xe0 ? 2 : c < 0xf0 ? 3 : 4;
            d.left = d.width - 1;
            d.value = c & (0x7f >> d.width);
        }
        if (d.left) continue;
        if ((d.width == 3 && d.value < 0x800) || (d.width == 4 && d.value < 0x10000) ||
            (d.value >= 0xd800 && d.value <= 0xdfff) || d.value > 0x10ffff) goto invalid;
        memset(state, 0, sizeof *state);
        if (out) *out = (wchar_t)d.value;
        return d.value ? used : 0;
    }
    memcpy(state, &d, sizeof d);
    return (size_t)-2;
invalid:
    memset(state, 0, sizeof *state);
    errno = EILSEQ;
    return (size_t)-1;
}

size_t mbrlen(const char *s, size_t n, mbstate_t *state) { return mbrtowc(NULL, s, n, state); }

int mbsinit(const mbstate_t *state)
{
    if (!state) return 1;
    Decoder d;
    memcpy(&d, state, sizeof d);
    return !d.left;
}

int mbtowc(wchar_t *out, const char *s, size_t n)
{
    mbstate_t state = {0};
    size_t used = mbrtowc(out, s, n, &state);
    if (used == (size_t)-2) errno = EILSEQ;
    return used == (size_t)-1 || used == (size_t)-2 ? -1 : (int)used;
}

int mblen(const char *s, size_t n) { return mbtowc(NULL, s, n); }

size_t wcrtomb(char *s, wchar_t wc, mbstate_t *state)
{
    if (state) memset(state, 0, sizeof *state);
    if (!s) return 1;
    uint32_t c = wc;
    if (c > 0x10ffff || (c >= 0xd800 && c <= 0xdfff)) {
        errno = EILSEQ;
        return (size_t)-1;
    }
    unsigned n = c < 128 ? 1 : c < 0x800 ? 2 : c < 0x10000 ? 3 : 4;
    for (unsigned i = n - 1; i; --i) {
        s[i] = (char)(0x80 | (c & 63));
        c >>= 6;
    }
    s[0] = (char)(c | (n == 1 ? 0 : (0xff << (8 - n))));
    return n;
}

size_t mbsnrtowcs(wchar_t *out, const char **src, size_t bytes, size_t len, mbstate_t *state)
{
    static mbstate_t internal;
    if (!state) state = &internal;
    mbstate_t copy = *state;
    if (!out) state = &copy;
    const char *p = *src;
    size_t count = 0;
    while (bytes && (!out || count < len)) {
        size_t used = mbrtowc(out ? out + count : NULL, p, bytes, state);
        if (!used) { p = NULL; break; }
        if (used == (size_t)-1) { count = used; break; }
        if (used == (size_t)-2) { p += bytes; break; }
        p += used;
        bytes -= used;
        ++count;
    }
    if (out) *src = p;
    return count;
}

size_t mbsrtowcs(wchar_t *out, const char **src, size_t n, mbstate_t *state)
{
    return mbsnrtowcs(out, src, SIZE_MAX, n, state);
}

size_t mbstowcs(wchar_t *out, const char *s, size_t n)
{
    mbstate_t state = {0};
    return mbsrtowcs(out, &s, n, &state);
}

size_t wcsnrtombs(char *out, const wchar_t **src, size_t chars, size_t len, mbstate_t *state)
{
    const wchar_t *p = *src;
    size_t count = 0;
    while (chars-- && (!out || count < len)) {
        char bytes[4];
        size_t used = wcrtomb(bytes, *p, NULL);
        if (used == (size_t)-1) { count = used; break; }
        if (out) {
            if (used > len - count) break;
            memcpy(out + count, bytes, used);
        }
        if (!*p) { p = NULL; break; }
        count += used;
        ++p;
    }
    if (out) *src = p;
    return count;
}

size_t wcsrtombs(char *out, const wchar_t **src, size_t n, mbstate_t *state)
{
    return wcsnrtombs(out, src, SIZE_MAX, n, state);
}

int wctomb(char *out, wchar_t c)
{
    if (!out) return 0;
    size_t n = wcrtomb(out, c, NULL);
    return n == (size_t)-1 ? -1 : (int)n;
}

size_t wcstombs(char *out, const wchar_t *s, size_t n)
{
    return wcsrtombs(out, &s, n, NULL);
}

size_t wcslen(const wchar_t *p)
{
    const wchar_t *start = p;
    while (*p) ++p;
    return p - start;
}

wchar_t *wmemcpy(wchar_t *out, const wchar_t *src, size_t n)
{
    return memcpy(out, src, n * sizeof *out);
}

wchar_t *wmemmove(wchar_t *out, const wchar_t *src, size_t n)
{
    return memmove(out, src, n * sizeof *out);
}

wchar_t *wmemset(wchar_t *out, wchar_t c, size_t n)
{
    for (size_t i = 0; i < n; ++i) out[i] = c;
    return out;
}

wchar_t *wcscpy(wchar_t *out, const wchar_t *s) { return wmemcpy(out, s, wcslen(s) + 1); }
wchar_t *wcscat(wchar_t *out, const wchar_t *s) { wcscpy(out + wcslen(out), s); return out; }

int wcsncmp(const wchar_t *a, const wchar_t *b, size_t n)
{
    while (n--) {
        if (*a != *b) return *a < *b ? -1 : 1;
        if (!*a) break;
        ++a; ++b;
    }
    return 0;
}

int wcscmp(const wchar_t *a, const wchar_t *b) { return wcsncmp(a, b, SIZE_MAX); }

wchar_t *wmemchr(const wchar_t *p, wchar_t c, size_t n)
{
    while (n--) { if (*p == c) return (wchar_t *)p; ++p; }
    return NULL;
}

int wmemcmp(const wchar_t *a, const wchar_t *b, size_t n)
{
    while (n--) {
        if (*a != *b) return *a < *b ? -1 : 1;
        ++a; ++b;
    }
    return 0;
}

wint_t btowc(int c) { return (unsigned)c < 128 ? (wint_t)c : WEOF; }
int wctob(wint_t c) { return c < 128 ? (int)c : EOF; }
wint_t ungetwc(wint_t c, FILE *file) { return btowc(ungetc(wctob(c), file)); }
wint_t getwc(FILE *file)
{
    mbstate_t state = {0};
    wchar_t wc;
    for (;;) {
        int ch = fgetc(file);
        if (ch == EOF) return WEOF;
        char byte = (char)ch;
        size_t n = mbrtowc(&wc, &byte, 1, &state);
        if (n == (size_t)-1) return WEOF;
        if (n != (size_t)-2) return wc;
    }
}

wint_t fputwc(wchar_t wc, FILE *file)
{
    char bytes[4];
    size_t n = wcrtomb(bytes, wc, NULL);
    return n != (size_t)-1 && fwrite(bytes, 1, n, file) == n ? (wint_t)wc : WEOF;
}

wint_t fgetwc(FILE *file) { return getwc(file); }
wint_t getwchar(void) { return getwc(stdin); }
wint_t putwc(wchar_t wc, FILE *file) { return fputwc(wc, file); }
wint_t putwchar(wchar_t wc) { return fputwc(wc, stdout); }
