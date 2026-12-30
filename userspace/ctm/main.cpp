// Potom port of CoolTaskManager 542392a. See rootfs/licenses/CoolTaskManager.txt.
#include "ProcessInfo.h"
#include <potom_gui.hpp>
#include <algorithm>
#include <array>
#include <charconv>
#include <chrono>
#include <cstdio>
#include <vector>

using namespace std;
using Clock = chrono::steady_clock;
constexpr unsigned bg = 0x111a26, panel = 0x1d2b3b, teal = 0x55e0ba, blue = 0x72b6ff, muted = 0x98afc5;
static uint32_t pixels[320 * 192];
static potom::Canvas canvas(pixels, 320, 192);
static string number(uint64_t n, int base = 10) {
    char buf[32];
    auto result = to_chars(buf, buf + sizeof buf, n, base);
    return {buf, result.ptr};
}
static string lower(string s) {
    for (auto &c : s)
        if (c >= 'A' && c <= 'Z')
            c += 'a' - 'A';
    return s;
}
struct Row : ProcessInfo {
    unsigned state, depth = 0;
    bool matches(const string &query) const {
        return lower(name).contains(lower(query)) || number(pid).contains(query) ||
               number(ppid).contains(query);
    }
};

struct Monitor {
    PotomSnapshot data{};
    vector<PotomSnapshot> previous;
    PotomPci pci[64]{};
    int devices = 0, page = 0, column = 1, selected = 0, scroll = 0;
    bool tree = false, descending = false, confirm = false, typing = false;
    string query, command, status;
    vector<Row> rows, visible;
    vector<unsigned> children;
    array<unsigned, 48> cpu{}, ram{};
    Clock::time_point next{};
    unsigned self = potom_pid();

