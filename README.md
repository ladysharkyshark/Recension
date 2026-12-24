# Recension

A music library manager in Rust, with a GUI and a CLI over one shared engine. Early days.

[The design](docs/DESIGN.md) explains the plan.

## Trying it

It can scan a library and show what's missing. It doesn't change any music yet.

```sh
mkdir -p ~/.config/recension
echo 'library = "/path/to/your/music"' > ~/.config/recension/config.toml
cargo install --path apps/cli
recension
```

`recension` alone opens a prompt. `recension --help` lists the commands for scripts.

## The rest

The workspace also holds [`sincope`](crates/sincope), a standalone sample rate converter.
