#pragma once
#include <potom.h>
#include <string_view>

namespace potom {
class Canvas {
    GuiBuffer buffer;

  public:
    Canvas(uint32_t *pixels, uint16_t w, uint16_t h) : buffer{pixels, w, h} {}
    void fill(int x, int y, int w, int h, unsigned color) { gui_fill(&buffer, x, y, w, h, color); }
    void text(int x, int y, std::string_view value, unsigned color = 0xe4edf5) {
        gui_text(&buffer, x, y, value.data(), value.size(), color);
    }
    void progress(int x, int y, int w, int h, int percent, unsigned color) {
        gui_progress(&buffer, x, y, w, h, percent, color);
    }
    long present() { return gui_present(&buffer); }
};
} // namespace potom
