#include <stdio.h>

template<int N>
constexpr int product(int value) { return N * value; }

int main() {
    int value;
    printf("Enter a number\n");
    if (scanf("%d", &value) != 1) return 1;
    auto file = fopen("gui-ok", "w");
    if (!file) return 2;
    fprintf(file, "Desktop C++ %d", product<7>(value));
    if (fclose(file)) return 3;
    printf("Desktop C++ %d\n", product<7>(value));
}
