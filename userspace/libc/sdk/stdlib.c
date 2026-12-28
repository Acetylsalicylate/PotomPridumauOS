/* ISO C utilities for the LP64 userspace ABI. */
#include <errno.h>
#include <inttypes.h>
#include <stdlib.h>
#include <string.h>

long atol(const char *s) { return strtol(s, NULL, 10); }
long long atoll(const char *s) { return strtoll(s, NULL, 10); }
double atof(const char *s) { return strtod(s, NULL); }
long labs(long x) { return x < 0 ? -x : x; }
long long llabs(long long x) { return x < 0 ? -x : x; }
intmax_t imaxabs(intmax_t x) { return x < 0 ? -x : x; }

div_t div(int a, int b) { return (div_t){a / b, a % b}; }
ldiv_t ldiv(long a, long b) { return (ldiv_t){a / b, a % b}; }
lldiv_t lldiv(long long a, long long b) { return (lldiv_t){a / b, a % b}; }
imaxdiv_t imaxdiv(intmax_t a, intmax_t b) { return (imaxdiv_t){a / b, a % b}; }
intmax_t strtoimax(const char *s, char **end, int base) { return strtol(s, end, base); }
uintmax_t strtoumax(const char *s, char **end, int base) { return strtoul(s, end, base); }

void *bsearch(const void *key, const void *base, size_t count, size_t width,
              int (*compare)(const void *, const void *))
{
    const unsigned char *start = base;
    while (count) {
        size_t middle = count / 2;
        const unsigned char *p = start + middle * width;
        int order = compare(key, p);
        if (order == 0) return (void *)p;
        if (order < 0) count = middle;
        else {
            start = p + width;
            count -= middle + 1;
        }
    }
    return NULL;
}

char *strncat(char *out, const char *s, size_t n)
{
    char *end = out + strlen(out);
    size_t length = strnlen(s, n);
    memcpy(end, s, length);
    end[length] = 0;
    return out;
}

char *strtok_r(char *s, const char *delimiters, char **next)
{
    if (!s) s = *next;
    s += strspn(s, delimiters);
    *next = s + strcspn(s, delimiters);
    if (**next) *(*next)++ = 0;
    return *s ? s : NULL;
}

// The guest exposes program execution through potom_run, without a
// command interpreter that accepts a shell expression.
int system(const char *command)
{
    if (!command) return 0;
    errno = ENOSYS;
    return -1;
}

// Values of FP_* in the guest musl headers, independent of host libc.
int __fpclassify(double x)
{
    return __builtin_fpclassify(0, 1, 4, 3, 2, x);
}
