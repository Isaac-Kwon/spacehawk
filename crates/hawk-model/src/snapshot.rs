//! A scan reduced to what a later comparison needs, and its file format.
//!
//! # File format, version 1
//!
//! `u8`, `u16`, `u32` and `u64` are little-endian numbers of fixed size. `var` is an
//! unsigned LEB128 number: seven bits per byte, lowest first, with the top bit set on
//! every byte but the last; at most ten bytes and 64 bits. A `name` is a `var` length in
//! bytes and that many bytes of WTF-8, which is UTF-8 in which a lone surrogate takes the
//! three bytes of its code point (a surrogate pair must be written as one character).
//!
//! | Part | Contents |
//! |---|---|
//! | Header | the 8 bytes `HAWKSNAP`; `u16` version; `u8` facts: 1 estimated, 2 complete, 4 joined tree; `u64` time taken; `name` of the root (at most 131072 bytes) |
//! | Root | a record |
//! | Nodes | for every other node, in index order from 1: `u8` 1 for a file or 2 for a folder; `var` own index minus index of the parent; `name` (1 to 65535 bytes); a record |
//! | | `u8` 0: no more nodes |
//! | Small files | for every folder that has some, in index order: `var` its index minus the index of the previous one (minus -1 for the first); `var` number of files, not 0; `var` logical size; `var` allocated size |
//! | | `var` 0: no more small files |
//! | End | `u32` number of nodes with the root; `u64` FNV-1a hash of all bytes before the hash. Nothing may follow. |
//!
//! A record is: `var` flags ([`NodeFlags`]); `var` file attributes; `u64` time modified;
//! `u64` time created; `var` own logical size; `var` own allocated size. Times are FILETIME
//! ticks, 0 if unknown. The own share of a folder includes its small files.
//!
//! A parent is a folder and comes before its children. The own sizes of all nodes add up to
//! less than 2^64. Names hold no `/` or `\`, except that of the root and those of the
//! folders right below the root of a joined tree, which are paths. Any change of the format
//! needs a new version. The hash only detects damage; it does not protect from intent.

use std::collections::BTreeMap;
use std::fmt;
use std::io::{self, BufReader, BufWriter, ErrorKind, Read, Write};

use crate::names::{decode_wtf8, encode_wtf8};
use crate::{ModelError, NewNode, NodeFlags, NodeId, NodeKind, Tree};

/// Files with a smaller allocated size are kept only as a sum per folder.
pub const SMALL_FILE: u64 = 1 << 20;
/// Extension of snapshot files, without the dot.
pub const EXTENSION: &str = "hawksnap";

/// Facts about the scan behind a snapshot. The root path is the name of the tree's root.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SnapshotInfo {
    /// When it was taken (FILETIME ticks).
    pub taken: u64,
    /// Allocated sizes are estimates of the directory walker.
    pub estimated: bool,
    /// The scan was not cancelled and skipped no folder.
    pub complete: bool,
}

/// The files of a folder that are below [`SMALL_FILE`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SmallFiles {
    pub folder: NodeId,
    pub files: u64,
    pub logical: u64,
    pub allocated: u64,
}

/// A reduced scan. In `tree`, the sizes of the small files belong to the own share of
/// their folder, so every folder has the same totals as in the original tree.
#[derive(Debug, Clone)]
pub struct Snapshot {
    pub info: SnapshotInfo,
    pub tree: Tree,
    /// Ordered by folder, at most one for each.
    pub small: Vec<SmallFiles>,
}

/// Why a snapshot could not be read.
#[derive(Debug)]
pub enum SnapshotError {
    Io(io::Error),
    /// Not a snapshot, or of a newer version.
    Unsupported,
    /// The contents contradict themselves.
    Damaged(&'static str),
}

impl fmt::Display for SnapshotError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(f, "{error}"),
            Self::Unsupported => f.write_str("not a snapshot of a known version"),
            Self::Damaged(what) => write!(f, "damaged snapshot: {what}"),
        }
    }
}

impl std::error::Error for SnapshotError {}

impl From<io::Error> for SnapshotError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

const MAGIC: [u8; 8] = *b"HAWKSNAP";
const VERSION: u16 = 1;

