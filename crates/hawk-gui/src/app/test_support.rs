//! Small trees for the tests of this module.

use hawk_model::names::wide;
use hawk_model::{NewNode, NodeFlags, NodeId, NodeKind, Tree};

/// Adds a file whose logical size equals its allocated size.
pub(crate) fn file(tree: &mut Tree, parent: NodeId, name: &str, size: u64) -> NodeId {
    add(tree, parent, name, NodeKind::File, size, 0)
}

/// Adds an empty folder.
pub(crate) fn dir(tree: &mut Tree, parent: NodeId, name: &str) -> NodeId {
    add(tree, parent, name, NodeKind::Dir, 0, 0)
}

/// Adds an entry with a modification time, which is also its creation time.
pub(crate) fn add(
    tree: &mut Tree,
    parent: NodeId,
    name: &str,
    kind: NodeKind,
    size: u64,
    modified: u64,
) -> NodeId {
    let node = NewNode {
        name: &wide(name),
        kind,
        flags: NodeFlags::default(),
        logical: size,
        allocated: size,
        modified,
        created: modified,
        attributes: 0,
    };
    tree.add_child(parent, &node).expect("add")
}

/// The entry with these names below the root.
pub(crate) fn find(tree: &Tree, names: &[&str]) -> NodeId {
    names.iter().fold(tree.root(), |folder, name| {
        tree.children(folder)
            .into_iter()
            .find(|&child| tree.name_lossy(child) == *name)
            .expect("the entry exists")
    })
}

/// `root` holding `big` (`deep` holding `x.bin`, and `y.txt`), `small` (`z.txt`) and
/// `note.txt`, in this order by size.
pub(crate) fn sample(root: &str) -> Tree {
    let mut tree = Tree::new(&wide(root));
    let top = tree.root();
    let small = dir(&mut tree, top, "small");
    file(&mut tree, small, "z.txt", 50);
    file(&mut tree, top, "note.txt", 10);
    let big = dir(&mut tree, top, "big");
    file(&mut tree, big, "y.txt", 100);
    let deep = dir(&mut tree, big, "deep");
    file(&mut tree, deep, "x.bin", 1000);
    tree
}

/// The sample with a folder `many` of more files than are sorted at once.
pub(crate) fn sample_with_many(root: &str) -> Tree {
    let mut tree = sample(root);
    let top = tree.root();
    let many = dir(&mut tree, top, "many");
    for number in 0..=super::rows::INLINE_LIMIT {
        file(&mut tree, many, &format!("f{number}"), 10_000 + number);
    }
    tree
}
