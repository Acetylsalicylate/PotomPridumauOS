#!/bin/bash
set -euo pipefail
dir=$(mktemp -d)
trap 'rm -rf -- "$dir"' EXIT
cc=(bash tools/potom-clang)
cat > "$dir/main.c" <<'EOF'
#include <stdio.h>
#ifndef EXPECTED
#error missing define
#endif
int main(void) { return puts("hello") < 0 ? 1 : EXPECTED; }
EOF
"${cc[@]}" -std=c17 -DEXPECTED=0 -c "$dir/main.c" -o "$dir/main.o"
"${cc[@]}" "$dir/main.o" -o "$dir/c"
"${cc[@]}" -std=c++23 userspace/libcxx/check.cpp -o "$dir/cxx"
for elf in "$dir/c" "$dir/cxx"; do
    readelf -lW "$elf" | awk '
        $1 == "LOAD" { count++ }
        $1 == "LOAD" && count == 1 && $3 != "0x0000008000000000" { bad=1 }
        $1 == "INTERP" || $1 == "DYNAMIC" || /RWE/ { bad=1 }
        END { exit bad || count != 3 }'
    nm -u "$elf" | awk '$1 == "U" { exit 1 }'
done
if "${cc[@]}" -fsyntax-only "$dir/main.c" 2>"$dir/error"; then
    exit 1
fi
grep -q "error: missing define" "$dir/error"
echo "Clang C17 and C++23 cross-compilation passed"
