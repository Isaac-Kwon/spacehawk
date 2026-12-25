//! From parsed records to the tree.
//!
//! The tree only accepts a child after its parent and cannot move nodes. So all folders
//! are resolved and added first, each after its parent, and then the files in record
//! order. A batch of records is freed as soon as its files are in the tree, so that the
//! two representations never exist in full at the same time.

use std::collections::HashMap;

use hawk_model::{ModelError, NewNode, NodeFlags, NodeId, NodeKind, Tree, names};
use hawk_platform::fs::attr;

use crate::estimate::ONLINE_ONLY_ATTRIBUTES;
use crate::mft::digest::{Batch, Entry, Extension, Parent, Traits};
use crate::ntfs::attr::FileName;
use crate::{CancelToken, ScanStats};

/// Record number of the root folder.
const ROOT_RECORD: u64 = 5;
/// On disk this bit says that the file has extended attributes. Directory listings use the
/// same value for "recall on open", so it must not be passed on.
const HAS_EXTENDED_ATTRIBUTES: u32 = attr::RECALL_ON_OPEN;
/// Records below this number belong to NTFS itself (apart from the root folder).
const FIRST_USER_RECORD: u64 = 24;
/// Name of the folder for entries whose folder does not exist.
const ORPHANS: &str = "Orphaned items";
/// `FILE_ATTRIBUTE_NORMAL`: what Windows reports for a file without any attribute.
const NORMAL: u32 = 0x80;
/// Deepest nesting a Windows path of 32767 characters can express. Every node added costs a
/// step per ancestor, so a damaged volume must not nest folders any deeper.
const MAX_DEPTH: u32 = 16_384;
/// How many folders are handled between two looks at the cancel token. Files are checked
/// once per batch.
const CANCEL_INTERVAL: usize = 4096;
/// "Not a folder" in the table of folders by record number.
const NONE: u32 = u32::MAX;

/// The tree and what was learned while building it.
pub(super) struct Built {
    pub tree: Tree,
    pub stats: ScanStats,
    pub mft_allocated: u64,
    /// All files of NTFS itself, `$MFT` included, and the index of the root folder.
    pub metadata_allocated: u64,
    /// Entries directly inside the folder for orphans.
    pub orphans: u64,
    /// Names whose file is counted at another name.
    pub hard_links: u64,
    /// Extension records whose base record is missing or damaged.
    pub lost_extensions: u64,
}

/// The folder an entry belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Home {
    /// Index into [`Builder::folders`].
    Folder(u32),
    /// Missing, stale or cyclic parent.
    Orphans,
}

/// Where a folder ended up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Place {
    Pending,
    /// It belongs to NTFS itself and is only counted.
    Metadata,
    Node(NodeId),
}

struct Folder {
    sequence: u16,
    /// Where its [`Entry`] is.
    batch: u32,
    entry: u32,
    home: Home,
    place: Place,
    /// Folders above it, known once it has a place.
    depth: u32,
}

/// One name of a file: its parent and where its characters are.
#[derive(Clone, Copy)]
struct Candidate {
    parent: Parent,
    text: Text,
}

#[derive(Clone, Copy)]
enum Text {
    /// Index of a name in the batch of the entry.
    Batch(usize),
    /// Index into the names from extension records.
    Extension(usize),
}

struct Builder {
    built: Built,
    folders: Vec<Folder>,
    /// Folder index by record number.
    folder_of: Vec<u32>,
    /// Names from extension records, by base record number.
    more_names: HashMap<u64, Vec<FileName>>,
    orphans: Option<NodeId>,
    // Buffers reused for every entry.
    candidates: Vec<Candidate>,
    units: Vec<u16>,
}

