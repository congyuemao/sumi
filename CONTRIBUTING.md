# Contributing to sumi

[简体中文](CONTRIBUTING.zh-CN.md)

sumi is maintained by one person in their spare time.

## Reporting problems

Please open an issue with:

- the sumi version (Others → About sumi) and your Windows version;
- the steps that reproduce the problem;
- what you expected and what happened instead;
- after a crash, the crash log (the newest file in `%LOCALAPPDATA%\sumi\logs\`; the status bar also shows its location on the next start). You may want to read it before attaching it.

For problems with a particular file, attaching the file helps most. If you cannot share it, describe it instead (size, number of layers, which layer types it uses).

## Translations

Interface texts live in `crates/sumi-app/src/i18n/lang/<language>.txt`, one `Chinese source text = translation` per line. Pull requests that improve translations are welcome. Keep the source text's placeholders such as `{name}` and the `&` menu mnemonics.

## Code

Small fixes can go straight to a pull request. For larger changes (new features, changes to existing behavior, new dependencies) please open an issue first so no work is wasted.

Before submitting, please run:

```
cargo fmt --all
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

- Changes that affect pixels or file contents should come with tests.
- Code, images, materials or texts taken from PaintTool SAI or other closed-source software are not accepted.
- Contributions are released under this repository's MIT license.
