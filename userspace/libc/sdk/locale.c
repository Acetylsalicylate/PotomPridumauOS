/* The SDK has one locale: ASCII classification, UTF-8 text and a decimal
   point. No per-thread locale state or external locale database is needed. */
#define _GNU_SOURCE
#include <ctype.h>
#include <errno.h>
#include <locale.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <wctype.h>

static int builtin_locale;
static locale_t current = LC_GLOBAL_LOCALE;

locale_t newlocale(int mask, const char *name, locale_t base)
{
    if (mask & ~LC_ALL_MASK) { errno = EINVAL; return NULL; }
    if (*name && strcmp(name, "C") && strcmp(name, "POSIX") && strcmp(name, "C.UTF-8")) {
        errno = ENOENT;
        return NULL;
    }
    return (locale_t)&builtin_locale;
}

locale_t uselocale(locale_t locale)
{
    locale_t old = current;
    if (locale) current = locale;
    return old;
}

void freelocale(locale_t locale) {}
size_t __ctype_get_mb_cur_max(void) { return 4; }

int (toupper)(int c) { return c >= 'a' && c <= 'z' ? c - 32 : c; }
int (tolower)(int c) { return c >= 'A' && c <= 'Z' ? c + 32 : c; }
int (isascii)(int c) { return (unsigned)c < 128; }
int (toascii)(int c) { return c & 127; }
int (isblank)(int c) { return c == ' ' || c == '\t'; }
int (iscntrl)(int c) { return (unsigned)c < 32 || c == 127; }
int (isgraph)(int c) { return c > ' ' && c < 127; }
int (islower)(int c) { return c >= 'a' && c <= 'z'; }
int (isupper)(int c) { return c >= 'A' && c <= 'Z'; }
int (ispunct)(int c) { return (isgraph)(c) && !(isalnum)(c); }
int (isxdigit)(int c) { return (isdigit)(c) || ((tolower)(c) >= 'a' && (tolower)(c) <= 'f'); }
int (toupper_l)(int c, locale_t locale) { return (toupper)(c); }
int (tolower_l)(int c, locale_t locale) { return (tolower)(c); }
wint_t towupper_l(wint_t c, locale_t locale) { return c < 128 ? (wint_t)(toupper)(c) : c; }
wint_t towlower_l(wint_t c, locale_t locale) { return c < 128 ? (wint_t)(tolower)(c) : c; }
wint_t towupper(wint_t c) { return towupper_l(c, current); }
wint_t towlower(wint_t c) { return towlower_l(c, current); }

#define CLASSIFY(name) \
    int (isw##name)(wint_t c) { return c < 128 && is##name(c); } \
    int (is##name##_l)(int c, locale_t locale) { return (unsigned)c < 128 && is##name(c); } \
    int (isw##name##_l)(wint_t c, locale_t locale) { return (isw##name)(c); }
CLASSIFY(alnum)
CLASSIFY(alpha)
CLASSIFY(blank)
CLASSIFY(cntrl)
CLASSIFY(digit)
CLASSIFY(graph)
CLASSIFY(lower)
CLASSIFY(print)
CLASSIFY(punct)
CLASSIFY(space)
CLASSIFY(upper)
CLASSIFY(xdigit)

double strtod_l(const char *s, char **end, locale_t locale) { return strtod(s, end); }
float strtof_l(const char *s, char **end, locale_t locale) { return strtof(s, end); }
long double strtold_l(const char *s, char **end, locale_t locale) { return strtold(s, end); }
int strcoll_l(const char *a, const char *b, locale_t locale) { return strcmp(a, b); }
size_t strxfrm_l(char *out, const char *s, size_t n, locale_t locale)
{
    size_t length = strlen(s);
    if (n) memcpy(out, s, n > length ? length + 1 : n);
    return length;
}
size_t strxfrm(char *out, const char *s, size_t n) { return strxfrm_l(out, s, n, current); }
size_t strftime_l(char *s, size_t n, const char *fmt, const struct tm *t, locale_t locale)
{
    return strftime(s, n, fmt, t);
}
