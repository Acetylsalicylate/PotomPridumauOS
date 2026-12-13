#!/usr/bin/env python3
"""Build the published Linux Doom engine with the PotomPridumauOS platform."""

import os
from pathlib import Path
import re
import shutil
import subprocess
import sys

REPO = Path(__file__).resolve().parent.parent
PORT = REPO / "userspace/doom"


def replace(source, old, new):
    if old not in source:
        raise ValueError(f"unexpected upstream source around {old!r}")
    return source.replace(old, new, 1)


def patch_sources(directory):
    settings = directory / "doomdef.h"
    settings.write_text(replace(settings.read_text(), "#define SNDSERV  1", "/* Use the in-process mixer. */"))
    defaults = directory / "m_misc.c"
    src = defaults.read_text()
    src = replace(src, "#include <stdlib.h>", "#include <stdint.h>\n#include <stdlib.h>")
    src = replace(src, "int\t\tdefaultvalue;", "intptr_t\tdefaultvalue;")
    src = re.sub(r"\(int\)(\s*(?:\"|HUSTR_CHATMACRO))", r"(intptr_t)\1", src)
    src = replace(src, "*defaults[i].location = defaults[i].defaultvalue;",
                  "if (defaults[i].defaultvalue > -0xfff && defaults[i].defaultvalue < 0xfff)\n"
                  "\t    *defaults[i].location = (int)defaults[i].defaultvalue;\n"
                  "\telse\n"
                  "\t    *(char **)defaults[i].location = (char *)defaults[i].defaultvalue;")
    src = replace(src, r"%79s %[^\n]\n", r"%79s %99[^\n]\n")
    src = replace(src, "if (!isstring)\n\t\t\t    *defaults[i].location = parm;\n"
                  "\t\t\telse\n\t\t\t    *defaults[i].location =\n\t\t\t\t(int) newstring;",
                  "if (defaults[i].defaultvalue > -0xfff && defaults[i].defaultvalue < 0xfff) {\n"
                  "\t\t\t\t    if (!isstring) *defaults[i].location = parm;\n"
                  "\t\t\t\t} else if (isstring)\n"
                  "\t\t\t\t    *(char **)defaults[i].location = newstring;")
    defaults.write_text(src)

    renderer = directory / "r_data.c"
    src = renderer.read_text()
    src = replace(src, '#include "i_system.h"', '#include <stdint.h>\n#include "i_system.h"')
    src = replace(src, "((int)colormaps + 255)&~0xff", "((uintptr_t)colormaps + 255)&~(uintptr_t)0xff")
    src = replace(src, "void\t\t**columndirectory;", "uint32_t\tcolumndirectory;")
    for name in ("textures", "texturecolumnlump", "texturecolumnofs", "texturecomposite"):
        src = replace(src, f"{name} = Z_Malloc (numtextures*4,", f"{name} = Z_Malloc (numtextures * sizeof(*{name}),")
    src = replace(src, "if (offset > maxoff)", "if (offset < 0 || offset > maxoff - 22)")
    src = replace(src, "texture = textures[i] =",
                  'if (SHORT(mtexture->patchcount) < 1 ||\n'
                  '            SHORT(mtexture->patchcount) > (maxoff - offset - 22) / 10)\n'
                  '            I_Error("R_InitTextures: bad patch count");\n\t'
                  "texture = textures[i] =")
    src = replace(src, "patch->patch = patchlookup[SHORT(mpatch->patch)];",
                  'if (SHORT(mpatch->patch) < 0 || SHORT(mpatch->patch) >= nummappatches)\n'
                  '                I_Error("R_InitTextures: bad patch index");\n\t    '
                  "patch->patch = patchlookup[SHORT(mpatch->patch)];")
    renderer.write_text(src)

    translation = directory / "r_draw.c"
    src = translation.read_text()
    src = replace(src, '#include "doomdef.h"', '#include <stdint.h>\n#include "doomdef.h"')
    src = replace(src, "( (int)translationtables + 255 )& ~255",
                  "( (uintptr_t)translationtables + 255 )& ~(uintptr_t)255")
    translation.write_text(src)

    map_setup = directory / "p_setup.c"
    map_setup.write_text(replace(map_setup.read_text(), "Z_Malloc (total*4,", "Z_Malloc (total * sizeof(*linebuffer),"))

    for name in ("info.c", "info.h"):
        sprites = directory / name
        sprites.write_text(replace(sprites.read_text(), "sprnames[NUMSPRITES]", "sprnames[NUMSPRITES + 1]"))

    zone = directory / "z_zone.c"
    zone.write_text(replace(zone.read_text(), "size = (size + 3) & ~3;", "size = (size + 7) & ~7;"))

    sound = directory / "i_sound.c"
    src = sound.read_text()
    src = replace(src, "#include <math.h>", '#include "platform.h"')
    src = replace(src, "#define SAMPLECOUNT\t\t512", "#define SAMPLECOUNT\t\t315")
    src = replace(src, "pow(2.0, (i/64.0))", "doom_exp2(i/64.0)")
    src = replace(src, "write(audio_fd, mixbuffer, SAMPLECOUNT*BUFMUL);",
                  "doom_audio_queue(mixbuffer, SAMPLECOUNT*BUFMUL);")
    src = replace(src, "close ( audio_fd );", "doom_audio_close();")
    start = src.index("  audio_fd = open(")
    end = src.index("  // Initialize external data", start)
    src = src[:start] + "  doom_audio_open(SAMPLERATE);\n\n" + src[end:]
    src = replace(src, "(S_sfx[i].link - S_sfx)/sizeof(sfxinfo_t)", "S_sfx[i].link - S_sfx")
    sound.write_text(src)

    entry = directory / "d_main.c"
    src = entry.read_text()
    src = replace(src, "printf(\"Game mode indeterminate.\\n\");",
                  'I_Error("No IWAD in %s. Install doom2.wad, doom.wad or doom1.wad.", doomwaddir);')
    src = replace(src, "switch ( gamemode )\n    {\n      case shareware:\n      case indetermined:",
                  'if (W_CheckNumForName("FREEDOOM") >= 0)\n'
                  '        printf("Using the Freedoom IWAD.\\n");\n'
                  "    else switch ( gamemode )\n    {\n      case shareware:\n      case indetermined:")
    entry.write_text(src)


