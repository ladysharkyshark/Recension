# Recension

A music library manager in Rust, with a GUI and a CLI over one shared engine. Early days.

[The design](docs/DESIGN.md) explains the plan.

## Trying it

It can scan a library and show what's missing. It doesn't change any music yet.

```sh
cargo install --path apps/cli
cargo install --path apps/gui
recension config library /path/to/your/music
```

`recension-gui` opens a window. `recension` opens a prompt, and `recension --help`
lists the commands for scripts.

The settings are in `~/.config/recension/config.toml`. You can edit that file, or use
`recension config`, which leaves your comments alone.

## The rest

The workspace also holds [`sincope`](crates/sincope), a standalone sample rate converter.

## Development

`nix develop` opens a shell with Rust and everything else the workspace needs, on x86-64 Linux.