/// Builds the tree. After a cancellation it holds what was added so far. Returns `None`
/// if there is no root folder.
pub(super) fn build(
    root_name: &[u16],
    mut batches: Vec<Batch>,
    cancel: &CancelToken,
) -> Result<Option<Built>, ModelError> {
    batches.sort_unstable_by_key(|batch| batch.first_record);
    let mut builder = Builder {
        built: Built {
            tree: Tree::new(root_name),
            stats: ScanStats::default(),
            mft_allocated: 0,
            metadata_allocated: 0,
            orphans: 0,
            hard_links: 0,
            lost_extensions: 0,
        },
        folders: Vec::new(),
        folder_of: Vec::new(),
        more_names: HashMap::new(),
        orphans: None,
        candidates: Vec::new(),
        units: Vec::new(),
    };
    builder.merge_extensions(&mut batches);
    builder.built.mft_allocated = locate(&batches, 0)
        .and_then(|(batch, entry)| batches.get(batch)?.entries.get(entry))
        .map_or(0, |entry| entry.allocated);
    if !builder.collect_folders(&batches) {
        return Ok(None);
    }
    if let Some(root) = locate(&batches, ROOT_RECORD)
        .and_then(|(batch, entry)| batches.get(batch)?.entries.get(entry))
    {
        let node = builder.built.tree.root();
        let tree = &mut builder.built.tree;
        tree.set_info(node, root.modified, root.created, root.attributes);
    }
    builder.resolve_folders(&batches);
    builder.cut_cycles();
    builder.reserve(&batches);
    if builder.add_folders(&batches, cancel)? {
        for batch in batches {
            if cancel.is_cancelled() {
                break;
            }
            builder.add_files(&batch)?;
        }
    }
    Ok(Some(builder.built))
}

/// The batch and entry index of a base record in use.
fn locate(batches: &[Batch], record: u64) -> Option<(usize, usize)> {
    let index = batches
        .partition_point(|batch| batch.first_record <= record)
        .checked_sub(1)?;
    let batch = batches.get(index)?;
    let offset = u16::try_from(record - batch.first_record).ok()?;
    let entry = batch
        .entries
        .binary_search_by_key(&offset, |entry| entry.offset)
        .ok()?;
    Some((index, entry))
}

fn record_of(batch: &Batch, entry: &Entry) -> u64 {
    batch.first_record.saturating_add(u64::from(entry.offset))
}

/// Whether the contents are only online: Windows says so in the attributes, or it is a
/// cloud placeholder without a single cluster.
fn is_online_only(entry: &Entry, attributes: u32) -> bool {
    let empty = entry.logical > 0 && entry.allocated == 0 && !entry.traits.has(Traits::RESIDENT);
    attributes & ONLINE_ONLY_ATTRIBUTES != 0 || (entry.traits.has(Traits::CLOUD) && empty)
}

/// The flags and Windows attributes of an entry, as the directory walker reports them.
fn describe(entry: &Entry) -> (NodeFlags, u32) {
    let traits = entry.traits;
    let mut flags = traits.node_flags();
    let mut attributes = entry.attributes & !HAS_EXTENDED_ATTRIBUTES;
    if traits.has(Traits::DIR) {
        // The folder bit is not stored in `$STANDARD_INFORMATION`.
        attributes |= attr::DIRECTORY;
    } else if !traits.has(Traits::LINK) {
        for (bit, flag) in [
            (attr::SPARSE_FILE, NodeFlags::SPARSE),
            (attr::COMPRESSED, NodeFlags::COMPRESSED),
        ] {
            if attributes & bit != 0 {
                flags = flags.union(flag);
            }
        }
        if is_online_only(entry, attributes) {
            flags = flags.union(NodeFlags::ONLINE_ONLY);
        }
    }
    if traits.has(Traits::WOF) {
        // The overlay filter hides how such a file is stored.
        attributes &= !(attr::REPARSE_POINT | attr::SPARSE_FILE);
    }
    if attributes == 0 {
        attributes = NORMAL;
    }
    (flags, attributes)
}

impl Builder {
    /// Moves what the extension records say into the entries of their base records.
    fn merge_extensions(&mut self, batches: &mut [Batch]) {
        let mut extensions: Vec<Extension> = Vec::new();
        for batch in batches.iter_mut() {
            extensions.append(&mut batch.extensions);
        }
        // They are in record order, so the result does not depend on thread timing.
        for extension in extensions {
            let base = extension.base;
            let entry = locate(batches, base.record)
                .and_then(|(batch, entry)| batches.get_mut(batch)?.entries.get_mut(entry))
                .filter(|entry| entry.sequence == base.sequence);
            let Some(entry) = entry else {
                self.built.lost_extensions += 1;
                continue;
            };
            let part = extension.part;
            entry.allocated = entry.allocated.saturating_add(part.allocated);
            entry.traits.insert(part.traits);
            if let Some(logical) = part.logical {
                entry.logical = logical;
            }
            if let Some(standard) = part.standard {
                entry.created = standard.created;
                entry.modified = standard.modified;
                entry.attributes = standard.attributes;
            }
            if !extension.names.is_empty() {
                entry.traits.insert(Traits::MORE_NAMES);
                self.more_names
                    .entry(base.record)
                    .or_default()
                    .extend(extension.names);
            }
        }
    }

