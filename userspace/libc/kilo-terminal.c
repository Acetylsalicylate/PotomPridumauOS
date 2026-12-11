#include "platform.h"
#include <errno.h>
#include <stdio.h>
#include <stdlib.h>
#include <unistd.h>

extern int kilo_main(int argc, char **argv);

ssize_t kilo_read(int fd, void *byte, size_t count)
{
    for (unsigned attempt = 0; attempt < 20; ++attempt) {
        ssize_t result = read(fd, byte, count);
        if (result > 0) {
            unsigned char *key = byte;
            if (*key == '\n') *key = '\r';
            return result;
        }
        if (result == 0 || errno != EAGAIN) return result;
        potom_pause_ms(5);
    }
    return 0;
}

int main(int argc, char **argv)
{
    if (argc != 2) {
        fprintf(stderr, "Usage: kilo <filename>\n");
        return 1;
    }
    return kilo_main(argc, argv);
}

_Noreturn void kilo_exit(int status)
{
    const char sequence[] = "\x1b[?1049l";
    write(STDOUT_FILENO, sequence, sizeof(sequence) - 1);
    exit(status);
}