    void order() {
        sort(rows.begin(), rows.end(), [&](const Row &a, const Row &b) {
            auto less = [&](const Row &x, const Row &y) {
                switch (column) {
                case 0:
                    return x.name < y.name;
                case 2:
                    return x.ppid < y.ppid;
                case 3:
                    return x.cpu_percent < y.cpu_percent;
                case 4:
                    return x.working_set < y.working_set;
                case 5:
                    return x.handles < y.handles;
                default:
                    return x.pid < y.pid;
                }
            };
            return descending ? less(b, a) : less(a, b);
        });
        visible.clear();
        // PID allocation is monotonic. Keep ancestors of search results.
        auto visit = [&](auto &recurse, const Row &r, unsigned depth) -> void {
            auto i = visible.size();
            visible.push_back(r);
            visible.back().depth = depth;
            for (auto &child : rows)
                if (child.ppid == r.pid)
                    recurse(recurse, child, depth + 1);
            if (i + 1 == visible.size() && !r.matches(query))
                visible.pop_back();
        };
        for (auto &r : rows) {
            if (tree) {
                if (!r.ppid)
                    visit(visit, r, 0);
            } else if (r.matches(query))
                visible.push_back(r);
        }
    }
    bool refresh() {
        erase_if(children, [](unsigned pid) { return potom_reap(pid) != 0x100000001L; });
        vector<PotomSnapshot> batches(max(size_t(2), previous.size()));
        for (;;) {
            long needed = potom_snapshot(batches.data(), batches.size() * sizeof(PotomSnapshot));
            if (needed <= 0)
                return false;
            bool fits = size_t(needed) <= batches.size();
            batches.resize(needed);
            if (fits)
                break;
        }
        const auto &sample = batches.front();
        rows.clear();
        double busy = 0;
        for (size_t b = 0; b < batches.size(); ++b) {
            for (size_t i = 0; i < std::size(batches[b].tasks); ++i) {
                const auto &t = batches[b].tasks[i];
                if (!t.pid)
                    continue;
                Row row{};
                row.pid = t.pid;
                row.ppid = t.parent;
                row.path = t.path;
                row.name = row.path.substr(row.path.rfind('/') + 1);
                row.creation = t.started_ns;
                row.cpu_time = t.cycles;
                row.handles = t.descriptors;
                row.private_bytes = t.private_pages * 4096UL;
                row.working_set = row.private_bytes + t.shared_pages * 4096UL;
                row.state = t.state;
                // A live process keeps its slot. A different PID means the slot was reused.
                if (b < previous.size() && sample.tsc > data.tsc) {
                    const auto &old = previous[b].tasks[i];
                    if (old.pid == t.pid) {
                        const double elapsed = double(sample.tsc - data.tsc) * max(1u, sample.cpus);
                        row.cpu_percent = min(100., 100. * (t.cycles - old.cycles) / elapsed);
                        row.has_cpu_percent = true;
                        busy += row.cpu_percent;
                    }
                }
                rows.push_back(std::move(row));
            }
        }
        data = sample;
        previous = std::move(batches);
        rotate(cpu.begin(), cpu.begin() + 1, cpu.end());
        rotate(ram.begin(), ram.begin() + 1, ram.end());
        cpu.back() = min(100u, unsigned(busy + .5));
        ram.back() = 100 * (data.frames - data.free_frames) / max(1u, data.frames);
        order();
        next = Clock::now() + chrono::seconds(1);
        return true;
    }
    void start() {
        auto split = command.find(' ');
        string path = command.substr(0, split), args;
        if (path.empty())
            return;
        if (path.find('/') == string::npos)
            path = "/bin/" + path;
        int app = path == "/bin/terminal"          ? 0
                  : path == "/bin/desktop-counter" ? 1
                  : path == "/bin/desktop-clock"   ? 2
                  : path == "/bin/desktop-player"  ? 3
                  : path == "/bin/desktop-files"   ? 5
                  : path == "/bin/desktop-editor"  ? 6
                                                   : -1;
        if (app >= 0) {
            uint8_t message[]{6, uint8_t(app)};
            status = gui_send(message, 2) < 0 ? "Desktop busy" : "Requested " + path;
        } else {
            while (split != string::npos) {
                auto begin = command.find_first_not_of(' ', split);
                if (begin == string::npos)
                    break;
                split = command.find(' ', begin);
                args += command.substr(begin, split - begin);
                args += '\0';
            }
            long pid = potom_spawn(path.data(), path.size(), args.data(), args.size());
            if (pid > 0)
                children.push_back(pid);
            status = pid > 0 ? "Started PID " + number(pid) : "Cannot start " + path;
        }
        command.clear();
        typing = false;
    }
    void end() {
        for (auto &r : visible)
            if (r.pid == selected) {
                if (!r.ppid || r.pid == int(self)) {
                    status = "Protected process";
                    return;
                }
                if (!confirm) {
                    confirm = true;
                    return;
                }
                if (r.ppid == int(self))
                    status = potom_terminate(r.pid) < 0 ? "Cannot end task" : "Ended";
                else if (r.ppid == int(data.tasks[0].pid)) {
                    uint8_t packet[5] = {5};
                    __builtin_memcpy(packet + 1, &selected, 4);
                    status = gui_send(packet, 5) < 0 ? "Desktop busy" : "Close requested";
                } else
                    status = "Only direct children or desktop windows";
                confirm = false;
                return;
            }
        status = "Select a process";
    }
    void key(unsigned code, unsigned ch) {

        if (page)
            return;
        status.clear();
        confirm = false;
        auto &field = typing ? command : query;
        if (code == 0x1c && typing)
            start();
        else if (code == 14 && !field.empty())
            field.pop_back();
        else if (ch >= 32 && ch < 127 && field.size() < 80)
            field += char(ch);
        order();
    }
    void click(int x, int y) {
        if (x >= 320 || y >= 192)
            return;
        if (y < 20) {
            page = min(x / 107, 2);
            scroll = 0;
            confirm = false;
            return;
        }
        if (page)
            return;
        if (y >= 171 && x >= 247 && !typing) {
            end();
            return;
        }
        confirm = false;
        status.clear();
        if (y < 40) {
            if (x >= 260)
                tree = !tree;
            typing = false;
        } else if (y < 55) {
            int c = x < 116 ? 0 : x < 149 ? 1 : x < 184 ? 2 : x < 223 ? 3 : x < 276 ? 4 : 5;
            descending = c == column ? !descending : c == 3 || c == 4;
            column = c;
        } else if (y < 151) {
            size_t i = scroll + (y - 55) / 12;
            selected = i < visible.size() ? visible[i].pid : 0;
        } else if (y >= 171) {
            if (typing && x >= 247)
                start();
            else
                typing = !typing;
        }
        order();
    }
    void processes() {
        canvas.fill(5, 23, 247, 14, panel);
        canvas.text(10, 27, "Find  " + query.substr(query.size() > 32 ? query.size() - 32 : 0) + "_", muted);
        canvas.text(264, 27, tree ? "Tree on" : "Tree off", teal);
        const int xs[] = {6, 117, 150, 185, 224, 277};
        const char *names[] = {"Name", "PID", "PPID", "CPU%", "KiB", "FD"};
        for (int i = 0; i < 6; i++)
            canvas.text(xs[i], 44, string(names[i]) + (column == i ? (descending ? "-" : "+") : ""),
                        column == i ? teal : muted);
        string detail = "Click a process for details";
        int y = 55;
        scroll = min(scroll, max(0, int(visible.size()) - 8));
        for (int i = scroll; i < min(scroll + 8, int(visible.size())); ++i) {
            auto &r = visible[i];
            bool active = r.pid == selected;
            if (active) {
                canvas.fill(3, y, 314, 12, 0x285670);
                const char *states[] = {"", "ready", "sleep", "wait", "ipc"};
                detail = r.path.substr(0, 28) + "  " + states[r.state] + "  " +
                         number((data.uptime_ns - r.creation) / 1000000000) + "s";
            }
            canvas.text(6 + 6 * r.depth, y + 2, r.name.substr(0, 18 - r.depth));
            canvas.text(117, y + 2, number(r.pid));
            canvas.text(150, y + 2, number(r.ppid), muted);
            canvas.text(185, y + 2, r.has_cpu_percent ? number(unsigned(r.cpu_percent + .5)) : "-", teal);
            canvas.text(224, y + 2, number(r.working_set / 1024), blue);
            canvas.text(277, y + 2, number(*r.handles));
            y += 12;
        }
        canvas.text(6, 155, (status.empty() ? detail : status).substr(0, 51), muted);
        canvas.fill(4, 171, 237, 17, panel);
        canvas.text(10, 176,
                    typing ? "> " + command.substr(command.size() > 34 ? command.size() - 34 : 0) + "_"
                           : "+ New task",
                    teal);
        canvas.fill(246, 171, 70, 17, typing ? 0x146453 : 0x7d3546);
        canvas.text(256, 176, typing ? "Run" : confirm ? "Confirm" : "End task");
    }
    void graph(int x, const array<unsigned, 48> &values, unsigned color) {
        canvas.fill(x, 48, 147, 56, panel);
        for (int i = 0; i < 48; i++) {
            int h = 1 + values[i] / 2;
            canvas.fill(x + 2 + 3 * i, 102 - h, 2, h, color);
        }
        canvas.progress(x, 109, 147, 4, values.back(), color);
    }
    void hardware() {
        canvas.text(8, 31, "All CPUs  " + number(cpu.back()) + "%", teal);
        canvas.text(165, 31, "RAM pool  " + number(ram.back()) + "%", blue);
        graph(8, cpu, teal);
        graph(165, ram, blue);
        canvas.text(8, 125,
                    "x86_64   " + number(data.cpus) + " CPUs   Uptime " +
                        number(data.uptime_ns / 1000000000) + " s");
        canvas.text(8, 141,
                    "Free " + number(data.free_frames / 256) + " of " + number(data.frames / 256) +
                        " MiB managed");
        auto volume = [](uint64_t size) { return size ? number(size >> 20) + " MiB" : string("offline"); };
        canvas.text(8, 157, "Data " + volume(data.disks[0]) + "   Packages " + volume(data.disks[1]));
        canvas.text(8, 173, "USB devices " + number(data.usb) + "    PCI functions " + number(devices),
                    muted);
        // Later: ACPI battery, network throughput, GPU temperature and utilization.
    }
    void inventory() {
        canvas.text(8, 29, "PCI     Vendor   Device   Class   Bus", muted);
        for (int i = scroll; i < min(scroll + 11, devices); i++) {
            auto &d = pci[i];
            int y = 45 + 12 * (i - scroll);
            canvas.text(8, y,
                        d.type == 3                      ? "GPU"
                        : d.type == 1                    ? "Disk"
                        : d.type == 12 && d.subtype == 3 ? "USB"
                                                         : "PCI",
                        teal);
            canvas.text(56, y, number(d.vendor, 16));
            canvas.text(110, y, number(d.device, 16));
            canvas.text(164, y, number(d.type, 16) + "/" + number(d.subtype, 16));
            canvas.text(212, y, number(d.bus));
        }
        canvas.text(8, 181, "Hex IDs   Mouse wheel to scroll", muted);
    }
    long paint() {
        canvas.fill(0, 0, 320, 192, bg);
        const char *labels[] = {"Processes", "Hardware", "Devices"};
        for (int i = 0; i < 3; i++) {
            canvas.fill(i * 107, 0, 106, 19, panel);
            if (page == i)
                canvas.fill(i * 107, 17, 106, 2, teal);
            canvas.text(i * 107 + 24, 5, labels[i], page == i ? teal : muted);
        }
        if (!page)
            processes();
        else if (page == 1)
            hardware();
        else
            inventory();
        return canvas.present();
    }
};

