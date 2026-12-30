#pragma once
#include <platform.h>
#include <stdint.h>
#ifdef __cplusplus
extern "C" {
#endif
typedef struct {
    uint64_t cycles, started_ns;
    uint32_t pid, parent, private_pages, descriptors, state, shared_pages;
    char path[96];
} PotomProcess;
typedef struct {
    uint64_t tsc, uptime_ns, disks[2];
    uint32_t frames, free_frames, cpus, usb;
    PotomProcess tasks[8];
} PotomSnapshot;
typedef struct {
    uint16_t vendor, device;
    uint8_t type, subtype, interface_id, bus;
} PotomPci;
long potom_snapshot(PotomSnapshot *, size_t);
long potom_pci(PotomPci *, size_t);
unsigned potom_pid(void);
long potom_spawn(const char *, size_t, const char *, size_t);
long potom_reap(uint64_t);
long potom_terminate(uint64_t);

typedef struct {
    uint32_t *pixels;
    uint16_t width, height;
} GuiBuffer;
void gui_fill(GuiBuffer *, uint16_t, uint16_t, uint16_t, uint16_t, uint32_t);
void gui_text(GuiBuffer *, uint16_t, uint16_t, const char *, size_t, uint32_t);
void gui_progress(GuiBuffer *, uint16_t, uint16_t, uint16_t, uint16_t, uint16_t, uint32_t);
long gui_prepare(uint16_t width, uint16_t height);
long gui_present(GuiBuffer *);
long gui_receive(uint8_t packet[8]);
long gui_receive_bytes(uint8_t *packet, size_t capacity);
long gui_send(const void *, size_t);
#ifdef __cplusplus
}
static_assert(sizeof(PotomSnapshot) == 1136 && sizeof(PotomPci) == 8);
#endif
