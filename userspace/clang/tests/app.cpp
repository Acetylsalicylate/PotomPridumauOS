#include <algorithm>
#include <expected>
#include <filesystem>
#include <fstream>
#include <functional>
#include <iostream>
#include <numeric>
#include <string>
#include <vector>

namespace fs = std::filesystem;

template<class T>
std::expected<T, std::string> product(const std::vector<T>& values) {
    if (values.empty()) return std::unexpected("empty");
    return std::accumulate(values.begin(), values.end(), T(1), std::multiplies<T>());
}

int main() {
    std::vector<int> values{7, 6};
    std::sort(values.begin(), values.end());
    auto result = product(values);
    if (!result || values.front() != 6) return 1;

    std::error_code ec;
    fs::path dir = "cxx-test";
    if (!fs::create_directory(dir, ec)) return 2;
    {
        std::ofstream file(dir / "value");
        if (!(file << "result " << *result << '\n')) return 3;
    }
    fs::rename(dir / "value", dir / "out", ec);
    if (ec || fs::file_size(dir / "out", ec) != 10) return 4;
    unsigned entries = 0;
    for (auto &item : fs::directory_iterator(dir, ec))
        if (item.is_regular_file(ec)) ++entries;
    if (ec || entries != 1) return 5;
    std::string name;
    int value;
    {
        std::ifstream in(dir / "out");
        if (!(in >> name >> value) || name != "result" || value != 42) return 6;
    }
    if (!fs::remove(dir / "out", ec)) return 7;
    // Multiple clusters of long names. Deleting earlier siblings must
    // not change the position of a live directory iterator.
    if (!fs::create_directory(dir / "nested", ec)) return 8;
    for (unsigned i = 0; i < 25; ++i) {
        auto name = "sample-with-a-long-filename-" + std::to_string(i);
        std::ofstream file(dir / "nested" / name);
        if (!(file << i)) return 9;
    }
    if (fs::remove_all(dir, ec) != 27 || ec) return 10;
    std::cout << "Native C++ " << value << std::endl;
}
