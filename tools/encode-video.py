#!/usr/bin/env python3
"""Prepare a streamed PAV1 grayscale video with mono PCM for the guest."""

import itertools
from pathlib import Path
import shutil
import struct
import subprocess
import sys
import tempfile

WIDTH, HEIGHT, FPS, RATE = 320, 180, 30, 24_000
HEADER = struct.Struct("<4sHHHHIQ")
FRAME_BYTES = WIDTH * HEIGHT
GRAY = bytes(round(value / 17) * 17 for value in range(256))


def encode(source, target):
    ffmpeg = ["ffmpeg", "-nostdin", "-v", "error", "-i", str(source)]
    with tempfile.NamedTemporaryFile(dir=target.parent, delete=False) as output:
        temporary = Path(output.name)
        try:
            output.write(bytes(HEADER.size))
            with subprocess.Popen(
                ffmpeg + ["-map", "0:v:0", "-vf",
                          "fps=30,scale=320:180:force_original_aspect_ratio=decrease:flags=area,"
                          "pad=320:180:(ow-iw)/2:(oh-ih)/2,format=gray",
                          "-f", "rawvideo", "-threads", "1", "-"],
                stdout=subprocess.PIPE,
            ) as video:
                count = 0
                while frame := video.stdout.read(FRAME_BYTES):
                    if len(frame) != FRAME_BYTES:
                        raise ValueError("incomplete source frame")
                    frame = frame.translate(GRAY)
                    runs = bytearray()
                    for gray, group in itertools.groupby(frame):
                        length = sum(1 for _ in group)
                        runs.extend(struct.pack("<HB", length, gray))
                    payload = runs if len(runs) < FRAME_BYTES else frame
                    output.write(struct.pack("<I", len(payload)))
                    output.write(payload)
                    count += 1
                if video.wait() != 0 or count == 0:
                    raise ValueError("FFmpeg did not produce video frames")
            audio_offset = output.tell()
            with subprocess.Popen(
                ffmpeg + ["-map", "0:a:0", "-ac", "1", "-ar", str(RATE), "-f", "s16le", "-"],
                stdout=subprocess.PIPE,
            ) as audio:
                shutil.copyfileobj(audio.stdout, output)
                if audio.wait() != 0:
                    raise ValueError("FFmpeg could not decode audio")
            if output.tell() == audio_offset:
                raise ValueError("audio track is empty")
            output.seek(0)
            output.write(HEADER.pack(b"PAV1", WIDTH, HEIGHT, FPS, RATE, count, audio_offset))
            output.close()
            temporary.replace(target)
        finally:
            temporary.unlink(missing_ok=True)


if __name__ == "__main__":
    encode(Path(sys.argv[1]), Path(sys.argv[2]))