    /// Lists all folders in record order. Returns whether the root is among them.
    fn collect_folders(&mut self, batches: &[Batch]) -> bool {
        let records = batches
            .last()
            .map_or(0, |last| last.first_record.saturating_add(last.records));
        // One slot per record that was really read.
        self.folder_of = vec![NONE; usize::try_from(records).unwrap_or(0)];
        let mut has_root = false;
        for (batch_index, batch) in (0u32..).zip(batches) {
            for (entry_index, entry) in (0u32..).zip(&batch.entries) {
                if !entry.traits.has(Traits::DIR) {
                    continue;
                }
                let record = record_of(batch, entry);
                let place = if record == ROOT_RECORD {
                    has_root = true;
                    Place::Node(self.built.tree.root())
                } else if record < FIRST_USER_RECORD {
                    Place::Metadata
                } else {
                    Place::Pending
                };
                if place != Place::Pending {
                    self.add_metadata(entry.allocated);
                }
                let index = u32::try_from(self.folders.len()).unwrap_or(NONE);
                if let Some(slot) = usize::try_from(record)
                    .ok()
                    .and_then(|record| self.folder_of.get_mut(record))
                {
                    *slot = index;
                }
                self.folders.push(Folder {
                    sequence: entry.sequence,
                    batch: batch_index,
                    entry: entry_index,
                    home: Home::Orphans,
                    place,
                    depth: 0,
                });
            }
        }
        has_root
    }

    fn add_metadata(&mut self, bytes: u64) {
        self.built.metadata_allocated = self.built.metadata_allocated.saturating_add(bytes);
    }

    /// The folder a name refers to, if it exists and has not been replaced since.
    fn home_of(&self, parent: Parent) -> Home {
        usize::try_from(parent.record)
            .ok()
            .and_then(|record| self.folder_of.get(record).copied())
            .filter(|&index| {
                self.folders
                    .get(index as usize)
                    .is_some_and(|folder| folder.sequence == parent.sequence)
            })
            .map_or(Home::Orphans, Home::Folder)
    }

    /// Fills `candidates` with the names of an entry. An 8.3 name counts only if there is
    /// no other.
    fn gather_names(&mut self, batch: &Batch, entry: &Entry) {
        self.candidates.clear();
        self.candidates
            .extend(batch.parents(entry).map(|(index, parent)| Candidate {
                parent,
                text: Text::Batch(index),
            }));
        if entry.traits.has(Traits::MORE_NAMES)
            && let Some(more) = self.more_names.get(&record_of(batch, entry))
        {
            self.candidates
                .extend(more.iter().enumerate().map(|(index, name)| Candidate {
                    parent: Parent::of(name),
                    text: Text::Extension(index),
                }));
        }
        if self
            .candidates
            .iter()
            .any(|candidate| !candidate.parent.dos)
        {
            self.candidates.retain(|candidate| !candidate.parent.dos);
        } else {
            self.candidates.truncate(1);
        }
    }

    /// The first gathered name in an existing folder, or else the first one.
    fn primary(&self) -> Option<(usize, Candidate, Home)> {
        let mut names = self.candidates.iter().copied().enumerate();
        names
            .clone()
            .map(|(index, name)| (index, name, self.home_of(name.parent)))
            .find(|&(_, _, home)| home != Home::Orphans)
            .or_else(|| {
                names
                    .next()
                    .map(|(index, name)| (index, name, Home::Orphans))
            })
    }

    /// Puts the characters of a name into `units`.
    fn spell(&mut self, batch: &Batch, entry: &Entry, name: Option<Candidate>) {
        self.units.clear();
        let record = record_of(batch, entry);
        match name.map(|name| name.text) {
            Some(Text::Batch(index)) => batch.name(index, &mut self.units),
            Some(Text::Extension(index)) => {
                let more = self.more_names.get(&record);
                if let Some(name) = more.and_then(|names| names.get(index)) {
                    self.units.extend_from_slice(&name.name);
                }
            }
            None => {}
        }
        if self.units.is_empty() {
            self.units
                .extend(format!("Unnamed record {record}").encode_utf16());
        }
    }

