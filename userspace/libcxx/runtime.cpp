#include <chrono>
#include <cstdlib>
#include <cstdint>
#include <new>
#include <__verbose_abort>
#include <exception>

#include <platform.h>

namespace std::chrono {
steady_clock::time_point steady_clock::now() noexcept { return time_point(nanoseconds(potom_nanos())); }
system_clock::time_point system_clock::now() noexcept { return time_point(seconds(potom_epoch())); }
time_t system_clock::to_time_t(const time_point &value) noexcept {
    return duration_cast<seconds>(value.time_since_epoch()).count();
}
system_clock::time_point system_clock::from_time_t(time_t value) noexcept {
    return time_point(seconds(value));
}
} // namespace std::chrono

void *operator new(size_t size) {
    if (auto p = malloc(size ? size : 1))
        return p;
    abort();
}
void *operator new[](size_t n) { return ::operator new(n); }
void operator delete(void *p) noexcept { free(p); }
void operator delete[](void *p) noexcept { free(p); }
void operator delete(void *p, size_t) noexcept { free(p); }
void operator delete[](void *p, size_t) noexcept { free(p); }
void *operator new(size_t size, const std::nothrow_t &) noexcept { return malloc(size ? size : 1); }
void *operator new[](size_t size, const std::nothrow_t &tag) noexcept { return ::operator new(size, tag); }
void operator delete(void *p, const std::nothrow_t &) noexcept { free(p); }
void operator delete[](void *p, const std::nothrow_t &) noexcept { free(p); }

// This runtime is built without stack unwinding or C++ exceptions.
namespace std {
const nothrow_t nothrow{};
// Deferred futures contain a null exception_ptr even with exceptions off.
exception_ptr::~exception_ptr() noexcept = default;
bool uncaught_exception() noexcept { return false; }
int uncaught_exceptions() noexcept { return 0; }
void __throw_bad_alloc() { abort(); }
void terminate() noexcept { abort(); }
}

// The compact C++ profile does not enable POSIX declarations in stdlib.h.
extern "C" int posix_memalign(void **, size_t, size_t);

void *operator new(size_t size, std::align_val_t alignment, const std::nothrow_t &) noexcept {
    size_t a = static_cast<size_t>(alignment);
    if (!a || (a & (a - 1))) return nullptr;
    if (a < alignof(void *))
        a = alignof(void *);
    void *p;
    return ::posix_memalign(&p, a, size ? size : 1) == 0 ? p : nullptr;
}
void *operator new[](size_t n, std::align_val_t a, const std::nothrow_t &tag) noexcept {
    return ::operator new(n, a, tag);
}
void *operator new(size_t size, std::align_val_t alignment) {
    if (void *p = ::operator new(size, alignment, std::nothrow)) return p;
    abort();
}
void *operator new[](size_t n, std::align_val_t a) { return ::operator new(n, a); }
void operator delete(void *p, std::align_val_t) noexcept { free(p); }
void operator delete[](void *p, std::align_val_t a) noexcept { ::operator delete(p, a); }
void operator delete(void *p, size_t, std::align_val_t a) noexcept { ::operator delete(p, a); }
void operator delete[](void *p, size_t, std::align_val_t a) noexcept { ::operator delete(p, a); }
void operator delete(void *p, std::align_val_t a, const std::nothrow_t &) noexcept { ::operator delete(p, a); }
void operator delete[](void *p, std::align_val_t a, const std::nothrow_t &) noexcept { ::operator delete(p, a); }

_LIBCPP_BEGIN_NAMESPACE_STD
void __libcpp_verbose_abort(char const *, ...) { abort(); }
_LIBCPP_END_NAMESPACE_STD

extern "C" {
void *__dso_handle = &__dso_handle;
void __cxa_pure_virtual() { abort(); }
// Single-threaded static initialization. Detect recursive entry.
int __cxa_guard_acquire(unsigned long *guard) {
    if (*guard == 256)
        abort();
    if (*guard)
        return 0;
    *guard = 256;
    return 1;
}
void __cxa_guard_release(unsigned long *guard) { *guard = 1; }
void __cxa_guard_abort(unsigned long *guard) { *guard = 0; }

// Standalone C++ tools can link without the SDK's full libm.
__attribute__((weak)) float ceilf(float x) {
    if (!(x > -8388608 && x < 8388608) || x == 0)
        return x;
    if (x < 0 && x > -1)
        return -0.f;
    float i = static_cast<int>(x);
    return i + (x > i);
}
}
