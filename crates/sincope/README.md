# sincope

Sample rate conversion for fixed ratios in pure Rust, with filters built at compile time.

It has no dependencies, needs no operating system and is meant to be fast. It isn't usable yet: so far it can design filters, but not run them.

- [How it works](docs/maths.md): the maths, with diagrams
- [Design](docs/design.md): the layers, and what was decided
- [Compared with the original](docs/from-dasp-fixed.md): what stayed and what changed from the interpolator this grew out of

## Licence

Either [MIT](LICENSE-MIT) or [Apache 2.0](LICENSE-APACHE), whichever you prefer.
