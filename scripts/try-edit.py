#!/usr/bin/env python3
"""Fixes and edits copies of real albums, and checks the result.

Usage: try-edit.py [--offline] RECENSION WORK_FOLDER ALBUM_FOLDER...

The albums are only read. Everything else happens in WORK_FOLDER, which must not exist
yet. Needs `flac`, `metaflac` and `ffmpeg`. The program asks MusicBrainz, lrcmux and the
Cover Art Archive about the albums. With --offline, it skips the first step instead.

1. Take covers, lyrics and MusicBrainz IDs away from the copies, and let `fix` find them.
2. Change a tag of every song, undo that, and compare everything with the state before.
3. Do the same change again, but kill the program at random moments. Every song has to have
   its old or its new version, and trying again has to end like without interruptions.
"""

import hashlib
import json
import os
import random
import re
import shutil
import subprocess
import sys
import time
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

KILLS = 25
SONGS = {".flac", ".mp3", ".m4a", ".opus", ".ogg"}
CHANGE = "RECENSIONTEST=first; second"


def songs(folder):
    return sorted(it for it in folder.rglob("*") if it.suffix.lower() in SONGS and it.is_file())


def output(*command):
    return subprocess.run(command, capture_output=True, text=True, check=True).stdout


def sound(path):
    """A checksum of the encoded sound, and an error if it can't be decoded."""
    decode = ["ffmpeg", "-v", "error", "-i", str(path), "-map", "0:a", "-f", "md5", "-"]
    result = subprocess.run(decode, capture_output=True, text=True)
    # Its messages have addresses in them that are different each time.
    return result.stdout.strip(), re.sub(r"0x[0-9a-f]+", "", result.stderr).strip()


def tags(path):
    if path.suffix.lower() == ".flac":
        return output("metaflac", "--export-tags-to=-", str(path))
    command = ["ffprobe", "-v", "error", "-show_entries", "format_tags:stream_tags"]
    # The order of ID3 tags has no meaning, and it can change.
    return json.loads(output(*command, "-of", "json", str(path)))


def is_damaged(path):
    """Whether a FLAC file fails its own test. ffmpeg is less strict."""
    if path.suffix.lower() != ".flac":
        return False
    return subprocess.run(["flac", "-ts", str(path)], capture_output=True).returncode != 0


def each(function, paths, root):
    with ThreadPoolExecutor() as pool:
        return {str(path.relative_to(root)): it for path, it in zip(paths, pool.map(function, paths))}


def others(folder):
    """Everything that isn't a song."""
    skipped = set(songs(folder))
    paths = (it for it in folder.rglob("*") if it.is_file() and it not in skipped)
    return {str(it.relative_to(folder)): hashlib.sha256(it.read_bytes()).hexdigest() for it in paths}


def fix(music, start, albums, total):
    lacking = 0
    for path in list(music.rglob("*")):
        if path.suffix.lower() in {".lrc", ".jpg", ".jpeg", ".png", ".webp"}:
            path.unlink()
        elif path.suffix.lower() == ".flac":
            lacking += 1
            names = ["ALBUMID", "TRACKID", "RELEASETRACKID", "ARTISTID", "ALBUMARTISTID"]
            names = [f"--remove-tag=MUSICBRAINZ_{name}" for name in names]
            subprocess.run(["metaflac", *names, "--remove-tag=LYRICS", str(path)], check=True)
            subprocess.run(["metaflac", "--remove", "--block-type=PICTURE", str(path)], check=True)
    started = time.monotonic()
    start("scan").wait()
    code = start("fix", "lyrics", "cover", "mbid", "tags", "-y").wait()
    print(f"Fixing took {time.monotonic() - started:.1f} s and ended with {code}.")
    fixed = sum("MUSICBRAINZ_ALBUMID" in tags(it) for it in songs(music) if it.suffix == ".flac")
    covers = len({it.parent for it in music.rglob("cover.*")})
    lyrics = len(list(music.rglob("*.lrc")))
    print(f"{fixed} of {lacking} FLAC songs have IDs again. "
          f"{covers} of {albums} albums have covers, {lyrics} of {total} songs lyrics.")


