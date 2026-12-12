#include <stdio.h>
#include <string.h>
#include <stdlib.h>
#include <limits.h>

static int number(char *s, long *n) {
    char *end;
    *n = strtol(s, &end, 10);
    return end != s && !*end && *n >= INT_MIN && *n <= INT_MAX;
}

int main(int argc, char **argv) {
    long a, b, result;
    if (argc != 4 || !number(argv[1], &a) || !number(argv[3], &b)
        || strlen(argv[2]) != 1 || !strchr("+-*/%", argv[2][0])) {
        puts("Usage: calc INT32 [+ - * / %] INT32");
        return 1;
    }
    switch (argv[2][0]) {
    case '+': result = a + b; break;
    case '-': result = a - b; break;
    case '*': result = a * b; break;
    default:
        if (!b) { puts("Division by zero"); return 1; }
        result = argv[2][0] == '/' ? a / b : a % b;
    }
    printf("%ld\n", result);
    return 0;
}
