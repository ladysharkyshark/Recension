#!/usr/bin/env python3
"""Imports copies of real albums into a throwaway library, and checks the result.

Usage: try-import.py RECENSION WORK_FOLDER ALBUM_FOLDER...

The albums are only read. Everything else happens in WORK_FOLDER, which must not exist
yet. Needs `flac` and `metaflac`. The program asks MusicBrainz, lrcmux and the Cover Art
Archive about the albums.

1. Import all albums that need no answer.
2. Do it again from the start, but kill the program at random moments until it's done.
3. Compare the two libraries, check every FLAC file, and make sure that the copies of the
   originals are unchanged.
"""

import hashlib
import os
import random
import shutil
import subprocess
import sys
import time
from pathlib import Path


# How many libraries to interrupt, and how often each.
ROUNDS, KILLS = 3, 5


def files(folder):
    paths = sorted(path for path in folder.rglob("*") if path.is_file())
    return {
        str(path.relative_to(folder)): hashlib.sha256(path.read_bytes()).hexdigest()
        for path in paths
    }


def sound(path):
    command = ["metaflac", "--show-md5sum", "--show-sample-rate", "--show-bps", str(path)]
    return tuple(subprocess.run(command, capture_output=True, text=True).stdout.split())


def home(work, name, cache=None):
    """A home folder with an empty library."""
    folder = work / name
    (folder / "music").mkdir(parents=True)
    (folder / ".config/recension").mkdir(parents=True)
    (folder / ".config/recension/config.toml").write_text("library = '~/music'\n")
    if cache:
        shutil.copytree(cache / ".cache", folder / ".cache")
    return folder


def main():
    program, work, *albums = sys.argv[1:]
    program, work = Path(program).resolve(), Path(work).resolve()
    work.mkdir(parents=True)
    new = work / "new"
    for number, album in enumerate(albums):
        shutil.copytree(album, new / f"{number:02} {Path(album).name}")
    before = files(new)

    def start(folder, *arguments):
        # Otherwise it would find the real settings.
        environment = {name: value for name, value in os.environ.items()
                       if not name.startswith("XDG_")} | {"HOME": str(folder)}
        with open(folder / "log.txt", "ab") as log:
            return subprocess.Popen(
                [program, "import", *arguments, str(new)],
                env=environment, stdout=log, stderr=log, stdin=subprocess.DEVNULL,
            )

    first = home(work, "first")
    started = time.monotonic()
    code = start(first, "--yes").wait()
    duration = time.monotonic() - started
    print(f"The import took {duration:.1f} s and ended with {code}.")
    result = files(first / "music")
    print(f"{len(before)} files in, {len(result)} files out.")
    if not result:
        print(f"PROBLEM: nothing was imported, see {first / 'log.txt'}")
        return True

    problems = []
    if files(new) != before:
        problems.append("the originals have changed")
    old_sounds = {sound(path) for path in new.rglob("*.flac")}
    same = converted = 0
    for path in (first / "music").rglob("*.flac"):
        if subprocess.run(["flac", "-ts", str(path)], capture_output=True).returncode:
            problems.append(f"{path} is damaged")
        if sound(path) in old_sounds:
            same += 1
        else:
            converted += 1
    print(f"FLAC songs: {same} sound the same, {converted} are converted.")

    # With the saved answers, most of the time goes to the files.
    timed = home(work, "timed", cache=first)
    started = time.monotonic()
    start(timed, "--yes").wait()
    duration = time.monotonic() - started
    print(f"With saved answers it took {duration:.1f} s.")

    kills = 0
    for number in range(ROUNDS):
        second = home(work, f"killed-{number}", cache=first)
        for _ in range(KILLS):
            process = start(second, "--yes")
            try:
                process.wait(timeout=random.uniform(0, duration))
                break  # It was done before we could stop it.
            except subprocess.TimeoutExpired:
                process.kill()
                process.wait()
            kills += 1
            hidden = second / "music/.recension-unfinished"
            print(f"Killed: {len(files(second / 'music'))} files, "
                  f"{'something unfinished' if hidden.exists() else 'nothing unfinished'}")
        # Whatever is left has to work without interruptions.
        start(second, "--yes").wait()
        after = files(second / "music")
        if after != result:
            different = {name for name in after.keys() | result.keys()
                         if after.get(name) != result.get(name)}
            problems.append(f"{second.name} has other files: {sorted(different)[:20]}")
        leftovers = files(second / ".local/state/recension/import")
        if leftovers:
            problems.append(f"{len(leftovers)} files are left in {second.name}'s work folder")
    if kills == 0:
        problems.append("no import was killed, so this didn't test any interruption")
    if files(new) != before:
        problems.append("the originals have changed after the interruptions")

    for problem in problems:
        print(f"PROBLEM: {problem}")
    print("Everything is fine." if not problems else f"{len(problems)} problems.")
    print(f"The program's own words are in {first / 'log.txt'}")
    return bool(problems)


if __name__ == "__main__":
    sys.exit(main())
