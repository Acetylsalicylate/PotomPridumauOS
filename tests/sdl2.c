#include <SDL.h>
#include <potom.h>
#include <stdio.h>

#define CHECK(x) do { if (!(x)) { puts("FAIL: " #x); puts(SDL_GetError()); return 1; } } while (0)

static SDL_atomic_t callbacks;
static void silence(void *unused, Uint8 *bytes, int length)
{
    SDL_memset(bytes, 0, length);
    SDL_AtomicIncRef(&callbacks);
}

static Uint32 timeout(Uint32 interval, void *sem)
{
    SDL_SemPost(sem);
    return 0;
}

// The test parent acts as compositor. Read the final submitted frame after
// the child has joined the presenter and send keyboard and close events.
static long call(long nr, long a, long b, long c)
{
    __asm__ volatile("int $0x80" : "+a"(nr) : "D"(a), "S"(b), "d"(c), "c"(0) : "memory");
    return nr;
}

static int client(void)
{
    CHECK(!SDL_Init(SDL_INIT_VIDEO));
    CHECK(!SDL_strcmp(SDL_GetCurrentVideoDriver(), "potom"));
    SDL_Window *w = SDL_CreateWindow("client", 0, 0, 144, 84, 0);
    CHECK(w);
    SDL_Surface *s = SDL_GetWindowSurface(w);
    CHECK(s);
    for (int i = 0; i < 24; ++i) {
        CHECK(!SDL_FillRect(s, NULL, 0x123400 + i));
        CHECK(!SDL_UpdateWindowSurface(w));
    }
    CHECK(!SDL_DestroyWindowSurface(w));
    int key = 0, click = 0;
    SDL_Event e;
    while (SDL_WaitEventTimeout(&e, 3000)) {
        if (e.type == SDL_KEYDOWN && e.key.keysym.sym == SDLK_a) key = 1;
        if (e.type == SDL_MOUSEBUTTONDOWN && e.button.button == SDL_BUTTON_LEFT)
            click = e.button.x == 42 && e.button.y == 17;
        if (e.type == SDL_QUIT) {
            CHECK(key && click);
            SDL_DestroyWindow(w);
            SDL_Quit();
            return 0;
        }
    }
    CHECK(0);
}

int main(int argc, char **argv)
{
    if (argc > 1) return client();
    CHECK(!SDL_Init(SDL_INIT_VIDEO | SDL_INIT_TIMER | SDL_INIT_AUDIO));
    CHECK(!SDL_strcmp(SDL_GetCurrentVideoDriver(), "potomfb"));
    SDL_RWops *file = SDL_RWFromFile(argv[0], "rb");
    Uint8 magic[4];
    CHECK(file && SDL_RWread(file, magic, 1, 4) == 4);
    CHECK(!SDL_memcmp(magic, "\177ELF", 4) && !SDL_RWclose(file));
    SDL_sem *sem = SDL_CreateSemaphore(0);
    CHECK(sem && SDL_AddTimer(20, timeout, sem));
    CHECK(!SDL_SemWaitTimeout(sem, 2000));
    SDL_DestroySemaphore(sem);
    SDL_AudioSpec spec = {.freq = 48000, .channels = 2, .format = AUDIO_S16SYS,
                          .samples = 512, .callback = silence};
    SDL_AudioDeviceID dev = SDL_OpenAudioDevice(NULL, 0, &spec, NULL, 0);
    CHECK(dev);
    SDL_PauseAudioDevice(dev, 0);
    SDL_Window *w = SDL_CreateWindow("SDL2", 0, 0, 320, 240, SDL_WINDOW_RESIZABLE);
    CHECK(w);
    SDL_Renderer *r = SDL_CreateRenderer(w, -1, SDL_RENDERER_SOFTWARE);
    CHECK(r);
    SDL_Texture *t = SDL_CreateTexture(r, SDL_PIXELFORMAT_IYUV, SDL_TEXTUREACCESS_STREAMING, 32, 32);
    CHECK(t);
    Uint8 y[1024], uv[256];
    SDL_memset(uv, 128, sizeof(uv));
    for (int i = 0; i < 12; ++i) {
        SDL_memset(y, 32 + i * 16, sizeof(y));
        CHECK(!SDL_UpdateYUVTexture(t, NULL, y, 32, uv, 16, uv, 16));
        CHECK(!SDL_RenderCopy(r, t, NULL, NULL));
        SDL_RenderPresent(r);
        if (i == 5) SDL_SetWindowSize(w, 400, 300);
        SDL_PumpEvents();
    }
    SDL_DestroyTexture(t);
    SDL_DestroyRenderer(r);
    SDL_DestroyWindow(w);
    SDL_Delay(100);
    CHECK(SDL_AtomicGet(&callbacks) >= 8);
    SDL_CloseAudioDevice(dev);
    puts("sdl2: framebuffer + PCM OK");

    long pid = potom_spawn(argv[0], SDL_strlen(argv[0]), "client", 7);
    CHECK(pid > 0);
    const Uint32 count = 144 * 84;
    Uint64 deadline = SDL_GetTicks64() + 5000;
    for (;;) {
        long address = call(46, pid, (count + 1) * 4, 0);
        if (address > 0) {
            volatile Uint32 *p = (volatile Uint32 *)address;
            if (p[count] == 0x123417 && !(p[0] & 1)) {
                for (int i = 1; i <= count; ++i) CHECK(p[i] == 0x123417);
                break;
            }
        }
        CHECK(SDL_GetTicks64() < deadline);
        SDL_Delay(5);
    }
    Uint8 key[] = {2, 0x1e, 0, 1, 'a', 0, 0, 0}, close = 4;
    CHECK(!call(38, pid, (long)key, sizeof(key)));
    Uint8 mouse[] = {3, 42, 0, 17, 0, 1, 0};
    CHECK(!call(38, pid, (long)mouse, sizeof(mouse)));
    CHECK(!call(38, pid, (long)&close, 1));
    long status;
    do { status = call(35, pid, 1, 0); } while (status == 0x100000001L);
    CHECK(status == 0);
    SDL_Quit();
    puts("sdl2: PASS");
    return 0;
}
