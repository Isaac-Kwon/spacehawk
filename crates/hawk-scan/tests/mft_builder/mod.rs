//! Builds small NTFS volumes in memory: a boot sector, an MFT with any fragmentation and
//! file records made of the given attributes. Only what the scanner reads is filled in.

pub const STANDARD_INFORMATION: u32 = 0x10;
pub const ATTRIBUTE_LIST: u32 = 0x20;
pub const FILE_NAME: u32 = 0x30;
pub const DATA: u32 = 0x80;
pub const INDEX_ALLOCATION: u32 = 0xA0;
pub const REPARSE_POINT: u32 = 0xC0;
pub const EA: u32 = 0xE0;

pub const SPARSE: u16 = 0x8000;
pub const COMPRESSED: u16 = 0x0001;

/// Name spaces of `$FILE_NAME`.
pub const POSIX: u8 = 0;
pub const WIN32: u8 = 1;
pub const DOS: u8 = 2;

pub const ROOT: (u64, u16) = (5, 5);
pub const CREATED: u64 = 130_000_000_000_000_000;
pub const MODIFIED: u64 = 131_000_000_000_000_000;

/// A start cluster (`None` for a hole) and a number of clusters.
pub type Run = (Option<u64>, u64);

pub fn reference((record, sequence): (u64, u16)) -> u64 {
    record | (u64::from(sequence) << 48)
}

fn put(buffer: &mut [u8], offset: usize, bytes: &[u8]) {
    buffer[offset..offset + bytes.len()].copy_from_slice(bytes);
}

fn pad(bytes: &mut Vec<u8>) {
    bytes.resize(bytes.len().next_multiple_of(8), 0);
}

fn utf16(text: &str) -> Vec<u8> {
    text.encode_utf16().flat_map(u16::to_le_bytes).collect()
}

fn header(kind: u32, name: &str, flags: u16, size: usize) -> Vec<u8> {
    let mut bytes = vec![0; size];
    put(&mut bytes, 0x00, &kind.to_le_bytes());
    bytes[0x09] = name.encode_utf16().count() as u8;
    put(&mut bytes, 0x0A, &(size as u16).to_le_bytes());
    put(&mut bytes, 0x0C, &flags.to_le_bytes());
    bytes.extend(utf16(name));
    pad(&mut bytes);
    bytes
}

fn finish(mut bytes: Vec<u8>) -> Vec<u8> {
    pad(&mut bytes);
    let length = bytes.len() as u32;
    put(&mut bytes, 0x04, &length.to_le_bytes());
    bytes
}

fn encode_runs(runs: &[Run]) -> Vec<u8> {
    let mut bytes = Vec::new();
    let mut previous = 0i64;
    for &(lcn, clusters) in runs {
        bytes.push(if lcn.is_some() { 0x44 } else { 0x04 });
        bytes.extend_from_slice(&(clusters as u32).to_le_bytes());
        if let Some(lcn) = lcn {
            let lcn = lcn as i64;
            bytes.extend_from_slice(&((lcn - previous) as i32).to_le_bytes());
            previous = lcn;
        }
    }
    bytes.push(0);
    bytes
}

/// A file record under construction.
#[derive(Clone)]
pub struct Record {
    sequence: u16,
    flags: u16,
    base: u64,
    attributes: Vec<Vec<u8>>,
}

impl Record {
    fn new(sequence: u16, flags: u16, base: u64) -> Self {
        Self {
            sequence,
            flags,
            base,
            attributes: Vec::new(),
        }
    }

    /// A file with standard information.
    pub fn file(sequence: u16) -> Self {
        Self::new(sequence, 1, 0).standard(0x20)
    }

    pub fn dir(sequence: u16) -> Self {
        Self::new(sequence, 3, 0).standard(0)
    }

    pub fn extension(sequence: u16, base: (u64, u16)) -> Self {
        Self::new(sequence, 1, reference(base))
    }

    fn standard(self, attributes: u32) -> Self {
        let mut value = vec![0; 0x48];
        put(&mut value, 0x00, &CREATED.to_le_bytes());
        put(&mut value, 0x08, &MODIFIED.to_le_bytes());
        put(&mut value, 0x20, &attributes.to_le_bytes());
        self.resident(STANDARD_INFORMATION, "", &value)
    }

    /// Changes the Windows attributes of a file or folder.
    pub fn attributes(mut self, attributes: u32) -> Self {
        self.attributes.remove(0);
        let rest = std::mem::take(&mut self.attributes);
        let mut record = self.standard(attributes);
        record.attributes.extend(rest);
        record
    }

