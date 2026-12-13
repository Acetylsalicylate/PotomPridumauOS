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
    puts("CXX OK");
    return 0;
}