    fn resolve_folders(&mut self, batches: &[Batch]) {
        for index in 0..self.folders.len() {
            let Some((batch, entry)) = self.folder_entry(batches, index) else {
                continue;
            };
            self.gather_names(batch, entry);
            let home = self.primary().map_or(Home::Orphans, |(_, _, home)| home);
            if let Some(folder) = self.folders.get_mut(index)
                && folder.place == Place::Pending
            {
                folder.home = home;
            }
        }
    }

    fn folder_entry<'a>(
        &self,
        batches: &'a [Batch],
        index: usize,
    ) -> Option<(&'a Batch, &'a Entry)> {
        let folder = self.folders.get(index)?;
        let batch = batches.get(folder.batch as usize)?;
        Some((batch, batch.entries.get(folder.entry as usize)?))
    }

    /// Makes an orphan of the lowest record in every cycle of folders; the rest of the
    /// cycle stays below it. Afterwards every chain of parents ends.
    fn cut_cycles(&mut self) {
        #[derive(Clone, Copy)]
        enum Seen {
            No,
            /// On the chain being followed.
            Now,
            Done,
        }
        let mut seen = vec![Seen::No; self.folders.len()];
        let mut chain: Vec<usize> = Vec::new();
        for start in 0..self.folders.len() {
            let mut current = start;
            loop {
                match seen.get(current).copied() {
                    Some(Seen::No) => {}
                    Some(Seen::Now) => {
                        // Folders are in record order, so the lowest index is wanted.
                        let cycle = chain.iter().skip_while(|&&index| index != current);
                        if let Some(folder) =
                            cycle.min().and_then(|&lowest| self.folders.get_mut(lowest))
                        {
                            folder.home = Home::Orphans;
                        }
                        break;
                    }
                    Some(Seen::Done) | None => break,
                }
                if let Some(state) = seen.get_mut(current) {
                    *state = Seen::Now;
                }
                chain.push(current);
                match self.folders.get(current) {
                    Some(Folder {
                        home: Home::Folder(parent),
                        place: Place::Pending,
                        ..
                    }) => current = *parent as usize,
                    _ => break,
                }
            }
            for index in chain.drain(..) {
                if let Some(state) = seen.get_mut(index) {
                    *state = Seen::Done;
                }
            }
        }
    }

    /// Reserves room in the tree, bounded by what is in memory already.
    fn reserve(&mut self, batches: &[Batch]) {
        let (mut nodes, mut bytes) = (0usize, 0usize);
        for batch in batches {
            let (names, text) = batch.name_totals();
            nodes = nodes.saturating_add(names);
            bytes = bytes.saturating_add(text);
        }
        // 8.3 names are not added, but wide ones grow from two to three bytes a unit.
        self.built.tree.reserve(nodes, bytes);
    }

    /// Adds all folders, parents first. Returns false if cancelled.
    fn add_folders(&mut self, batches: &[Batch], cancel: &CancelToken) -> Result<bool, ModelError> {
        let mut waiting = Vec::new();
        for start in 0..self.folders.len() {
            if start.is_multiple_of(CANCEL_INTERVAL) && cancel.is_cancelled() {
                return Ok(false);
            }
            let mut current = start;
            while let Some(folder) = self.folders.get(current)
                && folder.place == Place::Pending
            {
                waiting.push(current);
                match folder.home {
                    Home::Folder(parent) => current = parent as usize,
                    Home::Orphans => break,
                }
            }
            while let Some(index) = waiting.pop() {
                self.add_folder(batches, index)?;
            }
        }
        Ok(true)
    }

    /// Adds a folder whose parent already has a place.
    fn add_folder(&mut self, batches: &[Batch], index: usize) -> Result<(), ModelError> {
        let Some((batch, entry)) = self.folder_entry(batches, index) else {
            return Ok(());
        };
        let mut home = self
            .folders
            .get(index)
            .map_or(Home::Orphans, |folder| folder.home);
        let mut depth = 2;
        if let Home::Folder(parent) = home {
            let above = self.folders.get(parent as usize);
            depth = above.map_or(0, |folder| folder.depth).saturating_add(1);
            if depth > MAX_DEPTH {
                home = Home::Orphans;
                depth = 2;
            }
        }
        let place = match self.parent_node(home)? {
            None => {
                self.add_metadata(entry.allocated);
                Place::Metadata
            }
            Some(parent) => {
                self.gather_names(batch, entry);
                let name = self.primary().map(|(_, name, _)| name);
                self.spell(batch, entry, name);
                let (flags, attributes) = describe(entry);
                if flags.contains(NodeFlags::LINK) {
                    self.built.stats.links += 1;
                } else {
                    self.built.stats.dirs += 1;
                }
                Place::Node(self.built.tree.add_child(
                    parent,
                    &NewNode {
                        name: &self.units,
                        kind: NodeKind::Dir,
                        flags,
                        logical: 0,
                        allocated: entry.allocated,
                        modified: entry.modified,
                        created: entry.created,
                        attributes,
                    },
                )?)
            }
        };
        if let Some(folder) = self.folders.get_mut(index) {
            folder.place = place;
            folder.depth = depth;
        }
        Ok(())
    }

    /// The node to add a child to, or `None` if the child belongs to NTFS itself.
    fn parent_node(&mut self, home: Home) -> Result<Option<NodeId>, ModelError> {
        if let Home::Folder(index) = home {
            match self.folders.get(index as usize).map(|folder| folder.place) {
                Some(Place::Metadata) => return Ok(None),
                Some(Place::Node(node)) => return Ok(Some(node)),
                // Cannot happen: parents are added first.
                Some(Place::Pending) | None => {}
            }
        }
        self.built.orphans += 1;
        if let Some(node) = self.orphans {
            return Ok(Some(node));
        }
        let root = self.built.tree.root();
        let node = self.built.tree.add_child(
            root,
            &NewNode {
                name: &names::wide(ORPHANS),
                kind: NodeKind::Dir,
                flags: NodeFlags::default(),
                logical: 0,
                allocated: 0,
                modified: 0,
                created: 0,
                attributes: attr::DIRECTORY,
            },
        )?;
        self.orphans = Some(node);
        Ok(Some(node))
    }

    /// Adds the files of a batch. A file with several names gets a node for each, but its
    /// sizes are counted at the first one only.
    fn add_files(&mut self, batch: &Batch) -> Result<(), ModelError> {
        for entry in &batch.entries {
            if entry.traits.has(Traits::DIR) {
                continue;
            }
            if record_of(batch, entry) < FIRST_USER_RECORD {
                self.add_metadata(entry.allocated);
                continue;
            }
            self.gather_names(batch, entry);
            let (first, name, home) = match self.primary() {
                Some((index, name, home)) => (index, Some(name), home),
                None => (0, None, Home::Orphans),
            };
            let Some(parent) = self.parent_node(home)? else {
                self.add_metadata(entry.allocated);
                continue;
            };
            let (flags, attributes) = describe(entry);
            self.spell(batch, entry, name);
            self.add_file(parent, entry, flags, attributes)?;

            for index in 0..self.candidates.len() {
                let Some(name) = self
                    .candidates
                    .get(index)
                    .copied()
                    .filter(|_| index != first)
                else {
                    continue;
                };
                let Some(parent) = self.parent_node(self.home_of(name.parent))? else {
                    continue;
                };
                self.spell(batch, entry, Some(name));
                let flags = flags.union(NodeFlags::HARD_LINK);
                self.add_file(parent, entry, flags, attributes)?;
                self.built.hard_links += 1;
            }
        }
        Ok(())
    }

    /// Adds a file named `units`.
    fn add_file(
        &mut self,
        parent: NodeId,
        entry: &Entry,
        flags: NodeFlags,
        attributes: u32,
    ) -> Result<(), ModelError> {
        let link = flags.contains(NodeFlags::LINK);
        let counted = !flags.contains(NodeFlags::HARD_LINK);
        self.built.tree.add_child(
            parent,
            &NewNode {
                name: &self.units,
                kind: NodeKind::File,
                flags,
                logical: if link || !counted { 0 } else { entry.logical },
                allocated: if counted { entry.allocated } else { 0 },
                modified: entry.modified,
                created: entry.created,
                attributes,
            },
        )?;
        let stats = &mut self.built.stats;
        if link {
            stats.links += 1;
        } else {
            stats.files += 1;
            if flags.contains(NodeFlags::ONLINE_ONLY) {
                stats.online_only += 1;
            }
        }
        Ok(())
    }
}
