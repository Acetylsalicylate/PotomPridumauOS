#include "platform.h"

#include <ctype.h>
#include <errno.h>
#include <libgen.h>
#include <limits.h>
#include <sys/resource.h>
#include <locale.h>
#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <unistd.h>

size_t strspn(const char *text, const char *accept)
{
    const char *start = text;
    while (*text && strchr(accept, *text)) ++text;
    return text - start;
}

char *strpbrk(const char *text, const char *accept)
{
    while (*text && !strchr(accept, *text)) ++text;
    return *text ? (char *)text : NULL;
}

int strcoll(const char *left, const char *right) { return strcmp(left, right); }

struct lconv *localeconv(void)
{
    static struct lconv locale = { .decimal_point = ".", .thousands_sep = "", .grouping = "" };
    return &locale;
}

clock_t clock(void) { return (clock_t)(potom_nanos() / (1000000000 / CLOCKS_PER_SEC)); }

static int ascii_lower(int ch) { return ch >= 'A' && ch <= 'Z' ? ch + ('a' - 'A') : ch; }
static int decimal_digit(int ch) { return ch >= '0' && ch <= '9'; }
static int ascii_space(int ch) { return ch == ' ' || (ch >= '\t' && ch <= '\r'); }

const unsigned short **__ctype_b_loc(void)
{
    static unsigned short table[384];
    static const unsigned short *base = table + 128;
    static int initialized;
    if (!initialized) {
        for (int ch = 0; ch < 128; ++ch) {
            int lower = ch >= 'a' && ch <= 'z';
            int upper = ch >= 'A' && ch <= 'Z';
            int digit = decimal_digit(ch);
            int print = ch >= 32 && ch < 127;
            int graph = ch > 32 && ch < 127;
            table[128 + ch] = (lower ? _ISlower : 0) | (upper ? _ISupper : 0)
                | (lower || upper ? _ISalpha : 0) | (digit ? _ISdigit : 0)
                | (lower || upper || digit ? _ISalnum : 0)
                | (digit || (ascii_lower(ch) >= 'a' && ascii_lower(ch) <= 'f') ? _ISxdigit : 0)
                | (print ? _ISprint : 0) | (graph ? _ISgraph : 0)
                | (graph && !(lower || upper || digit) ? _ISpunct : 0)
                | (ascii_space(ch) ? _ISspace : 0)
                | (ch == ' ' || ch == '\t' ? _ISblank : 0)
                | (ch < 32 || ch == 127 ? _IScntrl : 0);
        }
        initialized = 1;
    }
    return &base;
}

const int **__ctype_tolower_loc(void)
{
    static int table[384];
    static const int *base = table + 128;
    static int initialized;
    if (!initialized) {
        for (int ch = -128; ch < 256; ++ch) table[128 + ch] = ascii_lower(ch);
        initialized = 1;
    }
    return &base;
}

static int digit_value(int byte)
{
    if (decimal_digit(byte)) return byte - '0';
    byte = ascii_lower(byte);
    return byte >= 'a' && byte <= 'z' ? byte - 'a' + 10 : -1;
}

unsigned long strtoul(const char *text, char **end, int base)
{
    const char *start = text;
    if (end) *end = (char *)start;
    if (base && (base < 2 || base > 36)) { errno = EINVAL; return 0; }
    while (ascii_space(*text)) ++text;
    int negative = *text == '-';
    if (*text == '+' || negative) ++text;
    if ((base == 0 || base == 16) && text[0] == '0' && ascii_lower(text[1]) == 'x'
        && digit_value(text[2]) >= 0 && digit_value(text[2]) < 16) {
        base = 16;
        text += 2;
    }
    if (!base) base = *text == '0' ? 8 : 10;
    unsigned long value = 0;
    int overflow = 0;
    for (int digit; (digit = digit_value(*text)) >= 0 && digit < base; ++text) {
        if (value > (ULONG_MAX - (unsigned)digit) / (unsigned)base) {
            overflow = 1;
        } else {
            value = value * (unsigned)base + (unsigned)digit;
        }
        if (end) *end = (char *)text + 1;
    }
    if (overflow) { errno = ERANGE; return ULONG_MAX; }
    return negative ? 0UL - value : value;
}

