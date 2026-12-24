# NexSSH changes to vt100

This copy of [vt100 0.18.1](https://crates.io/crates/vt100/0.18.1) retains the upstream MIT license in `LICENSE`.

The local changes let NexSSH assign an OSC 8 target to cells as they are written. Targets are shared across cells in the same link and follow the cells through moves, resizing and scrollback. Clearing or overwriting a cell drops its target. The terminal client handles OSC 8 parsing and decides which URLs it can open.

Width changes reflow wrapped lines in the primary grid and its scrollback. The alternate grid retains row-based resizing for full-screen applications.

Cells store up to six UTF-8 bytes inline. Longer combining sequences use the same optional storage as OSC 8 metadata, with copy-on-write for shared cells. This keeps the original 22-byte buffer available without reserving it for every column of every row.
