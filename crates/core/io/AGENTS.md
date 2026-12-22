# syrp-io

## Purpose
The L2 stream layer (master plan §5.2, Wave 1.1 item 3). `InputStream` and `OutputStream` are
traits over `std::io::Read`/`Write` with JUCE's positioned, typed API; `StdInputStream` and
`StdOutputStream` adapt any `Read + Seek`/`Write + Seek`. `MemoryBlock` is JUCE's
`MemoryBlock`. `IoError` (codes in `errors/io.toml`) converts both ways with `std::io::Error`.
`MemoryInputStream`/`MemoryOutputStream` stream over bytes in memory and `InputSource` opens
fresh streams on demand. `BufferedInputStream` reads ahead over another stream and
`SubregionStream` shows a window of one. Modules: `error`, `input`, `output`, `memory_block`,
`memory_stream`, `buffered`, `subregion`, `source`, `gzip`. WP-1.1-04 adds `File` and its streams (`file`, `file_stream`, `volume`), standard folders
(`locations`), `TemporaryFile`, and searching: `directory`, `file_filter`, `search_path`, and
`MemoryMappedFile` (`mapped_file`). WP-1.1-05 adds `gzip`: zlib, gzip and raw deflate streams (`flate2`, pure-Rust backend); `zip`, `zip_builder`, `zip_extract` add `ZipFile`, `ZipEntry`, `ZipBuilder` (pure in-crate container code; `flate2` does the deflate).

## Ledger rows
juce_core/InputStream, juce_core/OutputStream, juce_core/MemoryBlock,
juce_core/MemoryInputStream, juce_core/MemoryOutputStream, juce_core/BufferedInputStream,
juce_core/SubregionStream, juce_core/InputSource,
juce_core/File, juce_core/FileInputStream, juce_core/FileOutputStream, juce_core/FileInputSource,
juce_core/TemporaryFile, juce_core/RangedDirectoryIterator, juce_core/DirectoryEntry,
juce_core/FileFilter, juce_core/WildcardFileFilter, juce_core/FileSearchPath,
juce_core/MemoryMappedFile,
juce_core/GZIPCompressorOutputStream, juce_core/GZIPDecompressorInputStream, juce_core/ZipFile.

## Invariants
- Typed readers and writers are byte-for-byte inverses; floats are bit-exact (NaN included).
- A fixed-size read that hits the end is `SYRP-IO-0001`, not JUCE's zero (documented deviation).
- Text reads decode UTF-16 when a BOM is present (either order), drop a UTF-8 BOM, and replace
  invalid sequences with U+FFFD. `read_next_line` splits on `\n` and strips one `\r` before it.
- The std adapters track the position themselves; the inner value is never lent mutably.
- `Box` and `&mut` forward every required method and every provided one a stream may override
  with a cheaper version, so overrides are not bypassed behind `Box<dyn ...>`.
