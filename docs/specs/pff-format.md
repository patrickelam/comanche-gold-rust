# PFF2 archive format - as decoded from WC3.EXE (oracle-verified)

Source: `pff_open` (FUN_004da900), `pff_open_entry` (FUN_004daae0),
`pff_lookup` (FUN_004daa30) decompiles. This is ground truth from the code
that parses it - prefer over rewiki where they disagree.

## Container layout

```
header (20 bytes):
  +0   u32  header_size   always 0x14 (20)
  +4   char magic[4]      "PFF2"
  +8   u32  num_files
  +12  u32  entry_size    always 0x20 (32)
  +16  u32  table_offset  absolute file offset of the entry table

at table_offset: num_files entries × 32 bytes each
```

## Entry layout (32 bytes)

```
  +0   u32  ?             (unknown - possibly hash or flags; not read by open path)
  +4   u32  data_offset   absolute file offset of this file's data
  +8   u32  size?         (inferred standard layout; verify against real files)
  +12  u32  ?
  +16  char name[16]      null-padded ASCII, case-INSENSITIVE lookup (strcmpi)
```

Lookup: linear scan, stride 0x20, first strcmpi match wins. No hashing in the
read path. Open flow: read 20-byte header → allocate num_files×32 → seek
table_offset → read table. On file open: seek entry.data_offset.

## Runtime structs (WC3-internal, for the rewrite's reference)

PFF_STRUCT (180 bytes / 0xb4, allocated per mounted archive):
```
  +0x00  char filename[]  inline copy of path
  +0x??  file handle at +0 (first field overwritten - actually handle stored
         in first dword after zeroing... struct layout partially mapped)
  +0x8c  num_files        copied from header+8  (struct offset 0x23*4)
  +0x94  table_offset     copied from header+16 (struct offset 0x25*4)
  +0x98  table_ptr        malloc'd entry table (PFF HEADERS tag)
  +0xa4  flags
  +0xac  error flag       set on failures
```
(struct offsets need cleanup - derived from dword indexes in decompile:
piVar2[0x23]=+0x8c, [0x25]=+0x94, [0x26]=+0x98, [0x29]=+0xa4, [0x2b]=+0xac)

## Mounted archives (globals)

- `g_pff_cgold` (004e7490) - CGOLD.PFF, always mounted
- `g_pff_resource` (004e7494) - RESOURCE.PFF, always mounted
- `g_pff_kdv` (004e7498) - KDV.PFF, only if CD present (CDFS check)
- a fourth slot DAT_004e748c - user-mission PFFs, mounted by menu shell

## File primitives (driver layer)

- `file_open` FUN_004d4fc0 = thin wrapper on `_lopen(path, 0)`, handle in DAT_004e9660
- `file_read` FUN_004d4ff0, `file_seek` FUN_004d5020 - same pattern
- these are candidates for first Unicorn differential tests: small, pure-ish,
  and their exact semantics are needed by the Rust PFF reader anyway

## Validation implications (for the corrupt-ISO question)

A valid PFF must satisfy: header_size=20, magic PFF2, entry_size=32,
table_offset + num_files*32 <= file_size, entries' data_offset+size <= file_size.
Since true file extent is computable from the table itself, we can detect
truncation/corruption definitively once files are extracted - no guessing.
```
Entry +8 is CONFIRMED as size: in CGOLD.PFF all 1957 adjacent-entry pairs
(offset-sorted) have size == next_offset - offset exactly, zero gaps, zero
overlaps. Fields +0 and +12 remain unknown (near-unique per file, probably
hashes); the read path never uses them.
```
