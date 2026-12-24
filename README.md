# Recension

A music library manager in Rust, with a GUI and a CLI over one shared engine. Early days.

[The design](docs/DESIGN.md) explains the plan.

## Trying it

It can scan a library, show what's missing, find releases on MusicBrainz, and make a
small copy for a phone.
It doesn't change any music in the library yet.

```sh
cargo install --path apps/cli
cargo install --path apps/gui
```

`recension-gui` opens a window, which asks for your music folder the first time.
`recension` opens a prompt, and `recension --help` lists the commands for scripts.
There you set the folder with `recension config library /path/to/your/music`.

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
album compares its editions, and shows which tags would change.

It remembers the releases, but doesn't write them into the files yet. For this it sends
titles, artists, barcodes, track lengths and release IDs to MusicBrainz.

The settings are in `~/.config/recension/config.toml`. You can edit that file, or use the
window or `recension config`, which leave your comments alone.

## The rest

The workspace also holds [`sincope`](crates/sincope), a standalone sample rate converter.

## Development

`nix develop` opens a shell with Rust and everything else the workspace needs, on x86-64 Linux.