long __isoc23_strtol(const char *text, char **end, int base) { return strtol(text, end, base); }
unsigned long __isoc23_strtoul(const char *text, char **end, int base) { return strtoul(text, end, base); }
unsigned long long __isoc23_strtoull(const char *text, char **end, int base) { return strtoul(text, end, base); }
unsigned long long strtoull(const char *text, char **end, int base) { return strtoul(text, end, base); }

extern double potom_parse_decimal(const char *bytes, size_t length);

long double ldexpl(long double x, int exponent)
{
    if (exponent < -32768) exponent = -32768;
    if (exponent > 32768) exponent = 32768;
    long double result;
    __asm__("fscale" : "=t"(result) : "0"(x), "u"((long double)exponent));
    return result;
}

long double strtold(const char *text, char **end)
{
    const char *start = text;
    while (ascii_space(*text)) ++text;
    const char *number = text;
    int negative = *text == '-';
    if (*text == '+' || negative) ++text;
    const char *digits = text;
    int hex = text[0] == '0' && ascii_lower(text[1]) == 'x';
    int any = 0;
    int fraction = 0;
    int point = 0;
    long double value = 0;
    if (hex) text += 2;
    int base = hex ? 16 : 10;
    for (;;) {
        if (*text == '.' && !point) { point = 1; ++text; continue; }
        int digit = digit_value(*text);
        if (digit < 0 || digit >= base) break;
        any = 1;
        if (hex) {
            value = value * 16 + digit;
            if (point && fraction < 32768) fraction += 4;
        }
        ++text;
    }
    if (!any) {
        if (hex && *digits == '0') {
            if (end) *end = (char *)digits + 1;
            return negative ? -0.0L : 0.0L;
        }
        if (end) *end = (char *)start;
        return 0;
    }
    int exponent = 0;
    if (ascii_lower(*text) == (hex ? 'p' : 'e')) {
        const char *p = text + 1;
        int minus = *p == '-';
        if (*p == '+' || minus) ++p;
        if (decimal_digit(*p)) {
            do {
                if (exponent < 32768) exponent = exponent * 10 + (*p - '0');
                ++p;
            } while (decimal_digit(*p));
            if (minus) exponent = -exponent;
            text = p;
        }
    }
    if (end) *end = (char *)text;
    if (!hex) return potom_parse_decimal(number, text - number);
    return ldexpl(negative ? -value : value, exponent - fraction);
}

double strtod(const char *text, char **end) { return strtold(text, end); }
float strtof(const char *text, char **end) { return strtold(text, end); }

static char *path_result(int64_t result, char *out, size_t capacity, int owned)
{
    if (result < 0 || (uint64_t)result >= capacity) {
        errno = result < 0 ? -result : ERANGE;
        if (owned) free(out);
        return NULL;
    }
    out[result] = 0;
    return out;
}

char *getcwd(char *out, size_t size)
{
    int owned = out == NULL;
    if (owned) {
        if (!size) size = 4097;
        out = malloc(size);
        if (!out) { errno = ENOMEM; return NULL; }
    }
    return path_result(potom_getcwd(out, size), out, size, owned);
}

char *realpath(const char *path, char *out)
{
    int owned = out == NULL;
    if (owned) {
        out = malloc(PATH_MAX);
        if (!out) { errno = ENOMEM; return NULL; }
    }
    return path_result(potom_canonicalize(path, strlen(path), out, PATH_MAX), out, PATH_MAX, owned);
}

int unlink(const char *path)
{
    int64_t status = potom_unlink(path, strlen(path));
    if (status < 0) { errno = -status; return -1; }
    return 0;
}

static void swap_bytes(char *a, char *b, size_t length)
{
    for (size_t i = 0; i < length; ++i) {
        char old = a[i];
        a[i] = b[i];
        b[i] = old;
    }
}

static void sift_down(char *array, size_t root, size_t count, size_t size,
                      int (*compare)(const void *, const void *))
{
    while (root < count / 2) {
        size_t child = root * 2 + 1;
        if (child + 1 < count && compare(array + child * size, array + (child + 1) * size) < 0)
            ++child;
        if (compare(array + root * size, array + child * size) >= 0) return;
        swap_bytes(array + root * size, array + child * size, size);
        root = child;
    }
}

