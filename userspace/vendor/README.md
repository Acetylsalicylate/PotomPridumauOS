# MP3 decoder dependencies

The userspace demo uses the packaged sources of [nanomp3](https://crates.io/crates/nanomp3/0.2.0) and [nanomp3-core](https://crates.io/crates/nanomp3-core/0.2.0).
They are available under MIT or Apache-2.0 and retain their license files.
The upstream lockfiles and large upstream test audio fixture are omitted.

| crates.io release archive | SHA-256 |
| --- | --- |
| `nanomp3-0.2.0.crate` | `acd9a8d0592a17ee5211aae2f976e6dc2f6846135d1f49665b3f19a7afd23435` |
| `nanomp3-core-0.2.0.crate` | `63fa2238e662d3d3c1a71168b3278f23422cf9bf76f6943ee6b1c2581d74eb5c` |

The kernel uses [lamfat](https://crates.io/crates/lamfat/0.4.2) for the FAT32
data volume. The no-std build uses `bitflags` and `log`.
The local `lamfat` patch reserves a rename destination before removing the
source, updates the parent entry of moved directories, and releases a newly
allocated directory cluster when its parent is full. Short-name generation
handles a UTF-8 character at the start of the long name.

| crates.io release archive | SHA-256 |
| --- | --- |
| `lamfat-0.4.2.crate` | `e63196e3c4f2b76a2ed28ef28ac24b58ad09df12dda29be4ccc0ddf7090b0f53` |
| `bitflags-2.12.1.crate` | `84d7ced0ae9557296835c32bf1b1e02b44c746701f898460fb000d7eaa84f00a` |
| `log-0.4.32.crate` | `953f07c43838f8e6f9758cab68bf5bed85465e7587ebe0b823f1bcd81978ad3a` |
