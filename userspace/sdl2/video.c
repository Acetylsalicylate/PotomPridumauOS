#include "video.h"
#include "events/SDL_keyboard_c.h"
#include "events/SDL_mouse_c.h"
#include "SDL_timer.h"

// SDL owns the address of draw until the window surface is destroyed.
// Only the presenter reads front. A new submission can replace pending.
typedef struct {
    PotomVideo *video;
    Uint32 *draw, *pending, *front;
    SDL_mutex *lock;
    SDL_cond *wake;
    SDL_Thread *thread;
    SDL_bool ready, stopping;
    int error;
} Frames;

static int present(Frames *f)
{
    PotomVideo *v = f->video;
    if (v->desktop) {
        GuiBuffer buf = {f->front, GUI_WIDTH, GUI_HEIGHT};
        long rc = gui_present(&buf);
        // A full IPC queue should not block shutdown indefinitely.
        for (int retry = 0; rc == -11 && retry < 16; ++retry) {
            SDL_Delay(2);
            rc = gui_send((Uint8[]){1}, 1);
        }
        return (int)rc;
    }
    for (int y = 0; y < v->height;) {
        int rows = SDL_min(v->height - y, BLIT_PIXELS / v->width);
        int rc = potom_blit(0, y, v->width, rows, f->front + (size_t)y * v->width);
        if (rc < 0) return rc;
        y += rows;
    }
    return 0;
}

static int presenter(void *arg)
{
    Frames *f = arg;
    SDL_LockMutex(f->lock);
    for (;;) {
        while (!f->ready && !f->stopping)
            SDL_CondWait(f->wake, f->lock);
        if (!f->ready) break;
        Uint32 *old = f->front;
        f->front = f->pending;
        f->pending = old;
        f->ready = SDL_FALSE;
        SDL_UnlockMutex(f->lock);
        int rc = present(f);
        SDL_LockMutex(f->lock);
        if (rc < 0) f->error = rc;
    }
    SDL_UnlockMutex(f->lock);
    return 0;
}

static void destroy_frames(_THIS, SDL_Window *window)
{
    Frames *f = window->driverdata;
    if (!f) return;
    if (f->thread) {
        SDL_LockMutex(f->lock);
        f->stopping = SDL_TRUE;
        SDL_CondSignal(f->wake);
        SDL_UnlockMutex(f->lock);
        SDL_WaitThread(f->thread, NULL);
    }
    SDL_DestroyCond(f->wake);
    SDL_DestroyMutex(f->lock);
    SDL_free(f->draw);
    SDL_free(f->pending);
    SDL_free(f->front);
    SDL_free(f);
    window->driverdata = NULL;
}

static int create_frames(_THIS, SDL_Window *window, Uint32 *format, void **pixels, int *pitch)
{
    PotomVideo *v = _this->driverdata;
    destroy_frames(_this, window);
    Frames *f = SDL_calloc(1, sizeof(*f));
    if (!f) return SDL_OutOfMemory();
    window->driverdata = f;
    f->video = v;
    f->draw = SDL_calloc((size_t)window->w * window->h, sizeof(Uint32));
    size_t count = (size_t)v->width * v->height;
    f->pending = SDL_calloc(count, sizeof(Uint32));
    f->front = SDL_calloc(count, sizeof(Uint32));
    f->lock = SDL_CreateMutex();
    f->wake = SDL_CreateCond();
    if (!f->draw || !f->pending || !f->front || !f->lock || !f->wake) {
        destroy_frames(_this, window);
        return SDL_OutOfMemory();
    }
    f->thread = SDL_CreateThread(presenter, "present", f);
    if (!f->thread) {
        destroy_frames(_this, window);
        return -1;
    }
    *format = SDL_PIXELFORMAT_RGB888;
    *pitch = window->w * sizeof(Uint32);
    *pixels = f->draw;
    return 0;
}

