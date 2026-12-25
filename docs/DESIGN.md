# Recension design

## Goal

One tool that imports, normalizes, indexes and maintains a music library, and
keeps a lossy copy small enough for a phone. It replaces `morg`, `tb sync-music`
and `fixup-flac-album`, and later Picard.

The app is Recension. The resampler crate is sincope. Both names may change.

## Decisions

| Topic | Decision |
|---|---|
| Codebase | New workspace, one GitHub repo with sincope in it. Reuse pieces of `morg`; do not grow it |
| Compiler | Latest stable. Nightly is allowed where it helps optimization |
| Frontends | GUI and CLI from the start, both over `engine` |
| GUI toolkit | GPUI with `gpui-component`, through the `gpui-kit` crate. Iced is the fallback |
| GUI look | The [mockups](https://claude.ai/artifact/A2NyNGKyQYZVKKjviGwqxA), in the kit's default light and dark themes until there is a brand |
| First page | The album shelf. A setting changes it |
| Release matching | Part of import, which picks the best release and lets you change it. Also works on its own, for albums already in the library |
| CLI | Interactive session like fdisk, plus plain commands for scripts |
| Library format | FLAC, 16-bit, 44.1kHz (standard) or 48kHz (accepted). ALAC and WAV become FLAC |
| Sample rates | Divide evenly: see the table below |
| Resampling | Always sincope, including the 44.1 to 48kHz step before Opus encoding |
| Lossy sources | MP3, AAC, Opus etc. are copied unchanged, never re-encoded |
| Existing hi-res files | Normalized too |
| Lossy copy | Opus audio (VBR, 96 kbit/s by default), AVIF folder covers, a small JPEG cover in each encoded song. Other images are left out, everything else is copied |
| Leftovers in the lossy copy | Delete what we encoded. Trash what we copied or don't recognise, and say so |
| Outdated lossy file | Re-encode and replace the whole file |
| Outside tag changes | Added fields kept. Changed or deleted: show and offer to restore |
| Duplicates on import | Ask |
| Originals after import | Left in place. A setting trashes them instead |
| Lyrics conflict | Look for an online version, then ask |
| Undo | Within a session only, not saved |
| Config | One TOML file, edited through either frontend |
| Phone transfer | Out of scope; stays a manual rsync |

### Sample rates

| Source | Becomes | Ratio |
|---|---|---|
| 44.1, 48 | unchanged | |
| 88.2, 176.4, 352.8 | 44.1 | 1/2, 1/4, 1/8 |
| 96, 192, 384 | 48 | 1/2, 1/4, 1/8 |
| anything else | unchanged, and reported | |

sincope has no filters for 352.8 and 384 yet, so those are unchanged too.

Bit depth is separate: a 24-bit file at 44.1 or 48kHz becomes 16-bit without resampling.

## Workspace

    crates/
      core       types, tag mapping, naming, planning rules. No I/O
      tags       read and write tags
      codec      FLAC, Opus, AVIF, format normalization
      web        finds lyrics on lrcmux and covers in the Cover Art Archive
      index      SQLite database
      match      compares an album with MusicBrainz releases and picks one. No I/O
      musicbrainz  asks MusicBrainz about releases with `musicbrainz-api`, keeps the answers
      engine     plans and runs operations, emits progress events
      testkit    fakes and fixture generators
      sincope    resampler, published to crates.io; knows nothing about the app
    apps/
      cli
      gui

`match` and `musicbrainz` know nothing about import, so that library albums can be
matched too.

## The index

SQLite, stored on the SSD, outside the library. For each file it holds path, size,
modified time, change time, audio hash and tags.

It starts as a record of what is on disk, so deleting it only costs a rescan, a new lossy
copy and the MusicBrainz releases that someone chose by hand. When the app first writes tags, it also stores the values each file is *supposed* to
have. From then on it is not a disposable cache: back it up before each schema
migration, and allow rebuilding it by accepting the tags on disk as the new baseline.

Change detection: re-read a file if its size, modified time or change time (ctime)
differs from the index in either direction. Programs can set the modified time back,
but not the change time. A rename or chmod also moves it, which costs one extra read.

FLAC audio hash: the MD5 in STREAMINFO, which is free to read. It is a claim until
the audio is decoded and checked.

## Reading tags

FLAC metadata is read by our own small reader. lofty 0.26.0 silently drops comments
that are not valid `KEY=value` UTF-8, and keeps only the last of two comment blocks,
so it cannot tell us what a rewrite would lose. Opus, Vorbis and Speex have the same
comments, so they share that reader. lofty reads every other format.

## Changing tags

`recension_tags::retag` turns a file into one with other tags, in memory. The sound stays
the same to the last byte, and so does everything else that isn't a tag we know.

- FLAC, Opus, Vorbis and Speex: our own writer. Damaged comments are written back as they
  were. In FLAC, ID3 tags go away: their pictures become proper ones, and `stray_tags`
  gives the fields that only they have.
- MP3 and AAC: lofty takes the ID3 tag apart and puts it together again. Only frames whose
  tags changed are replaced. ID3v1 and APE tags at the end stay.
- MP4: lofty moves the sound when the tags grow. We check that every offset still leads to
  the same place.
- The result is always read again. If a tag didn't survive, or a file is too unusual to be
  sure, that's an error and there is no new file.

## Converting

`Audio::conversion` says which FLAC file a song becomes, and `recension_codec::to_flac`
makes it, in memory. Going down to 16 bits adds triangular dither without noise shaping,
unless every sample fits already, like in files that are 24-bit in name only. The noise is
the same every time, so a song always gives the same file. The new file is decoded again
and compared with the samples that went into the encoder.

## Release matching

Two questions, one after the other, so that a matching label can't make up for the
wrong songs:

1. Is it the right album? Song titles, lengths, album title and artist.
2. Which edition? Exact lengths, barcode, ISRCs, date, catalogue number, label and
   medium. Country hardly counts, because it's often wrong in files.

| Result | When |
|---|---|
| Picked | One edition clearly fits best |
| Check this | Several fit equally well, or the best doesn't fit well |
| Confirm | Tracks are missing or extra |
| No match | Nothing fits |
| Kept | The files already have the ID of a release. It may come with a warning |

Preferred countries settle ties (US and worldwide, unless changed), then the earliest
date. Videos in a set don't count as missing. A release without lengths or a barcode is
unknown, not wrong.

Until something writes tags, the index remembers which release each album is. A release
that someone chose always stays. Ours goes away when the album gets another track or an
ID of its own. An ID in the files stays too, and is only checked when someone asks.

Changing a release shows all editions, the tracks next to the files, and the tags that
would change. Looking something up by words or by a link remembers nothing until someone
chooses a release.

The `musicbrainz-api` crate talks to MusicBrainz. It waits two seconds between requests,
shares that pace between all our programs, and tries for up to ten minutes when
MusicBrainz is busy. "Busy" is never taken for "nothing found". On top of that, answers are
kept in `~/.cache/recension`: searches for 7 days, releases for 30. We send titles, artists,
barcodes, track lengths and release IDs, and nothing else from the files.

## Tags and names

A release gives a song the same tags as Picard does by default, including producers,
performers, writers and other credits. Unlike Picard, mastering and recording engineers
count as engineers, and genres are on: up to five, those with the most votes first. If
nobody voted for the song or the album, the genres of the artist are used. Credits and
genres take one more request for each album, once its release is certain. Everything the
release says nothing about stays, and any tag can be kept.

`core::names` turns tags into paths, with a template like the one of `morg`:

    $AlbumArtist/{($OriginalReleaseYear) }$AlbumTitle/{Disc $DiscNumber$IsMultiDisc/}$TrackPosition - $TrackTitle

A part in `{}` disappears if one of its tags is missing. Without any other tag, the song
can't be named. A slash in a tag becomes `∕`, and other troublesome characters become
lookalikes. Names are at most 240 bytes long. Unknown variables are errors, so that typing
mistakes show up in the settings and not in the library.

## Lyrics and covers

`core::lyrics` decides which lyrics a song gets from its tags and the files next to it.
Texts count as the same if they only differ in spaces, details like `[ar:Björk]` or the
times of single words.

| The song has | Result |
|---|---|
| timestamps, and all of those agree | Those |
| timestamps that disagree | Look online, otherwise ask |
| only text without timestamps | Look online, otherwise keep it |
| nothing | Look online |

`web` asks lrcmux for lyrics with timestamps. If they go on for more than 5 seconds after
the song has ended, they're for another version, and count as not found. Lyrics files in
an unclear encoding are reported instead of guessed.

A cover is the image in the folder, then the one inside the songs. Only without both, `web`
asks the Cover Art Archive for the front of the release at 1200 pixels, and then for the
one of its release group.

A busy or broken server is never taken for "nothing found".

## Import

`core::import` decides where files go, `engine::import` asks everything online and collects
the answers of the user, and `engine::import::run` changes the disk.

Before anything changes:

1. Scan the library. This also notices if it isn't mounted. Finish an interrupted import.
2. Read the new folders and group them into albums, like the library. Data that is only
   in a FLAC's ID3 tags counts as a normal tag.
3. Match each album to a release. Only missing or extra tracks, or no match at all, need
   an answer. Close calls are marked. The user can also keep the album's own tags.
4. Get credits, genres, lyrics and a cover for that release.
5. Plan every file. Refuse names that only differ in case, and names that are taken. Ask
   if the library already has the album or another folder for the artist.

Then, for one album after the other:

6. Read each song into memory, and check that it's still the file from the plan. Decode
   it, which checks its MD5, convert it if necessary, and tag it. Write the result to the
   work folder on the SSD, `~/.local/state/recension/import`. Originals are only read.
7. Record in the index that the album is ready.
8. Copy it to a hidden folder in the library, sync, read it back and compare. The system
   is asked to forget its copy in memory first. ZFS ignores that, but has its own checksums.
9. Trash the album that it replaces, if there is one.
10. Rename the files into place, never over another file.
11. Update the index in one transaction. Trash the originals if that's enabled.

Until step 7, an interruption leaves the library as it was. After it, the next import
finishes the album: each step can tell whether it has happened, by comparing with the files
in the work folder. If a step fails without an interruption, those before it are undone.
A test stops an import before and after every single step.

Converted songs lose the pictures inside of them, because the cover is a file. Songs that
aren't converted keep theirs. There is no way to check the sound of lossy files.

Editing a song in the library works the same way, except for steps 9 and 10. The new
version is renamed over the old one, so there's a complete song at any time. The old one
keeps a second name in the hidden folder until the album is done, in case a step fails.
It doesn't go to the trash, because its sound is still there.

## Editing and fixing

`engine::edit` changes albums that are in the library already, with the same steps as an
import. Opening an album scans its folder again, so that nobody works with old tags. It
can look for what the album lacks:

| Lacks | Gets |
|---|---|
| lyrics with timestamps | Those from a `.txt` file or lrcmux, in the tags and an `.lrc` file |
| a cover file | The picture inside of the songs, or one from the Cover Art Archive |
| MusicBrainz IDs | All tags of the release that someone chose, or that fits best |
| title, artist, album or track number | The same |
| clean tags | FLAC files lose damaged comments, and ID3 tags become normal ones |

A release whose tracks don't fit has to be confirmed first. Until then, it isn't used, but
everything else can go ahead. Any tag can be set, removed or kept by hand, and so can lyrics
and covers. The plan shows each tag before and after, and each file.

Only songs whose tags change are written. Songs keep their names, even with another title.
The tags of WAV, WavPack, Monkey's Audio, DSD and Musepack files can't be written, and
neither can those behind a link, because the link would become a file. Old covers and
lyrics files go to the trash.

A change can be undone until Recension is closed, unless another program has changed the
same files since. It remembers the old tags, covers and lyrics in memory, and writes them
back like any other change.

## Lossy copy

`core::lossy` decides what to do, without any I/O. A file is current if everything
that went into it is the same as when we made it, and the file itself hasn't changed
since. For songs that is the size, modified time, checksum, tags, cover and settings.
For other files it is the size and both times.

- Encode to a temporary name in the destination, then rename.
- Encode in parallel, but let only one thread use the HDD, which holds both the
  library and the copy.
- Before renaming, record what goes where. After an interruption, that tells our
  finished files from someone else's. Interrupting loses only files in progress.
- Check each file again right before changing it. Skip it if it's not as planned.
- If anything has failed, trash the outdated encoded files instead of deleting them.
  One of them may be all that's left of a song that got renamed and damaged.
- Nothing is taken over from `tb`. The first run makes everything.
- Rename instead of re-encoding when a source only moved.
- If several files would get the same name, skip all of them and say so. Compare
  without case, like Android does.
- Refuse to run if the source is missing or empty.
- Remove nothing that belongs to a folder or song that can't be read.
- Ask before running a plan, and ask again before removing more than a tenth of the files in the destination.
- If the trash doesn't work, leave the file where it is.
- The folder must exist. Creating it could fill the wrong disk while the right one
  isn't mounted.

Songs without a cover in their folder keep their embedded cover at full size.
Otherwise it's at most 500 pixels wide or high.

## Normalizing the existing library

`core::convert` finds the songs that aren't 16-bit FLAC files at 44.1 or 48 kHz, and
`engine::convert` replaces them with the steps of an import, from 6 to 11. So each new file
is compared before the old one goes to the trash, and an interrupted album gets finished
the next time something changes the library.

- An album is converted completely or not at all. A damaged song stops only its own album.
- Songs keep their names, apart from the extension, and their tags and pictures. Tags that
  are only in a FLAC's ID3 tags become normal ones.
- The table for seeking and leftovers of a WAV file go away. A cue sheet inside of a file
  that gets another sample rate is an error, because its numbers would be wrong. Playlists
  and cue sheets next to the songs don't change, even if a song gets another extension.
- FLAC has no names for a few things in ALAC, WAV and AIFF files, like iTunes' account
  data. They're only in the old file.
- Unusual sample rates stay completely, even with 24 bits. Otherwise they'd get dither
  twice once we can convert them. For now, that includes 352.8 and 384 kHz.
- The old files take space until someone empties the trash. A plan only has the albums that
  fit, and says how many have to wait. Converting again continues.
- CD rips are left alone and stay checkable against AccurateRip.

## Encoders and wrappers

| Job | Library | Candidate crate |
|---|---|---|
| FLAC, both encoding and decoding | libFLAC | `libflac-sys` |
| Opus | libopusenc | `opusenc` |
| AVIF | libavif | `libavif-sys`, because `libavif` can't set `tune` |
| ALAC, WAV and AIFF decoding | | `symphonia` |
| Reflinks | | `reflink-copy` |
| Resampling | | `sincope`, in this workspace |
| Trash | freedesktop spec | our own, because `trash` is unmaintained (5.4.2 is final) |

After each FLAC encode, decode it and compare with the samples given to the encoder.

The rest of the app uses FLAC through one small interface, so that another library
can replace libFLAC later. Reading tags is separate and doesn't use libFLAC.

## Specs

- FLAC: RFC 9639
- Opus: RFC 6716. Opus in Ogg: RFC 7845. Ogg: RFC 3533
- Vorbis comments, with Picard's tag mapping. `MUSICBRAINZ_TRACKID` is the
  *recording* ID; `MUSICBRAINZ_RELEASETRACKID` is the track ID
- XDG Base Directory and freedesktop Trash
- LRC has no formal standard: write down the dialect we accept

## Code to reuse

- `morg`: the syntax and tests of `template.rs`; the `lrcmux` crate
- `music_organizer`: the plan-then-perform sync structure and `MockFs`
- `tb`: encoder settings and file-type rules only

## Bugs to turn into tests

Reproduced in `tb sync-music`:

1. An empty source deletes the whole destination
2. A truncated file in the destination is skipped as up to date
3. A same-size edit to a copied file is never synced
4. A source replaced by a file with an older modified time is never synced

Read in the code, not reproduced:

5. `morg`: two tracks rendering to one path overwrite each other
6. `morg`: `.lrc` and `.txt` with the same stem, only one is seen
7. `morg`: `TrackArtist`, `ReleaseDate`, `ReleaseYear`, `ParentalAdvisory` never set
8. `tb`: `song.flac` and `song.opus` in one folder map to the same output
9. `music_organizer`: dither is added even when the format does not change

## Testing

- `core` is pure: unit and property tests, no disk
- Clock, network, trash, encoders and filesystem are traits with fakes
- Fixtures are generated tiny files; no music in the repo
- Crash tests: stop after every action, restart, check that nothing is lost
- Real-filesystem tests on btrfs and ZFS for clone and rename behaviour

## Order

1. sincope, planned separately
2. `core`, `tags`, `index`, and a read-only library view in both frontends. Does not wait for sincope
3. The new window: browsing, settings and lists of what to fix
4. Lossy copy
5. Matching
6. Import and normalization
7. Editing and fixing, including another release for an album in the library
