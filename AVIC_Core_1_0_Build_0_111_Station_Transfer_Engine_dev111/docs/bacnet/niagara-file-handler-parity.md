# Niagara BACnet Atomic File server behavior

Source inspected: `bacnet-rt.jar` from the supplied `niagara.zip`, using
`javap -p -c` on the actual class files. This is a behavioral extraction,
not a Java source copy.

## Server dispatch: `com.tridium.bacnet.stack.server.FileHandler`

The two server entry points are `processAtomicReadFileRequest` and
`processAtomicWriteFileRequest`.

- Both resolve the requested Object Identifier through the local BACnet
  device and require the result to be a `BBacnetFileDescriptor`.
- Both accept Stream Access only. Record Access returns an Access Method
  error before invoking the descriptor's read/write method.
- Both reject a negative start position and a position greater than the
  current file size. Position equal to file size is accepted.
- Atomic ReadFile rejects requested octet counts above Java's signed
  `Integer.MAX_VALUE` with a BACnet Reject.
- The server synchronizes on the file descriptor while performing the
  descriptor read or write, so operations against one descriptor are
  serialized.
- Atomic WriteFile sends a successful ACK when the descriptor write returns
  a negative result; non-negative results are returned as BACnet errors.
- Missing file objects produce an Unknown Object error.

## Descriptor behavior: `BBacnetFileDescriptor`

- `readFile(start,count)` opens the file input stream, skips to the requested
  position, checks remaining available bytes, returns at most the requested
  count, and sets EOF when the remaining byte count is less than or equal to
  the requested count (or the read reaches EOF).
- `writeFile(start,data)` rejects a missing or read-only file. It uses a
  random-access file and writes at the selected offset.
- The descriptor helper itself has an internal `start == -1` append case.
  However, the network `FileHandler` rejects all negative positions before
  it calls this helper. Therefore AtomicWriteFile over the Niagara server
  path must reject `-1`; append is represented by a non-negative position
  equal to the current file size.
- The helper can zero-fill a gap when called directly with a position beyond
  EOF, but the network FileHandler rejects such a position first. AVIC's
  server contract must therefore reject start positions greater than the
  current file size rather than exposing the helper's lower-level behavior.

## File descriptor ReadProperty contract extracted from Niagara

The `BBacnetFileDescriptor` bytecode declares these required
properties in its Property_List, in exact order: Object_Identifier (75),
Object_Name (77), Object_Type (79), File_Type (43), File_Size (42),
Modification_Date (71), Archive (13), Read_Only (99), and
File_Access_Method (41). Description (28) is the single optional property.
The Niagara helper concatenates required then optional properties, yielding
ten entries. It does not advertise a separate Modification_Time (72)
property. Modification_Date (71) is encoded as BACnet DateTime, carrying both
date and time.

The class's WriteProperty switch independently confirms Description=28 and
File_Access_Method=41: Description is writable; File_Access_Method is not.
AVIC maps these exact property numbers and returns the ten-entry
Property_List in Niagara order. This corrects the reversed mapping and
incomplete list introduced by the previous provisional transfer.

## Descriptor WriteProperty behavior extracted from Niagara

The `BBacnetFileDescriptor.writeProperty` bytecode accepts only a small
writable subset:

- Object_Name (77) delegates to Niagara's BACnet object-name setter.
- Archive (13) decodes a BACnet Boolean; true sets Archive_Time to the current
  absolute time and false resets Archive_Time to its default.
- Description (28) decodes a CharacterString and updates the descriptor.
- File_Size (42) is writable only when the backing file is not read-only and
  the requested unsigned value is exactly zero. Niagara writes an empty byte
  array to the backing file, truncating it. A nonzero value is rejected.
- File_Access_Method (41), File_Type (43), Modification_Date (71), Read_Only
  (99), Object_Identifier (75), Object_Type (79), and Property_List (371)
  are not writable through this method.
- An array index is rejected for non-array properties; Property_List itself
  remains read-only.

AVIC's Rust gate now mirrors this writable subset. It returns the complete
next descriptor and file-content snapshot as one transaction candidate.
The Station persistence layer must durably commit both before C may send a
successful WriteProperty ACK. Authorization is checked against the trusted
file binding's Station ID and generation, and the audit callback must accept
the operation before a candidate is returned.

## AVIC implementation mapping

- Rust owns file identity, binding generation, content revision, access
  checks, and the next descriptor/content snapshot.
- Rust's server contract accepts Stream Access only, rejects negative
  positions (including `-1`), rejects positions past EOF, and allows a
  write at EOF.
- C is limited to bounded APDU decode/encode and transport. It must not open
  local files or own durable file state.
- A WriteFile ACK is permitted only after Rust's Station persistence layer
  has durably committed file bytes and descriptor metadata together.
- Per-file serialization in AVIC must be provided by the Station transaction
  boundary (or an equivalent per-binding lock) while retaining revision and
  generation fencing.

## Deliberate non-claims

This extraction does not establish Record Access support in Niagara's server
handler, nor does it establish any persistence guarantee beyond the bytecode
behavior shown above. The descriptor implementation accesses a local file
store; AVIC must preserve its own Rust-owned storage and authorization
architecture rather than copying that implementation.

## Workbench File Export Manager: Learn behavior

The inspected `bacnet-wb.jar` class
`BBacnetFileExportManager$Controller.doDiscover` resolves the Station
`file:` space, creates/resolves its root directory, lists the root files,
and passes those roots to the manager Learn model. The Learn model:

- treats `BIDirectory` nodes as groups and recursively expandable folders;
- obtains children by calling `BIDirectory.listFiles()`;
- creates `BBacnetFileDescriptor` rows for discovered files;
- exposes four custom columns: `FileName` from `BIFile.getFileName()`,
  `FileType` from `BIFile.getMimeType()`, `FileSize` from
  `BIFile.getSize()`, and `LastModified` from
  `BIFile.getLastModified()`;
- allocates the next Object Identifier instance through the BACnet export
  table for the discovered object's type;
- sets the row's FileExportOrd from the file path and initializes the
  default Object_Name from the allocated Object Identifier string; the
  selected file name is also placed into the Object_Name edit cell;
- identifies an existing export by comparing the file Ord and descriptor
  Object Ord after both are relativized to the current session.

Thus FileExportOrd is a row binding used to reconnect the descriptor to the
Station file, not one of the four custom display columns. AVIC keeps this
identity as a trusted Station binding with a generation fence. The
FileName/FileType/FileSize/LastModified values must come from the Station file
service (MIME type, actual byte length, and modification time), not from
BACnet Object_Name or a guessed filename extension.
