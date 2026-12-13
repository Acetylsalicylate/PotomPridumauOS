#include <algorithm>
#include <chrono>
#include <expected>
#include <format>
#include <filesystem>
#include <optional>
#include <string>
#include <unordered_map>
#include <vector>
#include <cstdio>
#include <sys/mman.h>
#include <platform.h>

static bool check_memory() {
    constexpr size_t page = 4096, size = 512UL << 20;
    constexpr int flags = MAP_PRIVATE | MAP_ANONYMOUS;
    auto map = [](size_t n, int prot = PROT_READ | PROT_WRITE) {
        return static_cast<char *>(mmap(nullptr, n, prot, flags, -1, 0));
    };
    // Larger than the test VM. Kernel copy-out is the first access.
    auto p = map(size);
    if (p == MAP_FAILED || potom_getcwd(p, page) < 0 || p[0] != '/')
        return false;
    volatile char *bytes = p;
    bytes[page] = 17;
    bytes[size - 1] = 42;
    if (munmap(p + 1, page) != -1 || munmap(p, 0) != -1 || munmap(p + page, 1) ||
        potom_getcwd(p + page, page) != -14 || map(page) != p + page || bytes[page] ||
        bytes[size - 1] != 42 || bytes[0] != '/')
        return false;
    if (munmap(p, size) || map(0) != MAP_FAILED || map(SIZE_MAX) != MAP_FAILED ||
        map(page, PROT_EXEC) != MAP_FAILED || munmap(reinterpret_cast<void *>(0x8000000000UL), page) != -1)
        return false;
    auto ro = map(page, PROT_READ);
    if (ro == MAP_FAILED || potom_getcwd(ro, page) != -14 || *static_cast<volatile char *>(ro) ||
        munmap(ro, page))
        return false;
    volatile char stack[512 * 1024];
    for (size_t i = 0; i < sizeof stack; i += page)
        stack[i] = 7;
    struct alignas(256) Aligned {
        int value;
    };
    std::vector<Aligned> aligned(10);
    if (reinterpret_cast<uintptr_t>(aligned.data()) % 256)
        return false;
    char *regions[512];
    for (auto &r : regions)
        if ((r = map(page)) == MAP_FAILED)
            return false;
    for (auto r : regions)
        if (munmap(r, page))
            return false;
    std::vector<unsigned char> large(3 << 20, 5);
    return large.back() == 5 && stack[0] == 7;
}
static std::string banner("Potom C++23 runtime");
struct Cleanup {
    ~Cleanup() { puts("CXX fini"); }
};
static Cleanup cleanup;
int main() {
    std::vector<int> v{9, 2, 4};
    std::sort(v.begin(), v.end());
    std::unordered_map<int, std::string> names{{2, banner}};
    std::optional<int> key = v.front();
    std::expected<std::string, int> value = names[*key];
    if (*value != "Potom C++23 runtime")
        return 1;
    static auto label = std::format("CXX {} {:.1f}", 23, 1.5);
    if (label != "CXX 23 1.5")
        return 2;
    namespace fs = std::filesystem;
    std::error_code ec;
    auto path = fs::path("/bin") / "cxx-check";
    if (!fs::is_regular_file(path, ec) || ec || !fs::file_size(path, ec) || ec)
        return 3;
    if (fs::current_path(ec).empty() || ec || fs::exists("/no-such-test-file", ec) || ec)
        return 4;
    if (!check_memory())
        return 5;
    puts("MMAP OK");
    puts("CXX OK");
    return 0;
}