def build(checkout, output):
    output = output.resolve()
    work = output.parent.parent / "doom-port"
    work.mkdir(parents=True, exist_ok=True)
    directory = work / "src"
    shutil.copytree(checkout / "linuxdoom-1.10", directory, dirs_exist_ok=True)
    patch_sources(directory)
    compiler = os.environ.get("CC", "cc")
    flags = [
        "-O2", "-g1", "-fcommon", "-fwrapv", "-fno-strict-aliasing", "-fno-pie",
        "-fno-stack-protector", "-ffreestanding", "-ffunction-sections", "-fdata-sections",
        "-mno-red-zone", "-mcmodel=large", "-DNORMALUNIX", "-DLINUX",
        "-I", str(directory), "-I", str(PORT),
    ]
    originals = [path for path in sorted(directory.glob("*.c"))
                 if not path.name.startswith("i_") or path.name == "i_sound.c"]
    objects = []
    for source in originals + sorted(PORT.glob("*.c")) + [REPO / "userspace/libc/libc.c"]:
        target = work / (source.stem + ".o")
        objects.append(target)
        if source.parent == directory:
            dialect = ["-std=gnu89", "-Wno-error=implicit-function-declaration",
                       "-Wno-error=int-conversion", "-Wno-error=incompatible-pointer-types"]
        else:
            dialect = ["-std=gnu11"]
        result = subprocess.run([compiler, *flags, *dialect, "-c", source, "-o", target],
                                capture_output=True, text=True)
        if result.returncode:
            raise SystemExit(result.stderr)
    bridge = work / "bridge.o"
    subprocess.run([
        "rustc", "--edition=2024", "--crate-type=lib", "--emit=obj",
        "--target=x86_64-unknown-none", "-C", "panic=abort", "-C", "opt-level=2",
        "-C", "relocation-model=static", "-C", "code-model=large", "-C", "no-redzone=yes",
        REPO / "userspace/runtime/bridge.rs", "-o", bridge,
    ], check=True)
    output.parent.mkdir(parents=True, exist_ok=True)
    tmp = output.with_suffix(".new")
    subprocess.run([
        "ld", "-T", REPO / "userspace/linker.ld", "--defsym=__heap_size=16777216",
        "--build-id=none", "-z", "max-page-size=4096", "-z", "noexecstack",
        "--gc-sections", "-o", tmp, *objects, bridge,
    ], check=True)
    tmp.replace(output)


if __name__ == "__main__":
    build(Path(sys.argv[1]), Path(sys.argv[2]))