int main() {
    Monitor app;
    app.devices = max(0L, potom_pci(app.pci, sizeof app.pci));
    bool pressed = false, dirty = true, first = true;
    if (!app.refresh()) {
        puts("ctm: desktop session required");
        return 1;
    }

    for (;;) {
        uint8_t packet[8];
        for (int i = 0; i < 32 && gui_receive(packet) > 0; i++) {
            if (packet[0] == 4)
                return 0;
            if (packet[0] == 2 && packet[3]) {
                unsigned ch;
                __builtin_memcpy(&ch, packet + 4, 4);
                app.key(packet[1] + 256 * packet[2], ch);
                dirty = true;
            }
            if (packet[0] == 3) {
                bool left = packet[5] & 1;
                if (left && !pressed) {
                    app.click(packet[1] + 256 * packet[2], packet[3] + 256 * packet[4]);
                    dirty = true;
                }
                pressed = left;
                if (packet[6] && app.page != 1) {
                    int limit = app.page == 2 ? app.devices - 11 : int(app.visible.size()) - 8;
                    app.scroll = clamp(app.scroll - int(int8_t(packet[6])), 0, max(0, limit));
                    dirty = true;
                }
            }
        }
        if (Clock::now() >= app.next) {
            if (!app.refresh())
                return 1;
            dirty = true;
        }
        if (dirty) {
            auto result = app.paint();
            if (result < 0 && result != -11)
                return 2;
            dirty = result == -11;
            if (first && !dirty) {
                puts("ctm: ready");
                first = false;
            }
        }
        potom_pause_ms(20);
    }
}