const ESTIMATED: u8 = 1;
const COMPLETE: u8 = 1 << 1;
const JOINED: u8 = 1 << 2;

const TAG_END: u8 = 0;
const TAG_FILE: u8 = 1;
const TAG_DIR: u8 = 2;

/// Longest name of a root, in stored bytes. A Windows path has at most 32767 units.
const MAX_ROOT_NAME: usize = 1 << 17;
const MAX_NAME: usize = u16::MAX as usize;
const MAX_NODES: usize = 1 << 28;

const TRUNCATED: SnapshotError = SnapshotError::Damaged("the file ends too early");

impl Snapshot {
    /// Reduces a tree: keeps the folders, the links and the files from [`SMALL_FILE`] on.
    ///
    /// Further names of a hard-linked file have no size and count as small files. A name
    /// that is not possible on Windows, because it is empty or holds a separator, gets
    /// U+FFFD in its place.
    pub fn capture(tree: &Tree, info: SnapshotInfo) -> Result<Self, ModelError> {
        let root = tree.root();
        let mut reduced = Tree::new(&tree.name_wide(root));
        if tree.is_joined() {
            reduced.mark_joined();
        }
        reduced.set_flags(root, tree.flags(root));
        reduced.set_info(
            root,
            tree.modified(root),
            tree.created(root),
            tree.attributes(root),
        );
        reduced.add_own(root, tree.own_logical(root), tree.own_allocated(root));

        let mut small = BTreeMap::new();
        // The new id of every folder; parents come first.
        let mut moved = vec![root; tree.len()];
        for index in 1..tree.len() {
            let id = NodeId(u32::try_from(index).map_err(|_| ModelError::TooManyNodes)?);
            let old_parent = tree.parent(id).ok_or(ModelError::BadNode)?;
            let parent = *moved
                .get(old_parent.0 as usize)
                .ok_or(ModelError::BadNode)?;
            let (kind, flags) = (tree.kind(id), tree.flags(id));
            let (logical, allocated) = (tree.own_logical(id), tree.own_allocated(id));
            if kind == NodeKind::File && allocated < SMALL_FILE && !flags.contains(NodeFlags::LINK)
            {
                reduced.add_own(parent, logical, allocated);
                let sum = small.entry(parent).or_insert(SmallFiles {
                    folder: parent,
                    files: 0,
                    logical: 0,
                    allocated: 0,
                });
                sum.files += 1;
                sum.logical = sum.logical.saturating_add(logical);
                sum.allocated = sum.allocated.saturating_add(allocated);
                continue;
            }
            let mut name = tree.name_wide(id);
            if !name_allowed(&name, may_be_path(&reduced, parent, kind)) {
                replace_separators(&mut name);
            }
            let new = reduced.link_child(
                parent,
                &NewNode {
                    name: &name,
                    kind,
                    flags,
                    logical,
                    allocated,
                    modified: tree.modified(id),
                    created: tree.created(id),
                    attributes: tree.attributes(id),
                },
            )?;
            if let Some(entry) = moved.get_mut(index) {
                *entry = new;
            }
        }
        reduced.sum_totals();
        Ok(Self {
            info,
            tree: reduced,
            small: small.into_values().collect(),
        })
    }

