/* Compile and run in the guest, using only public headers from Postman. */
#define _POSIX_C_SOURCE 200809L
#include <errno.h>
#include <math.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <wchar.h>
#include <wctype.h>

#define CHECK(test) do { if (!(test)) { fprintf(stderr, "C SDK line %d: %s\n", __LINE__, #test); return 1; } } while (0)

static int compare(const void *a, const void *b) {
    return *(const int *)a - *(const int *)b;
}

static int completed;
static void finish(void) {
    if (completed != 42) _Exit(2);
    puts("C SDK OK");
}
static void mark(void) { completed *= 7; }

int main(void) {
    CHECK(!atexit(finish) && !atexit(mark));
    int values[] = {2, 3, 5, 7, 11}, key = 7;
    CHECK(bsearch(&key, values, 5, sizeof(int), compare) == values + 3);
    key = 1;
    CHECK(!bsearch(&key, values, 5, sizeof(int), compare));
    CHECK(atol("42") == 42 && atof("2.5") == 2.5 && div(-13, 6).rem == -1);
    void *p = aligned_alloc(4096, 8192);
    CHECK(p && (uintptr_t)p % 4096 == 0);
    memset(p, 7, 8192);
    p = realloc(p, 16384);
    CHECK(p && ((unsigned char *)p)[8191] == 7);
    free(p);
    CHECK(posix_memalign(&p, 3, 24) == EINVAL);
    CHECK(!posix_memalign(&p, 64, 17) && (uintptr_t)p % 64 == 0);
    free(p);

    FILE *f = fopen("numbers.txt", "w+");
    CHECK(f && fprintf(f, "%d %.2f! abcdef\n", -42, 3.25) > 0);
    rewind(f);
    int n, pos;
    double x;
    CHECK(fscanf(f, "%d %lf%n", &n, &x, &pos) == 2);
    CHECK(n == -42 && x == 3.25 && pos == 8 && getc(f) == '!');
    char text[8];
    CHECK(fscanf(f, " %3[a-z]", text) == 1 && !strcmp(text, "abc"));
    CHECK(fscanf(f, "%7s", text) == 1 && !strcmp(text, "def"));
    CHECK(fscanf(f, "%d", &n) == EOF && feof(f));
    CHECK(fclose(f) == 0 && remove("numbers.txt") == 0);
    signed char a;
    unsigned short b;
    long long c;
    CHECK(sscanf("-5 0x2a 888 % 9", "%hhd %hx %*d %% %lld", &a, &b, &c) == 3);
    CHECK(a == -5 && b == 42 && c == 9);

    volatile float v = 9.0f;
    CHECK(sqrtf(v) == 3.0f && fabsf(sinf(v) - 0.4121185f) < 0.00001f);
    CHECK(fabs(pow(x, 2.0) - 10.5625) < 0.00001);
    mbstate_t state = {0};
    wchar_t wc;
    CHECK(mbrtowc(&wc, "\xd0", 1, &state) == (size_t)-2);
    CHECK(!mbsinit(&state));
    CHECK(mbrtowc(&wc, "\x96", 1, &state) == 1 && wc == 0x416);
    CHECK(mbsinit(&state));
    wchar_t wide[4];
    CHECK(mbstowcs(wide, "A\xd0\x96", 4) == 2 && wide[1] == wc && !wide[2]);
    CHECK(wcstombs(text, wide, sizeof text) == 3 && !strcmp(text, "A\xd0\x96"));
    CHECK(iswalpha(wide[0]) && towlower(wide[0]) == L'a');
    CHECK(mbstowcs(wide, "\xed\xa0\x80", 4) == (size_t)-1 && errno == EILSEQ);
    time_t stamp = -1;
    struct tm utc;
    CHECK(gmtime_r(&stamp, &utc) && utc.tm_year == 69 && utc.tm_mon == 11);
    CHECK(utc.tm_mday == 31 && utc.tm_yday == 364 && utc.tm_wday == 3);
    completed = 6;
    return 0;
}
