# inno-data

An independent Rust library and command-line tool for inspecting a small subset
of legacy Inno Setup packages and recovering game data into a new directory.
Use it only with packages you have permission to inspect. Keep the output
separate from installed software. Extracted data is untrusted.

[Josh Lambert](https://joshlambert.xyz/) maintains inno-data at
[Centreville Tech](https://centrevilletech.com).

## Build and use

Use stable Rust 1.85 or newer and Cargo. All dependencies have Rust backends.
On a fresh checkout without a lockfile run `cargo generate-lockfile` once.

```sh
cargo test --locked
cargo build --release --locked
target/release/inno-data list package.exe
target/release/inno-data extract package.exe recovered --max-bytes 4000000000
target/release/inno-data list bundle.zip 'Example Setup.exe'
target/release/inno-data extract bundle.zip recovered-example 'Example Setup.exe'
```

Use the exact ZIP member name. Each call handles one installer. The library
exposes `Package::open(path, member)`, `version()`, `entries()`, and
`extract(new_dir, byte_budget)`. Use `extract_with_progress(new_dir, byte_budget, callback)` to track written
and total bytes. Returning an error from the callback cancels extraction.
The CLI writes tab-separated listings to
stdout and diagnostics to stderr. The output column shows the relative path to
be written or a dash for a skipped file. The last column shows nonempty
auxiliary string fields as zero-based slot and value pairs. These can include
task and platform conditions. The reader does not evaluate them.

The output tree maps the literal app and temporary directory constants to
`app/` and `tmp/`. All members of a case-insensitive destination collision go
under `variants/<zero-based index>/` with their full relative paths. No variant
is chosen automatically. Unique conditional files are also extracted.
This tree is a collection of payloads. It does not represent a completed
installation.

## Scope and safeguards

- Recognizes only the observed ANSI layouts labeled 5.2.1, 5.2.3, 5.3.6 and
  5.5.7, with a version-1 loader record in the first 512 KiB, two compressed
  metadata blocks, matching file and location counts, and one contiguous solid
  stream. The first three use raw LZMA and MD5. The last uses raw LZMA2 and
  SHA-1. Other packages with those labels may fail.
- The loader and metadata blocks have CRC checks. The parser skips opaque
  sections by looking for one complete, unambiguous run of file records,
  in exact location order. This is a bounded heuristic. It cannot establish
  installer authenticity, interpret scripts or reproduce installer behavior.
  Output files are checked against their recorded digests. Legacy digests and
  CRCs only help detect corruption. Skipped files are streamed past without
  digest verification. Listing alone does not validate the solid payload.
- Only ASCII paths with a restricted character set and recognized constants
  are accepted. The reader rejects traversal, drive syntax, reserved device
  names and extra separators apart from one redundant separator after a
  constant. It writes only `.lvl`, `.mvs`, `.txt`, `.req`, `.lvl_old`, `.retail`,
  `.3patch` and the specific game resource name `addme.script`. All are opaque
  bytes, including game scripts. Executables, batch files, nested archives,
  rich text and transformed executable records are skipped. File names cannot
  guarantee safe content. No installer, extracted file or supplied code runs.
- Select a new directory under a trusted parent. The parent and input must
  remain under your control throughout extraction. The tool creates the root
  exclusively (mode 0700 on Unix), creates files exclusively, ignores source
  permissions and creates no links. It attempts to delete its new tree after
  an error. Interruptions or cleanup errors can leave a partial tree.
- No passwords, encrypted payloads, external sources, multi-volume packages,
  registry actions, executable transforms or patch application are supported.
  The accepted profiles require the observed empty protection fields and a
  limited set of location flags. Unknown layouts are rejected.
- Input limit is 2 GiB. ZIP support covers single-disk ZIP32 with at most 1,024
  entries, a 1 MiB directory, no archive comment, and a selected member with
  no data descriptor. Stored members are read in place, with their CRC checked
  before extraction. Deflated members are buffered and checked when opened,
  capped at 32 MiB each for compressed and decoded sizes. No member name is
  used as a local path.
- Maximum metadata extent is 4 MiB compressed and 4 MiB per decoded block.
  The script-independent file search has a 16 MiB scan budget for candidate
  records. Limits include 4,096 entries, 512-byte names, 24 components,
  180 bytes per component, 64 MiB decoder dictionaries, 512 MiB per file and
  4 GiB decoded in total. The optional decimal byte budget limits written
  content further. Extraction decodes the entire solid stream, including
  skipped records. Allow space for filesystem overhead and time for decoding.

## Provenance and testing

The binary layout was inferred independently from supplied package bytes,
little-endian lengths, repeated fields, CRCs and per-file digests. No installer
or reference extractor source was used. Public documentation consulted covers
[Inno file declarations](https://jrsoftware.org/ishelp/topic_filessection.htm),
[compression](https://jrsoftware.org/ishelp/topic_setup_compression.htm),
[solid compression](https://jrsoftware.org/ishelp/topic_setup_solidcompression.htm),
the [ZIP specification](https://pkware.cachefly.net/webdocs/casestudies/APPNOTE.TXT)
and the [LZMA reader API](https://docs.rs/lzma-rust2/0.26.1/lzma_rust2/).
The Inno documentation describes behavior. The record offsets here are
observations specific to these profiles.

Tests use synthetic fixtures with invented paths and payloads. They cover both
codec families, ZIP transport, path and duplicate handling, limits, corrupt
metadata and digest failures. No game or installer data is included.


### Reproducible generative fuzz tests

The round-trip test generates synthetic installer and ZIP layouts from a fixed
seed. It varies all four supported versions, standalone and ZIP inputs,
compression, file names, optional fields and duplicate destinations. It
compares the resulting listing, selected files and extracted bytes with
the expected values for each case. The default suite runs 24 cases.
For the extended 10,000-case run used before publication, run

```sh
INNO_DATA_RANDOM_CASES=10000 cargo test --release --locked randomized::package_round_trips
```

## Compatibility checks

Four privately supplied installer payloads were listed and extracted on Linux.
The reader verified each output file against its recorded digest. The two
packages with duplicate destinations kept their alternatives separate.

| Package | Entries | Files written | Bytes written |
| --- | ---: | ---: | ---: |
| Conversion Pack 2.0 | 354 | 346 | 3,732,586,881 |
| Unofficial v1.3 Patch r130 | 33 | 30 | 84,909,983 |
| Rising Son in Dark Times II | 142 | 140 | 1,691,883,299 |
| Unofficial v1.3 Patch r129 in Dark Times II | 30 | 28 | 58,215,078 |

These checks cover data extraction only. No installer was run.

## License

Copyright 2026 [Josh Lambert](https://joshlambert.xyz/).
Distributed under the [GNU General Public License version 3](LICENSE) (GPL-3.0-only).