static int update(_THIS, SDL_Window *window, const SDL_Rect *rects, int n)
{
    Frames *f = window->driverdata;
    PotomVideo *v = f->video;
    SDL_LockMutex(f->lock);
    int error = f->error;
    f->error = 0;
    // Snapshot the complete surface, including unchanged regions of a partial update.
    if (window->w == v->width && window->h == v->height) {
        SDL_memcpy(f->pending, f->draw, (size_t)v->width * v->height * 4);
    } else {
        for (int y = 0; y < v->height; ++y) {
            Uint32 *row = f->draw + (size_t)y * window->h / v->height * window->w;
            Uint32 *dst = f->pending + (size_t)y * v->width;
            for (int x = 0; x < v->width; ++x)
                dst[x] = row[(size_t)x * window->w / v->width];
        }
    }
    f->ready = SDL_TRUE;
    SDL_CondSignal(f->wake);
    SDL_UnlockMutex(f->lock);
    return error ? SDL_SetError("Display submission failed (%d)", error) : 0;
}

static int video_init(_THIS)
{
    PotomVideo *v = _this->driverdata;
    SDL_DisplayMode mode = {SDL_PIXELFORMAT_RGB888, v->width, v->height, 0, NULL};
    if (SDL_AddBasicVideoDisplay(&mode) < 0) return -1;
    SDL_AddDisplayMode(&_this->displays[0], &mode);
    return 0;
}

static int create_window(_THIS, SDL_Window *window)
{
    PotomVideo *v = _this->driverdata;
    if (v->window) return SDL_SetError("Only one window per process");
    v->window = window;
    return 0;
}

static void show_window(_THIS, SDL_Window *window)
{
    SDL_SetMouseFocus(window);
    SDL_SetKeyboardFocus(window);
}

static void destroy_window(_THIS, SDL_Window *window)
{
    PotomVideo *v = _this->driverdata;
    destroy_frames(_this, window);
    if (v->window == window) v->window = NULL;
}

static void video_quit(_THIS) {}
static void release(_THIS) { SDL_free(_this->driverdata); SDL_free(_this); }

static SDL_VideoDevice *device(SDL_bool desktop)
{
    PotomVideo *v = SDL_calloc(1, sizeof(*v));
    if (!v) return NULL;
    v->desktop = desktop;
    v->width = GUI_WIDTH;
    v->height = GUI_HEIGHT;
    if (desktop) {
        if (gui_prepare(GUI_WIDTH, GUI_HEIGHT) <= 0) {
            SDL_SetError("The desktop must launch the window client directly");
            SDL_free(v);
            return NULL;
        }
    } else {
        Sint64 mode = potom_display();
        v->width = (Uint32)mode;
        v->height = mode >> 32;
        // DISPLAY_INFO is public. Only the display owner may poll raw input.
        v->have_first = potom_poll(&v->first);
        if (mode < 0 || v->width <= 0 || v->width > BLIT_PIXELS || v->height <= 0 || v->have_first < 0) {
            SDL_free(v);
            return NULL;
        }
    }
    SDL_VideoDevice *d = SDL_calloc(1, sizeof(*d));
    if (!d) { SDL_free(v); return NULL; }
    d->driverdata = v;
    d->VideoInit = video_init;
    d->VideoQuit = video_quit;
    d->CreateSDLWindow = create_window;
    d->ShowWindow = show_window;
    d->DestroyWindow = destroy_window;
    d->CreateWindowFramebuffer = create_frames;
    d->UpdateWindowFramebuffer = update;
    d->DestroyWindowFramebuffer = destroy_frames;
    d->PumpEvents = Potom_PumpEvents;
    d->free = release;
    return d;
}

static SDL_VideoDevice *fb(void) { return device(SDL_FALSE); }
static SDL_VideoDevice *gui(void) { return device(SDL_TRUE); }
VideoBootStrap POTOMFB_bootstrap = {"potomfb", "Potom framebuffer", fb, NULL};
VideoBootStrap POTOM_bootstrap = {"potom", "Potom desktop", gui, NULL};
