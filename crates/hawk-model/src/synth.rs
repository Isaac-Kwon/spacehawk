//! Seeded random numbers and synthetic trees, for tests and benchmarks.

use crate::names::wide;
use crate::{NewNode, NodeFlags, NodeId, NodeKind, Tree};

/// A small seeded generator (SplitMix64). Not for cryptography.
#[derive(Debug, Clone)]
pub struct Rng {
    state: u64,
}

impl Rng {
    pub fn new(seed: u64) -> Rng {
        Rng { state: seed }
    }

    pub fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// A number in `0..bound`; 0 if `bound` is 0.
    pub fn below(&mut self, bound: u64) -> u64 {
        // The high half of the product is always below `bound`.
        ((u128::from(self.next_u64()) * u128::from(bound)) >> 64) as u64
    }
}

const EXTENSIONS: [&str; 12] = [
    "rs", "js", "json", "txt", "dll", "exe", "png", "jpg", "mp4", "zip", "vhdx", "",
];
const MAX_DEPTH: u32 = 24;

/// A tree with exactly `files` files in folders of varying depth. The same seed always
/// gives the same tree.
pub fn generate(seed: u64, files: u32) -> Tree {
    let mut rng = Rng::new(seed);
    let mut tree = Tree::new(&wide("synthetic"));
    // Folders that can receive entries, with their depth.
    let mut folders: Vec<(NodeId, u32)> = vec![(tree.root(), 0)];

    for number in 0..files {
        if rng.below(10) == 0 {
            let (parent, depth) = pick(&folders, &mut rng, tree.root());
            if depth < MAX_DEPTH {
                let name = wide(&format!("dir{}", folders.len()));
                let folder = NewNode {
                    name: &name,
                    kind: NodeKind::Dir,
                    flags: NodeFlags::default(),
                    logical: 0,
                    allocated: 0,
                    modified: 0,
                    created: 0,
                    attributes: 0x10,
                };
                // Adding fails only when the tree is full.
                let Ok(id) = tree.add_child(parent, &folder) else {
                    break;
                };
                folders.push((id, depth + 1));
            }
        }

        let (parent, _) = pick(&folders, &mut rng, tree.root());
        let extension = usize::try_from(rng.below(EXTENSIONS.len() as u64))
            .ok()
            .and_then(|i| EXTENSIONS.get(i))
            .copied()
            .unwrap_or_default();
        let dot = if extension.is_empty() { "" } else { "." };
        let name = wide(&format!("file{number}{dot}{extension}"));
        // Many small files and a few very large ones.
        let magnitude = rng.below(31);
        let logical = rng.below(1 << magnitude);
        let allocated = if logical < 700 {
            0
        } else {
            logical.next_multiple_of(4096)
        };
        let file = NewNode {
            name: &name,
            kind: NodeKind::File,
            flags: NodeFlags::default(),
            logical,
            allocated,
            // Within about ten years after 2016.
            modified: 131_000_000_000_000_000 + rng.below(3_000_000_000_000_000),
            created: 0,
            attributes: 0x20,
        };
        if tree.add_child(parent, &file).is_err() {
            break;
        }
    }
    tree
}

fn pick(folders: &[(NodeId, u32)], rng: &mut Rng, root: NodeId) -> (NodeId, u32) {
    usize::try_from(rng.below(folders.len() as u64))
        .ok()
        .and_then(|i| folders.get(i))
        .copied()
        .unwrap_or((root, 0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn is_deterministic_and_has_the_requested_files() {
        let tree = generate(7, 5000);
        let again = generate(7, 5000);
        assert_eq!(tree.file_count(tree.root()), 5000);
        assert_eq!(tree.len(), again.len());
        assert_eq!(
            tree.total_allocated(tree.root()),
            again.total_allocated(again.root())
        );
        assert!(tree.dir_count(tree.root()) > 100);
        tree.check_invariants().expect("seed 7");
    }

    #[test]
    fn below_stays_in_range() {
        let mut rng = Rng::new(1);
        assert_eq!(rng.below(0), 0);
        assert_eq!(rng.below(1), 0);
        for _ in 0..1000 {
            assert!(rng.below(13) < 13);
        }
    }
}