    /// Writes the format described at the top of this module. Output is buffered. Fails
    /// with [`ErrorKind::InvalidInput`] if the snapshot is beyond the limits of the format.
    pub fn write_to(&self, out: &mut dyn Write) -> io::Result<()> {
        let tree = &self.tree;
        let root = tree.root();
        let count = u32::try_from(tree.len())
            .ok()
            .filter(|_| tree.len() <= MAX_NODES)
            .ok_or_else(|| unwritable("too many entries"))?;
        if tree.name_bytes(root).len() > MAX_ROOT_NAME {
            return Err(unwritable("the root path is too long"));
        }
        // Totals stop at the maximum, so the sizes may add up to more.
        if tree.total_logical(root) == u64::MAX || tree.total_allocated(root) == u64::MAX {
            return Err(unwritable("the sizes are too large"));
        }

        let mut out = Sink {
            out: BufWriter::with_capacity(1 << 16, out),
            hash: Fnv::new(),
        };
        out.put(&MAGIC)?;
        out.put(&VERSION.to_le_bytes())?;
        let mut facts = 0;
        for (bit, set) in [
            (ESTIMATED, self.info.estimated),
            (COMPLETE, self.info.complete),
            (JOINED, tree.is_joined()),
        ] {
            facts |= if set { bit } else { 0 };
        }
        out.put(&[facts])?;
        out.put(&self.info.taken.to_le_bytes())?;
        out.name(tree.name_bytes(root))?;
        out.record(tree, root)?;

        for id in (1..count).map(NodeId) {
            out.put(&[match tree.kind(id) {
                NodeKind::File => TAG_FILE,
                NodeKind::Dir => TAG_DIR,
            }])?;
            let parent = tree.parent(id).map_or(0, |parent| parent.0);
            out.var(u64::from(id.0.saturating_sub(parent)))?;
            out.name(tree.name_bytes(id))?;
            out.record(tree, id)?;
        }
        out.put(&[TAG_END])?;

        // One more than the index of the previous folder, so that no distance is 0.
        let mut previous = 0;
        for sum in &self.small {
            let current = u64::from(sum.folder.0) + 1;
            let distance = current
                .checked_sub(previous)
                .filter(|&distance| distance != 0)
                .ok_or_else(|| unwritable("the small files are out of order"))?;
            previous = current;
            for number in [distance, sum.files, sum.logical, sum.allocated] {
                out.var(number)?;
            }
        }
        out.var(0)?;

        out.put(&count.to_le_bytes())?;
        let hash = out.hash.0;
        out.put(&hash.to_le_bytes())?;
        out.out.flush()
    }

    /// Reads what [`write_to`](Self::write_to) wrote, up to the end of the input. The
    /// input is buffered and not trusted: memory grows only with the bytes that arrive.
    pub fn read_from(input: &mut dyn Read) -> Result<Self, SnapshotError> {
        let mut input = Source::new(input);
        let Header { info, joined, root } = input.header()?;
        let mut tree = Tree::new(&root);
        if joined {
            tree.mark_joined();
        }
        let record = input.record()?;
        let root = tree.root();
        tree.set_flags(root, record.flags);
        tree.set_info(root, record.modified, record.created, record.attributes);
        tree.add_own(root, record.logical, record.allocated);
        let mut sizes = Sizes::default();
        sizes.add(record.logical, record.allocated)?;

        loop {
            let kind = match input.array::<1>()? {
                [TAG_END] => break,
                [TAG_FILE] => NodeKind::File,
                [TAG_DIR] => NodeKind::Dir,
                _ => return Err(SnapshotError::Damaged("unknown kind of entry")),
            };
            if tree.len() >= MAX_NODES {
                return Err(SnapshotError::Damaged("too many entries"));
            }
            let distance = input.var()?;
            let parent = (tree.len() as u64)
                .checked_sub(distance)
                .filter(|_| distance != 0)
                .and_then(|parent| u32::try_from(parent).ok())
                .map(NodeId)
                .filter(|&parent| tree.kind(parent) == NodeKind::Dir)
                .ok_or(SnapshotError::Damaged(
                    "the parent is not an earlier folder",
                ))?;
            let name = input.name(MAX_NAME)?;
            if !name_allowed(&name, may_be_path(&tree, parent, kind)) {
                return Err(SnapshotError::Damaged("a name is not possible"));
            }
            let record = input.record()?;
            sizes.add(record.logical, record.allocated)?;
            tree.link_child(
                parent,
                &NewNode {
                    name: &name,
                    kind,
                    ..record
                },
            )
            .map_err(|_| SnapshotError::Damaged("too many entries"))?;
        }

        let mut small = Vec::new();
        let mut previous = 0u64;
        loop {
            let distance = input.var()?;
            if distance == 0 {
                break;
            }
            previous = previous
                .checked_add(distance)
                .ok_or(SnapshotError::Damaged("small files of no folder"))?;
            let folder = u32::try_from(previous - 1)
                .ok()
                .map(NodeId)
                .filter(|&folder| tree.kind(folder) == NodeKind::Dir)
                .ok_or(SnapshotError::Damaged("small files of no folder"))?;
            let sum = SmallFiles {
                folder,
                files: input.var()?,
                logical: input.var()?,
                allocated: input.var()?,
            };
            if sum.files == 0
                || sum.logical > tree.own_logical(folder)
                || sum.allocated > tree.own_allocated(folder)
            {
                return Err(SnapshotError::Damaged("impossible sums of small files"));
            }
            small.push(sum);
        }

        let count = u32::from_le_bytes(input.array()?);
        if u64::from(count) != tree.len() as u64 {
            return Err(SnapshotError::Damaged("wrong number of entries"));
        }
        let expected = input.hash.0;
        if u64::from_le_bytes(input.array()?) != expected {
            return Err(SnapshotError::Damaged("wrong checksum"));
        }
        if !input.at_end()? {
            return Err(SnapshotError::Damaged("something follows the end"));
        }
        tree.sum_totals();
        Ok(Self { info, tree, small })
    }

