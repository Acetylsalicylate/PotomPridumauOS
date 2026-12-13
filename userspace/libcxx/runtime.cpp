#include <chrono>
#include <cstdlib>
#include <cstdint>
#include <new>
#include <__verbose_abort>

#include <platform.h>

namespace std::chrono {
steady_clock::time_point steady_clock::now() noexcept { return time_point(nanoseconds(potom_nanos())); }
system_clock::time_point system_clock::now() noexcept { return time_point(seconds(potom_epoch())); }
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

// LLVM passes even small alignments to aligned new. Keep the original
// allocation immediately before the aligned payload for matching delete.
void *operator new(size_t size, std::align_val_t alignment) {
    size_t a = static_cast<size_t>(alignment);
    if (!a || (a & (a - 1)))
        abort();
    if (a < alignof(void *))
        a = alignof(void *);
    size_t extra = sizeof(void *) + a - 1;
    if (size > SIZE_MAX - extra)
        abort();
    void *raw = ::operator new(size + extra);
    auto base = reinterpret_cast<uintptr_t>(raw) + extra;
    auto ptr = reinterpret_cast<void **>(base & ~(a - 1));
    ptr[-1] = raw;
    return ptr;
}
void *operator new[](size_t n, std::align_val_t a) { return ::operator new(n, a); }
void operator delete(void *p, std::align_val_t) noexcept {
    if (p)
        ::operator delete(static_cast<void **>(p)[-1]);
}
void operator delete[](void *p, std::align_val_t a) noexcept { ::operator delete(p, a); }
void operator delete(void *p, size_t, std::align_val_t a) noexcept { ::operator delete(p, a); }
void operator delete[](void *p, size_t, std::align_val_t a) noexcept { ::operator delete(p, a); }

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

struct Destructor {
    void (*fn)(void *);
    void *arg;
    Destructor *previous;
};
static Destructor *top;
int __cxa_atexit(void (*fn)(void *), void *arg, void *) {
    top = new Destructor{fn, arg, top};
    return 0;
}
void potom_finalize() {
    while (top) {
        auto entry = top;
        top = entry->previous;
        entry->fn(entry->arg);
        delete entry;
    }
}
float ceilf(float x) {
    if (!(x > -8388608 && x < 8388608) || x == 0)
        return x;
    if (x < 0 && x > -1)
        return -0.f;
    float i = static_cast<int>(x);
    return i + (x > i);
}
}
