# C applications

The ISO includes **head** from sbase. Install Antirez's **Kilo** editor
from the local package disk with `postman -i kilo`. Open a file on the writable volume with `kilo /data/notes.txt`.
Use Ctrl+S to save, Ctrl+Q to exit, and Ctrl+F to search. The desktop terminal
supports the editor's alternate screen, cursor movement and erase sequences.
`head -n 3 /data/notes.txt` prints the first three lines.

The vendored sources are from Kilo revision
`323d93b29bd89a2cb446de90c4ed4fea1764176e` and sbase revision
`b30fb56804bfed69b45ef0e944d2e029e4d26258`. Their licenses are in
`userspace/vendor/kilo` and `userspace/vendor/sbase`. The build applies
the Kilo terminal adaptation to a copy of its source.

Doom and both C applications share `libc.c` and the Rust syscall bridge in
`userspace/runtime/bridge.rs`. The port provides allocation, ASCII strings,
file descriptors and a subset of stdio and formatted output. It uses
the build host's headers for the x86-64 C types and constants. It does not
provide general POSIX termios, locale handling or a complete C standard library.
