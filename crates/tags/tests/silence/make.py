#!/usr/bin/env python3
"""Makes the files in this folder: a tenth of a second of silence each.

The tags are written with mutagen, using the names that Picard writes. Needs
ffmpeg and mutagen.
"""

import os
import subprocess

from mutagen.aiff import AIFF
from mutagen.apev2 import APEv2
from mutagen.id3 import ID3, TALB, TIT2, TPE1, TPE2, TPOS, TRCK, TXXX, UFID, USLT, TDRC, TDOR
from mutagen.mp4 import MP4
from mutagen.oggopus import OggOpus
from mutagen.oggvorbis import OggVorbis
from mutagen.wave import WAVE

os.chdir(os.path.dirname(os.path.abspath(__file__)))

ENCODERS = {
    "aac.m4a": ["-c:a", "aac"],
    "alac.m4a": ["-c:a", "alac"],
    "id3.mp3": ["-c:a", "libmp3lame"],
    "pcm.aiff": ["-c:a", "pcm_s16be"],
    "pcm.wav": ["-c:a", "pcm_s16le"],
    "tags.ogg": ["-c:a", "libvorbis"],
    "tags.opus": ["-c:a", "libopus"],
    "tags.wv": ["-c:a", "wavpack", "-sample_fmt", "s16p"],
}
for name, options in ENCODERS.items():
    source = ["-f", "lavfi", "-i", "anullsrc=r=44100:cl=stereo", "-t", "0.1"]
    quiet = ["-loglevel", "error", "-y", "-bitexact", "-map_metadata", "-1"]
    subprocess.run(["ffmpeg", *source, *quiet, *options, name], check=True)


def id3(tags):
    tags.add(TIT2(encoding=3, text="Jóga"))
    tags.add(TPE1(encoding=3, text="Björk"))
    tags.add(TALB(encoding=3, text="Homogenic"))
    tags.add(TPE2(encoding=3, text="Björk"))
    tags.add(TRCK(encoding=0, text="2/10"))
    tags.add(TPOS(encoding=0, text="1/1"))
    tags.add(TDRC(encoding=0, text="1997-09-22"))
    tags.add(TDOR(encoding=0, text="1997"))
    tags.add(UFID(owner="http://musicbrainz.org", data=b"recording"))
    tags.add(TXXX(encoding=3, desc="MusicBrainz Album Id", text="album"))
    tags.add(TXXX(encoding=3, desc="MusicBrainz Release Track Id", text="track"))
    tags.add(USLT(encoding=3, lang="eng", desc="", text="[00:01.00]La"))


tags = ID3()
id3(tags)
tags.save("id3.mp3")

for file in [AIFF("pcm.aiff"), WAVE("pcm.wav")]:
    file.add_tags()
    id3(file.tags)
    file.save()

for name in ["aac.m4a", "alac.m4a"]:
    file = MP4(name)
    file["\xa9nam"] = "Jóga"
    file["\xa9ART"] = "Björk"
    file["\xa9alb"] = "Homogenic"
    file["aART"] = "Björk"
    file["trkn"] = [(2, 10)]
    file["disk"] = [(1, 1)]
    file["\xa9day"] = "1997-09-22"
    file["\xa9lyr"] = "[00:01.00]La"
    file["----:com.apple.iTunes:ORIGINALDATE"] = b"1997"
    file["----:com.apple.iTunes:MusicBrainz Track Id"] = b"recording"
    file["----:com.apple.iTunes:MusicBrainz Album Id"] = b"album"
    file["----:com.apple.iTunes:MusicBrainz Release Track Id"] = b"track"
    file.save()

COMMENTS = {
    "TITLE": "Jóga",
    "ARTIST": "Björk",
    "ALBUM": "Homogenic",
    "ALBUMARTIST": "Björk",
    "TRACKNUMBER": "2",
    "DISCNUMBER": "1",
    "DATE": "1997-09-22",
    "ORIGINALDATE": "1997",
    "LYRICS": "[00:01.00]La",
    "MUSICBRAINZ_TRACKID": "recording",
    "MUSICBRAINZ_ALBUMID": "album",
    "MUSICBRAINZ_RELEASETRACKID": "track",
}
for file in [OggVorbis("tags.ogg"), OggOpus("tags.opus")]:
    for name, value in COMMENTS.items():
        file[name] = value
    file["MY OWN TAG"] = "kept"
    file.save()

APE_NAMES = {
    "ALBUMARTIST": "Album Artist",
    "TRACKNUMBER": "Track",
    "DISCNUMBER": "Disc",
    "DATE": "Year",
}
tags = APEv2()
for name, value in COMMENTS.items():
    tags[APE_NAMES.get(name, name)] = value
tags.save("tags.wv")
