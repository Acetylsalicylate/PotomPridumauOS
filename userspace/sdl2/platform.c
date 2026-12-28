#include "SDL_internal.h"
#include "SDL.h"
#include "timer/SDL_timer_c.h"
#include <platform.h>
#include <errno.h>
#include <sys/stat.h>

static Uint64 epoch;

void SDL_TicksInit(void)
{
    Uint64 zero = 0;
    __atomic_compare_exchange_n(&epoch, &zero, potom_nanos(), 0, __ATOMIC_RELAXED, __ATOMIC_RELAXED);
}

void SDL_TicksQuit(void)
{
    __atomic_store_n(&epoch, 0, __ATOMIC_RELAXED);
}

Uint64 SDL_GetTicks64(void)
{
    if (!__atomic_load_n(&epoch, __ATOMIC_RELAXED))
        SDL_TicksInit();
    Uint64 start = __atomic_load_n(&epoch, __ATOMIC_RELAXED);
    return (potom_nanos() - start) / 1000000;
}

Uint64 SDL_GetPerformanceCounter(void) { return potom_nanos(); }
Uint64 SDL_GetPerformanceFrequency(void) { return 1000000000; }
void SDL_Delay(Uint32 ms)
{
    if (ms) potom_pause_ms(ms);
    else potom_thread_yield(0, 0, 0);
}

char *SDL_GetBasePath(void)
{
    return SDL_strdup("/bin/");
}

static int valid_name(const char *s)
{
    return s && *s && !SDL_strchr(s, '/') && SDL_strcmp(s, ".") && SDL_strcmp(s, "..");
}

char *SDL_GetPrefPath(const char *org, const char *app)
{
    char *path = NULL;
    if (!valid_name(app) || (org && *org && !valid_name(org))) {
        SDL_SetError("Invalid preferences directory");
        return NULL;
    }
    if (SDL_asprintf(&path, "/data/%s%s%s/", org ? org : "", org && *org ? "/" : "", app) < 0)
        return NULL;
    for (char *p = path + 6; *p; ++p) {
        if (*p != '/') continue;
        *p = 0;
        if (mkdir(path, 0700) && errno != EEXIST) {
            SDL_SetError("Cannot create %s", path);
            SDL_free(path);
            return NULL;
        }
        *p = '/';
    }
    return path;
}
