# Recension

A music library manager in Rust, with a GUI and a CLI over one shared engine. Early days.

[The design](docs/DESIGN.md) explains the plan.

## Trying it

It can scan a library, show what's missing, and make a small copy of it for a phone.
It doesn't change any music in the library yet.

```sh
cargo install --path apps/cli
cargo install --path apps/gui
recension config library /path/to/your/music
```

`recension-gui` opens a window. `recension` opens a prompt, and `recension --help`
lists the commands for scripts.

For the phone, songs become Opus files and covers become AVIF files:

```sh
mkdir ~/phone
recension config lossy-copy ~/phone
recension sync --dry-run
recension sync
```

Then copy that folder to the phone, for example with `rsync --exclude='.Trash-*'`.
Use a folder only for this, because `sync` moves everything it doesn't recognise to
the trash, after asking.

The settings are in `~/.config/recension/config.toml`. You can edit that file, or use
`recension config`, which leaves your comments alone.

## The rest

The workspace also holds [`sincope`](crates/sincope), a standalone sample rate converter.

## Development

`nix develop` opens a shell with Rust and everything else the workspace needs, on x86-64 Linux.
