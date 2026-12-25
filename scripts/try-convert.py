#!/usr/bin/env python3
"""Converts copies of real albums in a throwaway library, and checks the result.

Usage: try-convert.py RECENSION WORK_FOLDER ALBUM_FOLDER...

The albums are only read. Everything else happens in WORK_FOLDER, which must not exist
yet. Needs `flac` and `metaflac`, and nothing goes online.

1. Convert all albums, and compare tags, pictures and lengths with the originals.
2. Do it again from the start, but kill the program at random moments, and just when the
   files of an album are being exchanged. Each time, make sure that every original is
   still there, either in the library or in the trash.
3. Compare the libraries.
"""

import hashlib
import json
import os
import random
import shutil
import sqlite3
import subprocess
import sys
import time
from pathlib import Path


# How many libraries to interrupt, and how often each.
ROUNDS, KILLS = 2, 8


def digest(path):
    with open(path, "rb") as file:
        return hashlib.file_digest(file, "sha256").hexdigest()


def files(folder):
    return {str(path.relative_to(folder)): digest(path)
            for path in folder.rglob("*") if path.is_file()}


def metaflac(path, *arguments):
    command = ["metaflac", *arguments, str(path)]
    return subprocess.run(command, capture_output=True).stdout


def about(path):
    """Everything that has to survive: tags, front cover and length."""
    tags = sorted(metaflac(path, "--export-tags-to=-").splitlines())
    picture = hashlib.sha256(metaflac(path, "--export-picture-to=-")).hexdigest()
    samples, rate = metaflac(path, "--show-total-samples", "--show-sample-rate").split()
    return tags, picture, int(samples) / int(rate)


def count(folder):
    return len(os.listdir(folder)) if folder.exists() else 0


def has_unfinished(database):
    tables = "SELECT 1 FROM sqlite_schema WHERE name = 'arriving'"
    return database.execute(tables).fetchone() and database.execute(
        "SELECT 1 FROM arriving").fetchone()


def main():
    program, work, *albums = sys.argv[1:]
    program, work = Path(program).resolve(), Path(work).resolve()
    work.mkdir(parents=True)

    def home(name):
        """A home folder with these albums in its library."""
        folder = work / name
        (folder / ".config/recension").mkdir(parents=True)
        (folder / ".config/recension/config.toml").write_text("library = '~/music'\n")
        for number, album in enumerate(albums):
            target = folder / "music" / f"{number:02} {Path(album).name}"
            target.parent.mkdir(exist_ok=True)
            subprocess.run(["cp", "-r", "--reflink=auto", album, target], check=True)
        return folder

    def start(folder, *arguments, **options):
        # Otherwise it would find the real settings.
        environment = {name: value for name, value in os.environ.items()
                       if not name.startswith("XDG_")} | {"HOME": str(folder)}
        return subprocess.Popen([program, *arguments], env=environment,
                                stdin=subprocess.DEVNULL, **options)

    def convert(folder):
        with open(folder / "log.txt", "ab") as log:
            return start(folder, "convert", "--yes", stdout=log, stderr=log)

    def ask(folder, *arguments):
        process = start(folder, *arguments, stdout=subprocess.PIPE)
        return json.loads(process.communicate()[0])

    problems = []
    first = home("first")
    music, trash = first / "music", ".local/share/Trash/files"
    before = files(music)
    start(first, "scan", stdout=subprocess.DEVNULL).wait()
    wanted = ask(first, "tracks", "--problem", "format", "--json")["tracks"]
    old = {track["path"]: about(music / track["path"])
           for track in wanted if track["codec"] == "FLAC"}
    started = time.monotonic()
    code = convert(first).wait()
    duration = time.monotonic() - started
    left = {track["path"] for track in ask(first, "tracks", "--problem", "format", "--json")["tracks"]}
    result = files(music)
    print(f"Converting {len(wanted) - len(left)} of {len(wanted)} songs took {duration:.1f} s "
          f"and ended with {code}.")
    trashed = files(first / trash)
    gone = set(before.values()) - set(result.values()) - set(trashed.values())
    if gone:
        problems.append(f"{len(gone)} originals are gone")
    unexpected = {name for name in before.keys() & result.keys()
                  if before[name] != result[name]} - {track["path"] for track in wanted}
    if unexpected:
        problems.append(f"these had nothing to convert: {sorted(unexpected)[:20]}")

    size = [0, 0]
    for path, (tags, picture, length) in old.items():
        if path in left:
            continue
        new = music / path
        new_tags, new_picture, new_length = about(new)
        if new_tags != tags:
            problems.append(f"{path} has other tags: {set(new_tags) ^ set(tags)}")
        if new_picture != picture:
            problems.append(f"{path} has another picture")
        if abs(new_length - length) > 0.001:
            problems.append(f"{path} has another length: {length} s → {new_length} s")
        if subprocess.run(["flac", "-ts", str(new)], capture_output=True).returncode:
            problems.append(f"{path} is damaged")
        size[1] += new.stat().st_size
    size[0] = sum(path.stat().st_size for path in (first / trash).rglob("*") if path.is_file())
    print(f"The originals have {size[0] / 1e6:.0f} MB, the new FLAC files {size[1] / 1e6:.0f} MB.")

    kills = halfway = 0
    for number in range(ROUNDS):
        second = home(f"killed-{number}")
        for turn in range(KILLS):
            seen = count(second / trash)
            process = convert(second)
            if turn % 2:
                # Exchanging the files of an album takes only a moment, so wait for it.
                while process.poll() is None and count(second / trash) == seen:
                    time.sleep(0.0002)
            else:
                # Each one continues where the last one stopped, so most should be short.
                try:
                    process.wait(timeout=random.uniform(0, duration / 4))
                except subprocess.TimeoutExpired:
                    pass
            if process.poll() is not None:
                break  # It was done before we could stop it.
            process.kill()
            process.wait()
            kills += 1
            # Then the index still has a list of files to exchange.
            index = second / ".local/share/recension/index.db"
            if index.exists():
                with sqlite3.connect(index) as database:
                    if has_unfinished(database):
                        halfway += 1
            there = set(files(second / "music").values())
            in_trash = set(files(second / trash).values()) if (second / trash).exists() else set()
            gone = set(before.values()) - there - in_trash
            if gone:
                problems.append(f"{len(gone)} originals are gone after a kill in {second.name}")
            print(f"Killed: {len(in_trash)} originals in the trash")
        # Whatever is left has to work without interruptions.
        convert(second).wait()
        after = files(second / "music")
        if after != result:
            different = {name for name in after.keys() | result.keys()
                         if after.get(name) != result.get(name)}
            problems.append(f"{second.name} has other files: {sorted(different)[:20]}")
        leftovers = files(second / ".local/state/recension/import")
        if leftovers:
            problems.append(f"{len(leftovers)} files are left in {second.name}'s work folder")
        if not problems:
            # These take a lot of space.
            shutil.rmtree(second)
    print(f"{kills} kills, {halfway} of them while an album was on its way.")
    if halfway == 0:
        problems.append("it was never killed while an album was on its way")

    for problem in problems:
        print(f"PROBLEM: {problem}")
    print("Everything is fine." if not problems else f"{len(problems)} problems.")
    print(f"The program's own words are in {first / 'log.txt'}")
    return bool(problems)


if __name__ == "__main__":
    sys.exit(main())
