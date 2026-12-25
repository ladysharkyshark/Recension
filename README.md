# Recension

A music library manager in Rust, with a GUI and a CLI over one shared engine. Early days.

[The design](docs/DESIGN.md) explains the plan.

## Trying it

It can scan a library, show what's missing and fix it, find releases on MusicBrainz, import
new albums, and make a small copy for a phone.
Before it changes anything in the library, it shows every tag and file, and asks.

```sh
cargo install --path apps/cli
cargo install --path apps/gui
```

`recension-gui` opens a window, which asks for your music folder the first time.
`recension` opens a prompt, and `recension --help` lists the commands for scripts.
There you set the folder with `recension config library /path/to/your/music`.

New albums come into the library like this:

```sh
recension import --dry-run ~/Downloads/new  # shows every file and tag, and changes nothing
recension import ~/Downloads/new            # asks before it does anything
```

They get tags, credits and genres from MusicBrainz, lyrics from lrcmux, and a cover from
the Cover Art Archive if they have none. High sample rates become 44.1 or 48 kHz. MP3s and
other lossy songs only get new tags. Tags that MusicBrainz doesn't know, like comments,
stay unless you remove them with `--remove-tag`. Your files stay where they are, unless you run
`recension config trash-originals true`.

In the window, drop folders anywhere to get to the same steps, one page after the other.

If something interrupts an import, the next one finishes it first.

Every song is checked for damage first, and FLAC files without an audio checksum get one, so
that damage can be noticed later.

Albums in the library can be fixed and edited:

```sh
recension fix lyrics --dry-run             # shows what it finds for all songs without lyrics
recension fix cover mbid a12               # only these problems of one album
recension edit a12                         # shows its tags, and asks for changes
recension edit t345 --set "GENRE=Shoegaze" --lyrics ~/song.lrc
```

The sound stays the same, and old covers and lyrics files go to the trash. At the prompt, `u`
undoes the last change, until you quit.

In the window, the pages below "To fix" look for what an album lacks, or what the first 50
lack. "Edit" on any album or song changes everything by hand. Both show each change before
writing it, and "Undo" at the bottom takes the last one back.

Songs that are in the library already can get the same format as new ones:

```sh
recension convert --dry-run  # shows what would change
recension convert a12        # one album, or everything without an ID
```

They keep their tags, pictures and names, apart from the extension. The old files go to the
trash, so the space only gets free once you empty it. If there isn't enough for everything,
convert again afterwards. In the window, this is on the "Format" page.

For the phone, songs become Opus files and covers become AVIF files:

```sh
mkdir ~/phone
recension config lossy-copy ~/phone
recension sync --dry-run
recension sync
```

The window has a page for the same thing.

Then copy that folder to the phone, for example with `rsync --exclude='.Trash-*'`.
Use a folder only for this, because `sync` moves everything it doesn't recognise to
the trash, after asking.

It can also find out which MusicBrainz release each album is:

```sh
recension match                  # all albums that have no release ID yet
recension match a12              # compare one album with all its editions
recension match ~/Downloads/new  # any folder with music
recension release a12 https://musicbrainz.org/release/…
```

In the window, "MusicBrainz IDs" lists the albums without one. "Change the release" on an
album compares its editions, and writes the tags of the one you choose.

It remembers the releases, and `recension fix mbid` writes their tags. For this it sends
titles, artists, barcodes, track lengths and release IDs to MusicBrainz.

The settings are in `~/.config/recension/config.toml`. You can edit that file, or use the
window or `recension config`, which leave your comments alone.

## The rest

The workspace also holds [`sincope`](crates/sincope), a standalone sample rate converter.

## Development

`nix develop` opens a shell with Rust and everything else the workspace needs, on x86-64 Linux.
