#include <stdio.h>
#include <time.h>

int setvbuf(FILE *stream, char *buffer, int mode, size_t size)
{
    (void)stream;
    (void)buffer;
    (void)size;
    return mode == _IONBF ? 0 : -1;
}

/* Inverse of localtime_r in devtools/compat.c. March starts the year
   so that a leap day always falls at the end of a 400-year cycle's year. */
time_t mktime(struct tm *t)
{
    time_t month = (time_t)t->tm_mon - 2;
    time_t carry = (month >= 0 ? month : month - 11) / 12;
    month -= carry * 12;
    time_t year = (time_t)t->tm_year + 1900 + carry;
    time_t era = (year >= 0 ? year : year - 399) / 400;
    year -= era * 400;
    time_t days = era * 146097 + year * 365 + year / 4 - year / 100
                + (153 * month + 2) / 5 + t->tm_mday - 1 - 719468;
    time_t value = ((days * 24 + t->tm_hour) * 60 + t->tm_min) * 60 + t->tm_sec;
    return localtime_r(&value, t) ? value : (time_t)-1;
}