    /// Reads only the facts and the root path (UTF-16) from the start of a snapshot. The
    /// rest, and with it the checksum, is not checked.
    pub fn read_info(input: &mut dyn Read) -> Result<(SnapshotInfo, Vec<u16>), SnapshotError> {
        let header = Source::new(input).header()?;
        Ok((header.info, header.root))
    }
}

fn unwritable(what: &'static str) -> io::Error {
    io::Error::new(ErrorKind::InvalidInput, what)
}

fn is_separator(unit: u16) -> bool {
    unit == u16::from(b'\\') || unit == u16::from(b'/')
}

/// Whether a child of `parent` is the root of a part of a joined tree.
fn may_be_path(tree: &Tree, parent: NodeId, kind: NodeKind) -> bool {
    tree.is_joined() && parent == tree.root() && kind == NodeKind::Dir
}

fn name_allowed(name: &[u16], path: bool) -> bool {
    !name.is_empty() && (path || !name.iter().copied().any(is_separator))
}

fn replace_separators(name: &mut Vec<u16>) {
    const REPLACEMENT: u16 = 0xFFFD;
    for unit in name.iter_mut().filter(|unit| is_separator(**unit)) {
        *unit = REPLACEMENT;
    }
    if name.is_empty() {
        name.push(REPLACEMENT);
    }
}

/// The FNV-1a hash.
struct Fnv(u64);

impl Fnv {
    fn new() -> Self {
        Self(0xCBF2_9CE4_8422_2325)
    }

    fn add(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.0 = (self.0 ^ u64::from(byte)).wrapping_mul(0x0100_0000_01B3);
        }
    }
}

/// The sum of the own sizes, which must not overflow.
#[derive(Default)]
struct Sizes {
    logical: u64,
    allocated: u64,
}

impl Sizes {
    fn add(&mut self, logical: u64, allocated: u64) -> Result<(), SnapshotError> {
        const TOO_LARGE: SnapshotError = SnapshotError::Damaged("the sizes are too large");
        self.logical = self.logical.checked_add(logical).ok_or(TOO_LARGE)?;
        self.allocated = self.allocated.checked_add(allocated).ok_or(TOO_LARGE)?;
        Ok(())
    }
}

/// Buffered output with the hash of everything written.
struct Sink<'a> {
    out: BufWriter<&'a mut dyn Write>,
    hash: Fnv,
}

impl Sink<'_> {
    fn put(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.hash.add(bytes);
        self.out.write_all(bytes)
    }

    fn var(&mut self, mut value: u64) -> io::Result<()> {
        while value >= 0x80 {
            self.put(&[(value & 0x7F) as u8 | 0x80])?;
            value >>= 7;
        }
        self.put(&[value as u8])
    }

    fn name(&mut self, name: &[u8]) -> io::Result<()> {
        self.var(name.len() as u64)?;
        self.put(name)
    }

    fn record(&mut self, tree: &Tree, id: NodeId) -> io::Result<()> {
        self.var(u64::from(tree.flags(id).0))?;
        self.var(u64::from(tree.attributes(id)))?;
        self.put(&tree.modified(id).to_le_bytes())?;
        self.put(&tree.created(id).to_le_bytes())?;
        self.var(tree.own_logical(id))?;
        self.var(tree.own_allocated(id))
    }
}

struct Header {
    info: SnapshotInfo,
    joined: bool,
    root: Vec<u16>,
}

