// Bind the libc++ filesystem operations used by the desktop to the common C ABI.
#include <filesystem>
#include <cstdlib>

#include <platform.h>

_LIBCPP_BEGIN_NAMESPACE_FILESYSTEM
namespace {
constexpr long directory_bit = 1L << 32;
void report(error_code *ec, long result) {
    if (result >= 0) {
        if (ec)
            ec->clear();
    } else if (ec) {
        ec->assign(int(-result), generic_category());
    } else {
        // Throwing overloads cannot unwind in the freestanding profile.
        abort();
    }
}
} // namespace
path __current_path(error_code *ec) {
    char bytes[4096];
    long n = potom_getcwd(bytes, sizeof bytes);
    report(ec, n);
    return n < 0 ? path{} : path(string(bytes, size_t(n)));
}
void __current_path(const path &p, error_code *ec) { report(ec, potom_chdir(p.c_str(), p.native().size())); }
file_status __status(const path &p, error_code *ec) {
    long attr = potom_stat(p.c_str(), p.native().size());
    if (attr == -2 || attr == -20) {
        if (ec)
            report(ec, attr);
        return file_status(file_type::not_found);
    }
    report(ec, attr);
    if (attr < 0)
        return file_status{};
    return file_status(attr & directory_bit ? file_type::directory : file_type::regular);
}
uintmax_t __file_size(const path &p, error_code *ec) {
    long attr = potom_stat(p.c_str(), p.native().size());
    if (attr >= 0 && (attr & directory_bit))
        attr = -21;
    report(ec, attr);
    return attr < 0 ? uintmax_t(-1) : uint32_t(attr);
}
_LIBCPP_END_NAMESPACE_FILESYSTEM