    pub fn resident(mut self, kind: u32, name: &str, value: &[u8]) -> Self {
        let mut bytes = header(kind, name, 0, 0x18);
        let offset = bytes.len() as u16;
        put(&mut bytes, 0x10, &(value.len() as u32).to_le_bytes());
        put(&mut bytes, 0x14, &offset.to_le_bytes());
        bytes.extend_from_slice(value);
        self.attributes.push(finish(bytes));
        self
    }

    /// An attribute in clusters. `first_vcn` is above 0 in a continuation.
    pub fn stored(
        mut self,
        (kind, name): (u32, &str),
        flags: u16,
        first_vcn: u64,
        real: u64,
        runs: &[Run],
    ) -> Self {
        let mut bytes = header(kind, name, flags, if flags == 0 { 0x40 } else { 0x48 });
        let clusters: u64 = runs.iter().map(|run| run.1).sum();
        bytes[0x08] = 1;
        let offset = bytes.len() as u16;
        put(&mut bytes, 0x10, &first_vcn.to_le_bytes());
        put(&mut bytes, 0x18, &(first_vcn + clusters - 1).to_le_bytes());
        put(&mut bytes, 0x20, &offset.to_le_bytes());
        // Deliberately wrong: sizes must come from the runs.
        put(&mut bytes, 0x28, &u64::MAX.to_le_bytes());
        put(&mut bytes, 0x30, &real.to_le_bytes());
        put(&mut bytes, 0x38, &real.to_le_bytes());
        bytes.extend(encode_runs(runs));
        self.attributes.push(finish(bytes));
        self
    }

    /// Main data in clusters.
    pub fn data(self, real: u64, runs: &[Run]) -> Self {
        self.stored((DATA, ""), 0, 0, real, runs)
    }

    pub fn name(self, parent: (u64, u16), space: u8, name: &str) -> Self {
        let mut value = vec![0; 0x42];
        put(&mut value, 0x00, &reference(parent).to_le_bytes());
        value[0x40] = name.encode_utf16().count() as u8;
        value[0x41] = space;
        value.extend(utf16(name));
        self.resident(FILE_NAME, "", &value)
    }

    /// The record as on disk, with the update sequence applied.
    fn encode(&self, size: usize) -> Vec<u8> {
        const ARRAY: usize = 0x30;
        const NUMBER: [u8; 2] = [0x5A, 0xA5];
        let strides = size / 512;
        let mut record = vec![0; size];
        let first = (ARRAY + 2 * (strides + 1)).next_multiple_of(8);
        put(&mut record, 0x00, b"FILE");
        put(&mut record, 0x04, &(ARRAY as u16).to_le_bytes());
        put(&mut record, 0x06, &(strides as u16 + 1).to_le_bytes());
        put(&mut record, 0x10, &self.sequence.to_le_bytes());
        put(&mut record, 0x14, &(first as u16).to_le_bytes());
        put(&mut record, 0x16, &self.flags.to_le_bytes());
        put(&mut record, 0x1C, &(size as u32).to_le_bytes());
        put(&mut record, 0x20, &self.base.to_le_bytes());
        let mut offset = first;
        for attribute in &self.attributes {
            put(&mut record, offset, attribute);
            offset += attribute.len();
        }
        put(&mut record, offset, &u32::MAX.to_le_bytes());
        put(&mut record, 0x18, &(offset as u32 + 8).to_le_bytes());

        put(&mut record, ARRAY, &NUMBER);
        for stride in 0..strides {
            let end = (stride + 1) * 512 - 2;
            let original = [record[end], record[end + 1]];
            put(&mut record, ARRAY + 2 * (stride + 1), &original);
            put(&mut record, end, &NUMBER);
        }
        record
    }
}

/// One entry of an `$ATTRIBUTE_LIST`.
pub fn list_entry(kind: u32, first_vcn: u64, record: (u64, u16)) -> Vec<u8> {
    let mut entry = vec![0; 0x20];
    put(&mut entry, 0x00, &kind.to_le_bytes());
    put(&mut entry, 0x04, &0x20u16.to_le_bytes());
    entry[0x07] = 0x1A;
    put(&mut entry, 0x08, &first_vcn.to_le_bytes());
    put(&mut entry, 0x10, &reference(record).to_le_bytes());
    entry
}

/// The geometry of a volume and where its MFT lies.
#[derive(Clone)]
pub struct Layout {
    pub sector: usize,
    pub cluster: usize,
    pub record: usize,
    pub total_clusters: u64,
    /// Start and length of every fragment of the MFT, in clusters.
    pub mft: Vec<(u64, u64)>,
}

