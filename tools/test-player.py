#!/usr/bin/env python3
"""Play generated media from the data disk, verify video, controls and AC97 output."""
from array import array
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import wave

from qemu_desktop import boot_desktop


def generate(folder):
    def ffmpeg(*args):
        subprocess.run([os.getenv("FFMPEG", "ffmpeg"), "-v", "error", "-nostdin", *args],
                       cwd=folder, check=True)

    ffmpeg("-f", "lavfi", "-i", "testsrc2=duration=10:size=256x144:rate=15",
           "-f", "lavfi", "-i", "sine=frequency=530:duration=10:sample_rate=44100",
           "-c:v", "libx264", "-pix_fmt", "yuv420p", "-g", "30",
           "-c:a", "aac", "-b:a", "80k", "-movflags", "faststart", "Clip one.mp4")
    ffmpeg("-f", "lavfi", "-i", "sine=frequency=659:duration=3:sample_rate=44100",
           "-c:a", "libmp3lame", "-b:a", "128k", "Tone.mp3")
    (folder / "Wrong.mp4").write_bytes(b"invalid container\n")


def check_sound(path):
    with wave.open(str(path)) as f:
        assert (f.getnchannels(), f.getsampwidth(), f.getframerate()) == (2, 2, 48000)
        samples = array("h", f.readframes(f.getnframes()))[::2]
    # Use short independent windows. The capture includes pause and mute.
    frequencies = []
    for start in range(0, len(samples) - 4800, 4800):
        block = samples[start:start+4800]
        if max(block) > 500:
            frequencies.append(10 * sum(a > 0 >= b for a, b in zip(block, block[1:])))
    for tone in (530, 659):
        if sum(abs(f - tone) <= 12 for f in frequencies) < 3:
            raise RuntimeError(f"missing {tone} Hz tone in guest output {frequencies}")


def main(iso):
    with tempfile.TemporaryDirectory(dir="build") as raw, tempfile.TemporaryDirectory() as tmp:
        inputs = Path(raw)
        generate(inputs)
        disk = Path(tmp) / "test.img"
        wav = Path(tmp) / "capture.wav"
        with disk.open("wb") as output:
            output.truncate(64 << 20)
        subprocess.run(["mkfs.fat", "-F", "32", "-n", "POTOMDATA", disk], check=True)
        subprocess.run([sys.executable, "tools/host-files.py", "--image", disk,
                        "put", *inputs.iterdir()], check=True)

        with boot_desktop(iso, disk, ram="512M", audio=wav, cpu="max") as desktop:
            def key(name, delay=.35):
                desktop.send("sendkey " + name, delay)

            wait = desktop.wait_for
            key("f2")
            wait(b"player: ready")
            key("ret")
            wait(b"files: ready")
            desktop.send("mouse_move -181 -78", .5)
            desktop.send("mouse_button 1")
            desktop.send("mouse_button 0")
            key("ret")                         # /data/Inbox
            key("ret", 1.4)
            wait(b"player: video h264 256x144")
            wait(b"player: audio aac 48000 Hz stereo")
            key("spc")
            wait(b"player: paused")
            key("right", .65)
            wait(b"player: seek ")
            key("spc")
            wait(b"player: playing")
            key("up")
            key("m")
            key("m")
            key("o")
            key("right")
            key("ret")
            wait(b"player: audio mp3float 48000 Hz stereo")
            wait(b"player: finished", timeout=20)
            key("spc")
            wait(b"player: playing", count=2)
            key("o")
            key("right")
            key("ret")
            wait(b"player: Invalid data")
            key("o")
            key("left")
            key("ret")
            wait(b"player: audio mp3float", count=2)
            key("esc")
            log = wait(b"desktop: VIDEO Exited(0)")
            if log.count(b"player: ready") != 1:
                raise RuntimeError("expected one player for all files")
        check_sound(wav)
    print("Media Player H.264/AAC, MP3, pause, seek, replay, error recovery and AC97 passed")


if __name__ == "__main__":
    main(sys.argv[1] if len(sys.argv) > 1 else "build/PotomPridumauOS.iso")