- `MemoryInputStream::set_position` past the end clips to the end (Syrp's choice).
  `MemoryOutputStream::set_position` past `len()` zero-fills up to the new position at once
  (Syrp's choice, pinned by `b4_output_set_position_past_end_zero_fills_syrp_choice`).
- `BufferedInputStream` serves seeks inside its block (end included) without touching the
  source; other seeks reach the source at once. `peek_byte` is `None` at the end (JUCE: zero).
  `into_inner` leaves the source wherever the last refill put it.
- `SubregionStream` clips its length to a source of known length, clips seeks to the window,
  and never reads past the window's end.
- A fixed-slice `MemoryOutputStream` write or seek that does not fit changes nothing and is
  `SYRP-IO-0002`; growth failures are `SYRP-IO-0005`.
- `MemoryBlock` never panics on out-of-range offsets (clips; `copy_to` zero-fills) and never
  exposes uninitialised bytes. Resizes by a size argument use `try_reserve_exact` (`SYRP-IO-0005`).
- Bit ranges: bit `i` is bit `i % 8` of byte `i / 8`; at most 32 bits; bits past the end read as
  0 and are dropped on write.
- `IoError` binds every field in `Display`; `IoError -> std::io::Error -> IoError` gives the
  original error back, source included.
- File paths are absolute and lexically normalised. Windows and macOS comparisons fold case.
- File output seeks to the end once on open. Later seeks overwrite at the chosen position.
- Platform FFI is confined to `volume` and `locations`. Directory copying skips symlinks.
- Special locations need not exist. `CurrentExecutable` is the module holding this code, so it
  is the plugin, not the host. On Linux `dladdr` reports `argv[0]` for the program itself, so
  the program is recognised by load address, never by name.
- `TemporaryFile` names a file without creating it, and replaces its target with one rename.
  Across volumes it copies beside the target first, so the last step is still a rename.
- `RangedDirectoryIterator` yields `Result`s and goes on after an unreadable subdirectory;
  `find_child_files` stops at one. It reads each directory's names up front, so it holds no open
  handles. When following links it never enters a directory it is already inside.
- An empty wildcard list matches nothing. `?` matches one character, and case folding never
  changes the length of a name.
- `GzipCompressorOutputStream::flush` is a sync flush and the stream stays open (JUCE closes the
  data; the work package asks for this). `position` counts uncompressed bytes; seeking anywhere
  but the current position is `SYRP-IO-0006`. Out-of-range levels mean the default level.
- `GzipDecompressorInputStream` maps decoder failures and truncation to `SYRP-IO-0004`; source
  errors keep their own code. Forward `set_position` decodes and clips at the end; backward
  restarts from the source position seen at construction (a source that cannot seek leaves the
  stream unchanged and returns its error). Multi-member gzip reads as one stream. Raw deflate
  cannot be auto-detected.
- `MemoryMappedFile::data` is the requested range clipped to the length at opening; page alignment
  is `memmap2`'s business. An empty range is never given to the OS, which refuses to map one.
- Errors from `File` operations carry the path, and the OS error code when the OS gave one.
- `ZipFile` reads the central directory once (EOCD search in the last 64 KiB, Zip64 locator,
  Zip64 extra field); bad structure is `SYRP-IO-0004`, unsupported method or encryption is
  `SYRP-IO-0006`. Entry names use `/`. Streams over one shared stream serialise reads and re-seek
  per read; a `File` or `InputSource` gets a private stream per entry.
- Extraction rejects absolute names, `..`, drive letters and NULs, and refuses to write through a
  symbolic link already inside the target (`SYRP-IO-0004`). `OverwriteFiles::No` skips existing
  files silently (Syrp's choice). Real symlinks only on Unix with `FollowSymlinks::Yes`.
- Entry streams check the stored CRC-32. A mismatch fails the read that would return
  end-of-stream with `SYRP-IO-0007`; a reader that stops early, even after exactly
  `uncompressed_size` bytes, is not told. A forward seek leaves a gap that is read back at the end.
- Extraction writes a temporary file beside the target and renames it over, so a failed entry
  (bad CRC included) leaves no partial file and keeps the file it would have replaced.
- On Unix, extraction applies `mode & 0o777` from entries made on Unix (never set-uid, set-gid or
  sticky), ignoring the umask. A zero permission field, or a symlink extracted as a file, keeps
  new-file permissions (Syrp's choice). `ZipBuilder::add_file` records the mode unless
  `store_permissions(false)`; otherwise entries record `0o644`.
- `ZipBuilder` writes in one pass with data descriptors (no seeking), stored for level 0, deflate
  otherwise; no Zip64, so over 65,535 entries or 4 GiB is `SYRP-IO-0006`.

## Thread affinity
Any thread, not RT-safe: streams allocate and do I/O. Never use them on the audio thread.

## Stability
experimental

## How to test
```sh
cargo syrp test --crate syrp-io
cargo +nightly miri test -p syrp-io   # when Miri is installed
```
B2 and B3 use proptest (typed round trips; `MemoryBlock` against a `Vec<u8>` model).

## Open questions
- Compressed-int layout (for the differential harness, WP-0.1-11; JUCE's binary `ValueTree`
  format depends on it). JUCE documents "number of significant bytes, then up to 4 bytes
  little-endian" but not the sign. Syrp writes one length byte whose low 7 bits are the count
  (0..=4) of significant bytes of `|value|` and whose bit 7 marks a negative value, then those
  bytes little-endian. `0` is `00`, `-1` is `81 01`, `i32::MIN` is `84 00 00 00 80`. Reading a
  count above 4 is `SYRP-IO-0004`. The reader is deliberately lenient and accepts non-canonical
  forms the writer never produces: `80` (negative zero) and zero-padded counts such as
  `02 01 00`; the harness should check JUCE's reader on those too. Confirm against JUCE output
  before `syrp-state` relies on it.
- `write_text` with `write_bom` writes `FF FE` for UTF-16 only; UTF-8 never gets a BOM.

## Known gaps
WP-1.1-05 B1 to B5 are done. Not done: Zip64 writing, encrypted entries, methods other than stored and deflate.
JUCE's own behaviour on a bad CRC is unchecked.
WP-1.1-04 is done. A failed write to a mapped page is reported by no call.
Case-sensitive macOS volumes and non-Unicode case folding are outside the comparison model.
WP-1.1-03 B1 to B7 are done. Miri has not been run locally (no nightly toolchain here); the nightly CI
job covers it.