impl Default for Layout {
    /// 64 records in three fragments that are not in disk order.
    fn default() -> Self {
        Self {
            sector: 512,
            cluster: 4096,
            record: 1024,
            total_clusters: 509,
            mft: vec![(16, 8), (40, 4), (30, 4)],
        }
    }
}

impl Layout {
    pub fn mft_bytes(&self) -> u64 {
        self.mft.iter().map(|run| run.1).sum::<u64>() * self.cluster as u64
    }

    fn mft_runs(&self) -> Vec<Run> {
        self.mft.iter().map(|&(lcn, n)| (Some(lcn), n)).collect()
    }
}

/// First cluster of `$Bitmap`; `$MFTMirr` is in the cluster before it.
const BITMAP_LCN: u64 = 5;
/// Clusters marked as used in `$Bitmap`.
pub const USED_CLUSTERS: u64 = 100;

/// A volume under construction.
#[derive(Clone)]
pub struct Image {
    pub layout: Layout,
    pub bytes: Vec<u8>,
}

impl Image {
    /// A volume holding `$MFT`, the root folder, `$Bitmap` and `$Extend`.
    pub fn new(layout: Layout) -> Self {
        let mut image = Self {
            bytes: vec![0; layout.total_clusters as usize * layout.cluster],
            layout,
        };
        image.write_boot_sector();
        let layout = image.layout.clone();
        image.put(
            0,
            &Record::file(1)
                .name(ROOT, WIN32, "$MFT")
                .data(layout.mft_bytes(), &layout.mft_runs()),
        );
        image.put(5, &Record::dir(5).name(ROOT, WIN32, "."));
        let bitmap = layout.total_clusters.div_ceil(8);
        let clusters = bitmap.div_ceil(layout.cluster as u64);
        image.put(
            6,
            &Record::file(6)
                .name(ROOT, WIN32, "$Bitmap")
                .data(bitmap, &[(Some(BITMAP_LCN), clusters)]),
        );
        image.put(11, &Record::dir(11).name(ROOT, WIN32, "$Extend"));

        let start = BITMAP_LCN as usize * layout.cluster;
        for bit in 0..bitmap * 8 {
            // The bits after the last cluster are set, as on a real volume.
            if bit < USED_CLUSTERS || bit >= layout.total_clusters {
                image.bytes[start + bit as usize / 8] |= 1 << (bit % 8);
            }
        }
        image
    }

    fn write_boot_sector(&mut self) {
        let Layout {
            sector,
            cluster,
            record,
            total_clusters,
            ref mft,
        } = self.layout;
        let boot = &mut self.bytes;
        put(boot, 0x03, b"NTFS    ");
        put(boot, 0x0B, &(sector as u16).to_le_bytes());
        boot[0x0D] = (cluster / sector) as u8;
        let sectors = total_clusters * (cluster / sector) as u64;
        put(boot, 0x28, &sectors.to_le_bytes());
        put(boot, 0x30, &mft[0].0.to_le_bytes());
        put(boot, 0x38, &(BITMAP_LCN - 1).to_le_bytes());
        boot[0x40] = if record >= cluster {
            (record / cluster) as u8
        } else {
            0u8.wrapping_sub(record.trailing_zeros() as u8)
        };
        // 4096 bytes per index record.
        boot[0x44] = 0xF4;
        put(boot, 0x1FE, &[0x55, 0xAA]);
    }

    /// The position of a byte of the MFT.
    pub fn position(&self, mut offset: usize) -> usize {
        let cluster = self.layout.cluster;
        for &(lcn, clusters) in &self.layout.mft {
            let length = clusters as usize * cluster;
            if offset < length {
                return lcn as usize * cluster + offset;
            }
            offset -= length;
        }
        panic!("outside the MFT");
    }

    pub fn put(&mut self, number: usize, record: &Record) {
        let size = self.layout.record;
        for (index, byte) in record.encode(size).into_iter().enumerate() {
            let at = self.position(number * size + index);
            self.bytes[at] = byte;
        }
    }

    /// Writes raw clusters.
    pub fn put_cluster(&mut self, lcn: u64, bytes: &[u8]) {
        put(&mut self.bytes, lcn as usize * self.layout.cluster, bytes);
    }

    /// Copies record 0 to `$MFTMirr`.
    pub fn mirror(&mut self) {
        let start = self.position(0);
        let record = self.bytes[start..start + self.layout.record].to_vec();
        self.put_cluster(BITMAP_LCN - 1, &record);
    }
}