def main():
    is_offline = sys.argv[1] == "--offline"
    program, work, *albums = sys.argv[1 + is_offline:]
    program, work = Path(program).resolve(), Path(work).resolve()
    music, home = work / "music", work / "home"
    (home / ".config/recension").mkdir(parents=True)
    (home / ".config/recension/config.toml").write_text(f"library = '{music}'\n")
    for number, album in enumerate(albums):
        shutil.copytree(album, music / f"{number:02} {Path(album).name}")
    environment = {name: value for name, value in os.environ.items()
                   if not name.startswith("XDG_")} | {"HOME": str(home)}

    def start(*arguments, text=None):
        with open(home / "log.txt", "ab") as log:
            process = subprocess.Popen([program, *arguments], env=environment, stdout=log,
                                       stderr=log, stdin=subprocess.PIPE)
        if text is not None:
            process.communicate(text.encode())
        else:
            process.stdin.close()
        return process

    problems = []
    sounds = each(sound, songs(music), music)
    # Recension refuses to change these, together with the rest of their album.
    tested = each(is_damaged, songs(music), music)
    damaged = {Path(name).parts[0] for name in tested if tested[name]}
    for album in sorted(damaged):
        print(f"{album} is damaged, so it has to stay the way it is.")
    fine = {name for name in sounds if Path(name).parts[0] not in damaged}

    def check(when):
        now = each(sound, songs(music), music)
        for name in sorted(sounds.keys() | now.keys()):
            if now.get(name) != sounds.get(name):
                problems.append(f"{when}, {name} sounds different: {now.get(name)}")
        if (music / ".recension-unfinished").exists():
            problems.append(f"{when}, something is unfinished")

    # 1.
    start("scan").wait()
    if not is_offline:
        fix(music, start, len(albums), len(sounds))
        check("after fixing")

    # 2.
    listed = subprocess.run([program, "albums", "--json"], env=environment, capture_output=True,
                            text=True, check=True).stdout
    names = [f"a{number + 1}" for number in range(len(json.loads(listed)["albums"]))]
    change = ["edit", *names, "--set", CHANGE, "-y"]
    before, before_others = each(tags, songs(music), music), others(music)
    prompt = f'e {" ".join(names)} --set "{CHANGE}" -y\n'
    start(text=prompt + "q\n").wait()
    after = each(tags, songs(music), music)
    changed = {name for name in before if before[name] != after[name]}
    print(f"An edit changed {len(changed)} of {len(before)} songs.")
    if changed != fine:
        problems.append(f"the edit changed the wrong songs: {sorted(changed ^ fine)[:5]}")
    start(text=prompt.replace(CHANGE, "RECENSIONTEST=third") + "u\nq\n").wait()
    if each(tags, songs(music), music) != after:
        problems.append("the tags are different after undoing")
    if others(music) != before_others:
        problems.append("other files are different after undoing")
    check("after undoing")

    # 3.
    started = time.monotonic()
    start(*[it.replace(CHANGE, "RECENSIONTEST=") for it in change]).wait()
    duration = time.monotonic() - started
    old = each(tags, songs(music), music)
    if old != before:
        problems.append("removing the tag again left something else")
    kills = halfway = 0
    for number in range(KILLS):
        # Each round goes into the other direction.
        value = CHANGE if number % 2 == 0 else "RECENSIONTEST="
        process = start(*[it.replace(CHANGE, value) for it in change])
        try:
            process.wait(timeout=random.uniform(0, duration))
            continue
        except subprocess.TimeoutExpired:
            process.kill()
            process.wait()
        kills += 1
        now = each(tags, songs(music), music)
        if now.keys() != old.keys():
            problems.append(f"songs are gone: {sorted(old.keys() ^ now.keys())[:5]}")
        mixed = [name for name in now if now[name] not in (old.get(name), after.get(name))]
        if mixed:
            problems.append(f"neither old nor new: {mixed[:5]}")
        halfway += 0 < sum(now.get(name) == old[name] for name in fine) < len(fine)
    print(f"Killed it {kills} times, {halfway} times in the middle of its changes.")
    if kills == 0:
        problems.append("nothing was killed, so this didn't test any interruption")
    start(*change).wait()
    if each(tags, songs(music), music) != after:
        problems.append("trying again after the interruptions ends differently")
    if others(music) != before_others:
        problems.append("other files are different after the interruptions")
    check("after the interruptions")

    for problem in problems:
        print(f"PROBLEM: {problem}")
    print("Everything is fine." if not problems else f"{len(problems)} problems.")
    print(f"The program's own words are in {home / 'log.txt'}")
    return bool(problems)


if __name__ == "__main__":
    sys.exit(main())