void qsort(void *data, size_t count, size_t size, int (*compare)(const void *, const void *))
{
    char *array = data;
    for (size_t i = count / 2; i; --i) sift_down(array, i - 1, count, size, compare);
    while (count > 1) {
        --count;
        swap_bytes(array, array + count * size, size);
        sift_down(array, 0, count, size, compare);
    }
}

struct tm *localtime(const time_t *time)
{
    static struct tm result;
    return localtime_r(time, &result);
}

struct tm *localtime_r(const time_t *time, struct tm *result)
{
    time_t days = *time / 86400;
    int seconds = *time % 86400;
    if (seconds < 0) { seconds += 86400; --days; }
    // Convert days since the Unix epoch to a Gregorian calendar date. The
    // guest has no timezone configuration, so compiler timestamps use UTC.
    time_t date = days + 719468;
    time_t era = (date >= 0 ? date : date - 146096) / 146097;
    unsigned day = date - era * 146097;
    unsigned year = (day - day / 1460 + day / 36524 - day / 146096) / 365;
    unsigned ordinal = day - (365 * year + year / 4 - year / 100);
    unsigned month = (5 * ordinal + 2) / 153;
    time_t calendar_year = year + era * 400 + (month >= 10);
    if (calendar_year - 1900 < INT_MIN || calendar_year - 1900 > INT_MAX) {
        errno = EOVERFLOW;
        return NULL;
    }
    int leap = calendar_year % 4 == 0 &&
               (calendar_year % 100 != 0 || calendar_year % 400 == 0);
    *result = (struct tm){
        .tm_year = calendar_year - 1900,
        .tm_mon = month < 10 ? month + 2 : month - 10,
        .tm_mday = ordinal - (153 * month + 2) / 5 + 1,
        .tm_hour = seconds / 3600, .tm_min = seconds / 60 % 60, .tm_sec = seconds % 60,
        .tm_wday = ((days + 4) % 7 + 7) % 7,
        .tm_yday = month < 10 ? ordinal + 59 + leap : ordinal - 306,
        .tm_zone = "UTC",
    };
    return result;
}

_Noreturn void __assert_fail(const char *test, const char *file, unsigned line, const char *function)
{
    fprintf(stderr, "%s:%u: %s: assertion failed: %s\n", file, line, function, test);
    abort();
}

int getrusage(__rusage_who_t who, struct rusage *usage)
{
    memset(usage, 0, sizeof *usage);
    errno = ENOSYS;
    return -1;
}

static char *trim_path(char *path)
{
    if (!path || !*path) return NULL;
    size_t n = strlen(path);
    while (n > 1 && path[n - 1] == '/') path[--n] = 0;
    return strrchr(path, '/');
}

char *basename(char *path)
{
    char *slash = trim_path(path);
    if (!path || !*path) return ".";
    return slash && slash[1] ? slash + 1 : path;
}

char *dirname(char *path)
{
    char *slash = trim_path(path);
    if (!slash) return ".";
    while (slash > path && slash[-1] == '/') --slash;
    slash[slash == path] = 0;
    return path;
}

char *asctime_r(const struct tm *t, char *out)
{
    static const char months[] = "JanFebMarAprMayJunJulAugSepOctNovDec";
    static const char days[] = "SunMonTueWedThuFriSat";
    if ((unsigned)t->tm_mon > 11 || (unsigned)t->tm_wday > 6 ||
        t->tm_year < -1900 || t->tm_year > 8099) {
        errno = EOVERFLOW;
        return NULL;
    }
    snprintf(out, 26, "%.3s %.3s %2d %02d:%02d:%02d %04d\n", days + t->tm_wday * 3,
             months + t->tm_mon * 3, t->tm_mday, t->tm_hour, t->tm_min,
             t->tm_sec, t->tm_year + 1900);
    return out;
}

char *ctime_r(const time_t *value, char *out)
{
    struct tm *t = localtime(value);
    return t ? asctime_r(t, out) : NULL;
}