/// Buffered input with the hash of everything read.
struct Source<'a> {
    input: BufReader<&'a mut dyn Read>,
    hash: Fnv,
    /// The stored form of the last name, and its form after decoding and encoding.
    name: Vec<u8>,
    again: Vec<u8>,
}

impl<'a> Source<'a> {
    fn new(input: &'a mut dyn Read) -> Self {
        Self {
            input: BufReader::with_capacity(1 << 16, input),
            hash: Fnv::new(),
            name: Vec::new(),
            again: Vec::new(),
        }
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N], SnapshotError> {
        let mut bytes = [0; N];
        self.input.read_exact(&mut bytes).map_err(ends_early)?;
        self.hash.add(&bytes);
        Ok(bytes)
    }

    fn var(&mut self) -> Result<u64, SnapshotError> {
        let mut value = 0u64;
        for shift in (0..u64::BITS).step_by(7) {
            let [byte] = self.array()?;
            let bits = u64::from(byte & 0x7F);
            let shifted = bits << shift;
            if shifted >> shift != bits {
                break;
            }
            value |= shifted;
            if byte & 0x80 == 0 {
                return Ok(value);
            }
        }
        Err(SnapshotError::Damaged("a number is too large"))
    }

    /// A name of at most `limit` stored bytes, which also bounds the memory used.
    fn name(&mut self, limit: usize) -> Result<Vec<u16>, SnapshotError> {
        let length = usize::try_from(self.var()?)
            .ok()
            .filter(|&length| length <= limit)
            .ok_or(SnapshotError::Damaged("a name is too long"))?;
        self.name.resize(length, 0);
        self.input.read_exact(&mut self.name).map_err(ends_early)?;
        self.hash.add(&self.name);
        let name = decode_wtf8(&self.name);
        // Decoding accepts anything, but only valid WTF-8 comes back unchanged.
        self.again.clear();
        encode_wtf8(&name, &mut self.again);
        if self.again != self.name {
            return Err(SnapshotError::Damaged("a name is not valid WTF-8"));
        }
        Ok(name)
    }

    /// The facts about a node; its name and kind are not part of them.
    fn record(&mut self) -> Result<NewNode<'static>, SnapshotError> {
        const TOO_LARGE: SnapshotError = SnapshotError::Damaged("a number is too large");
        Ok(NewNode {
            name: &[],
            kind: NodeKind::File,
            flags: NodeFlags(u16::try_from(self.var()?).map_err(|_| TOO_LARGE)?),
            attributes: u32::try_from(self.var()?).map_err(|_| TOO_LARGE)?,
            modified: u64::from_le_bytes(self.array()?),
            created: u64::from_le_bytes(self.array()?),
            logical: self.var()?,
            allocated: self.var()?,
        })
    }

    fn header(&mut self) -> Result<Header, SnapshotError> {
        // An input too short for a version is not a snapshot either.
        let unsupported = |error| match error {
            SnapshotError::Damaged(_) => SnapshotError::Unsupported,
            other => other,
        };
        let magic: [u8; 8] = self.array().map_err(unsupported)?;
        let version = u16::from_le_bytes(self.array().map_err(unsupported)?);
        if magic != MAGIC || version != VERSION {
            return Err(SnapshotError::Unsupported);
        }
        let [facts] = self.array()?;
        if facts & !(ESTIMATED | COMPLETE | JOINED) != 0 {
            return Err(SnapshotError::Damaged("unknown facts"));
        }
        Ok(Header {
            info: SnapshotInfo {
                taken: u64::from_le_bytes(self.array()?),
                estimated: facts & ESTIMATED != 0,
                complete: facts & COMPLETE != 0,
            },
            joined: facts & JOINED != 0,
            root: self.name(MAX_ROOT_NAME)?,
        })
    }

    fn at_end(&mut self) -> Result<bool, SnapshotError> {
        match self.input.read_exact(&mut [0]) {
            Ok(()) => Ok(false),
            Err(error) if error.kind() == ErrorKind::UnexpectedEof => Ok(true),
            Err(error) => Err(error.into()),
        }
    }
}

fn ends_early(error: io::Error) -> SnapshotError {
    if error.kind() == ErrorKind::UnexpectedEof {
        TRUNCATED
    } else {
        error.into()
    }
}

#[cfg(test)]
#[path = "snapshot_tests.rs"]
mod tests;
