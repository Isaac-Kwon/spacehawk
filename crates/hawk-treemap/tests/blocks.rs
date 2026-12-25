#![forbid(unsafe_code)]

//! The folder block view of the treemap.

use std::collections::BTreeSet;
use std::sync::Arc;

use hawk_model::synth::{Rng, generate};
use hawk_model::{NewNode, NodeFlags, NodeId, NodeKind, Tree};
use hawk_treemap::{BlockClick, Blocks, Item, MapOptions, Rect, Tile, Treemap};

const HEADER: u32 = 20;
const FRAME: u32 = 3;

fn options(zoom: NodeId, open: &[NodeId]) -> MapOptions {
    MapOptions {
        zoom,
        width: 800,
        height: 600,
        free: 0,
        unexplained: 0,
        dark: false,
        color: Default::default(),
        blocks: Some(Blocks {
            open: Arc::new(open.iter().copied().collect()),
            header: HEADER,
            frame: FRAME,
            min_side: 6,
        }),
    }
}

fn build(tree: &Tree, options: MapOptions) -> Treemap {
    Treemap::build(tree, options, &|| false).expect("not cancelled")
}

fn add(tree: &mut Tree, parent: NodeId, name: &str, kind: NodeKind, allocated: u64) -> NodeId {
    let name: Vec<u16> = name.encode_utf16().collect();
    let node = NewNode {
        name: &name,
        kind,
        flags: NodeFlags::default(),
        logical: allocated,
        allocated,
        modified: 0,
        created: 0,
        attributes: 0,
    };
    tree.add_child(parent, &node).expect("room for a node")
}

struct Sample {
    tree: Tree,
    big: NodeId,
    inner: NodeId,
    deep: NodeId,
    other: NodeId,
    tiny: NodeId,
    hollow: NodeId,
    file: NodeId,
}

fn sample() -> Sample {
    use NodeKind::{Dir, File};
    let mut tree = Tree::new(&"root".encode_utf16().collect::<Vec<u16>>());
    let root = tree.root();
    let big = add(&mut tree, root, "big", Dir, 0);
    let inner = add(&mut tree, big, "inner", Dir, 0);
    let deep = add(&mut tree, inner, "deep.log", File, 300_000);
    add(&mut tree, inner, "more.txt", File, 100_000);
    add(&mut tree, big, "side.txt", File, 200_000);
    let other = add(&mut tree, root, "other", Dir, 0);
    add(&mut tree, other, "a.log", File, 250_000);
    // About 20 x 20 pixels: visible, but without room below a header.
    let tiny = add(&mut tree, root, "tiny", Dir, 0);
    add(&mut tree, tiny, "b.txt", File, 800);
    let hollow = add(&mut tree, root, "hollow", Dir, 50_000);
    add(&mut tree, hollow, "empty.txt", File, 0);
    let file = add(&mut tree, root, "c.txt", File, 100_000);
    Sample {
        tree,
        big,
        inner,
        deep,
        other,
        tiny,
        hollow,
        file,
    }
}

fn find(map: &Treemap, node: NodeId) -> Option<usize> {
    let mut items = map.items().iter();
    items.position(|item| item.merged == 0 && item.id == Tile::Node(node))
}

fn cell(map: &Treemap, node: NodeId) -> &Item<Tile> {
    &map.items()[find(map, node).expect("the node has a cell")]
}

fn click(sample: &Sample, map: &Treemap, node: NodeId) -> Option<BlockClick> {
    map.block_click(&sample.tree, find(map, node).expect("the node has a cell"))
}

fn overlap(a: Rect, b: Rect) -> bool {
    let w = (a.x + a.w).min(b.x + b.w) - a.x.max(b.x);
    let h = (a.y + a.h).min(b.y + b.h) - a.y.max(b.y);
    w > 0.01 && h > 0.01
}

/// Checks nesting, the space kept free, and that siblings do not overlap.
fn check(map: &Treemap, label: &str) {
    let items = map.items();
    let mut siblings: Vec<Vec<Rect>> = vec![Vec::new(); items.len()];
    for item in items.iter().skip(1) {
        let parent = &items[item.parent as usize];
        // The zoomed folder and what is around it keep no space free.
        let whole = parent.id == Tile::Root || parent.id == Tile::Node(map.options().zoom);
        let (frame, header) = if whole {
            (0.0, 0.0)
        } else {
            (FRAME as f32, HEADER as f32)
        };
        let (r, p) = (item.rect, parent.rect);
        assert!(
            r.x >= p.x + frame - 0.01
                && r.y >= p.y + frame + header - 0.01
                && r.x + r.w <= p.x + p.w - frame + 0.01
                && r.y + r.h <= p.y + p.h - frame + 0.01,
            "{label}: {item:?} leaves {parent:?}"
        );
        siblings[item.parent as usize].push(r);
    }
    for group in &siblings {
        for (index, &a) in group.iter().enumerate() {
            for &b in &group[index + 1..] {
                assert!(!overlap(a, b), "{label}: {a:?} overlaps {b:?}");
            }
        }
    }
}

#[test]
fn the_first_view_shows_only_direct_children() {
    let s = sample();
    let map = build(&s.tree, options(s.tree.root(), &[]));
    check(&map, "first view");
    assert_eq!(map.items().len(), 6);
    assert!(map.items()[1..].iter().all(|i| i.leaf && i.depth == 1));
    assert_eq!(map.block_click(&s.tree, 0), None);
    assert_eq!(click(&s, &map, s.big), Some(BlockClick::Split(s.big)));
    assert_eq!(click(&s, &map, s.other), Some(BlockClick::Split(s.other)));
    assert_eq!(click(&s, &map, s.tiny), Some(BlockClick::TooSmall(s.tiny)));
    assert_eq!(click(&s, &map, s.hollow), None);
    assert_eq!(click(&s, &map, s.file), None);
    assert_eq!(map.block_click(&s.tree, 99), None);
    // An entry in a closed folder is found at that folder.
    assert_eq!(map.locate(&s.tree, s.deep), Some(cell(&map, s.big).rect));
}

#[test]
fn opening_a_block_moves_no_other() {
    let s = sample();
    let root = s.tree.root();
    let first = build(&s.tree, options(root, &[]));
    let opened = build(&s.tree, options(root, &[s.big, s.tiny]));
    let nested = build(&s.tree, options(root, &[s.big, s.inner]));
    for map in [&opened, &nested] {
        check(map, "open");
        for (before, after) in first.items().iter().zip(map.items()) {
            assert_eq!((before.id, before.rect), (after.id, after.rect));
        }
    }
    assert_eq!(opened.items().len(), first.items().len() + 2);
    assert!(!cell(&opened, s.big).leaf);
    assert!(cell(&opened, s.inner).leaf);
    // Open, but without room.
    assert!(cell(&opened, s.tiny).leaf);
    assert_eq!(
        click(&s, &opened, s.tiny),
        Some(BlockClick::TooSmall(s.tiny))
    );
    assert_eq!(cell(&opened, s.inner).rect, cell(&nested, s.inner).rect);
    assert_eq!(cell(&nested, s.deep).depth, 3);

    // Closing the outer folder hides the inner one, which is still in the set.
    let closed = build(&s.tree, options(root, &[s.inner]));
    assert_eq!(closed.items(), first.items());
}

#[test]
fn the_header_and_the_frame_belong_to_the_open_folder() {
    let s = sample();
    let map = build(&s.tree, options(s.tree.root(), &[s.big]));
    let index = find(&map, s.big).expect("a cell");
    let r = map.items()[index].rect;
    for (x, y) in [
        (r.x + r.w / 2.0, r.y + 1.0),
        (r.x + r.w / 2.0, r.y + (HEADER + FRAME) as f32 - 0.5),
        (r.x + 1.0, r.y + r.h / 2.0),
        (r.x + r.w / 2.0, r.y + r.h - 1.0),
    ] {
        assert_eq!(map.hit(x, y), Some(index));
    }
    assert_eq!(
        map.block_click(&s.tree, index),
        Some(BlockClick::Merge(s.big))
    );
    let below = map.hit(r.x + r.w / 2.0, r.y + (HEADER + FRAME) as f32 + 1.0);
    assert_ne!(below, Some(index));
}

#[test]
fn a_zoomed_folder_is_open_next_to_free_space() {
    let s = sample();
    let mut options = options(s.big, &[]);
    options.free = 500_000;
    options.unexplained = 100_000;
    let map = build(&s.tree, options);
    check(&map, "free space");
    assert!(!cell(&map, s.big).leaf);
    assert!(cell(&map, s.inner).leaf);
    assert_eq!(click(&s, &map, s.big), None);
    assert_eq!(click(&s, &map, s.inner), Some(BlockClick::Split(s.inner)));
    assert!(map.is_split(s.big) && !map.is_split(s.inner));

    // It opens where any other folder would be too small.
    let mut nearly_empty = map.options().clone();
    nearly_empty.free = 39_000_000;
    assert!(build(&s.tree, nearly_empty).is_split(s.big));
    for tile in [Tile::Root, Tile::Free, Tile::Unexplained] {
        let index = map.items().iter().position(|item| item.id == tile);
        assert_eq!(map.block_click(&s.tree, index.expect("a tile")), None);
    }
}

#[test]
fn captions_go_to_the_largest_cells() {
    let s = sample();
    let map = build(&s.tree, options(s.tree.root(), &[s.big]));
    let all = map.captions(40.0, 30.0, 100);
    let names: Vec<Tile> = all.iter().map(|&index| map.items()[index].id).collect();
    assert_eq!(names[..2], [Tile::Node(s.big), Tile::Node(s.inner)]);
    assert!(!names.contains(&Tile::Node(s.tiny)));
    assert!(!names.contains(&Tile::Node(s.tree.root())));
    assert_eq!(map.captions(40.0, 30.0, 2), all[..2]);
    // An open folder needs only the width.
    assert_eq!(map.captions(40.0, 10_000.0, 9), all[..1]);

    let mut full = options(s.tree.root(), &[]);
    full.blocks = None;
    let full = build(&s.tree, full);
    assert!(full.captions(0.0, 0.0, 9).is_empty());
    assert_eq!(click(&s, &full, s.big), None);
}

#[test]
fn pictures_show_blocks_borders_and_highlights() {
    let s = sample();
    for dark in [false, true] {
        let mut options = options(s.tree.root(), &[s.big]);
        options.dark = dark;
        let map = build(&s.tree, options);
        let pixels = map.render(&s.tree, &|| false).expect("a picture");
        assert_eq!(pixels.len(), 800 * 600 * 4);
        let at = |pixels: &[u8], x: f32, y: f32| {
            let start = (y as usize * 800 + x as usize) * 4;
            <[u8; 4]>::try_from(&pixels[start..start + 4]).expect("a pixel")
        };
        let background = if dark { 32 } else { 243 };
        let background = [background, background, background, 255];
        let open = cell(&map, s.big).rect;
        assert_eq!(at(&pixels, open.x + 9.0, open.y + 9.0), background);
        assert_ne!(at(&pixels, open.x + 9.0, open.y), background);
        let closed = cell(&map, s.other).rect;
        let (x, y) = (closed.x + closed.w / 2.0, closed.y + closed.h / 2.0);
        let [b, _, r, _] = at(&pixels, x, y);
        assert!(b > r + 30, "blue {b}, red {r}");
        let right = (closed.x + closed.w).round() - 1.0;
        assert_eq!(at(&pixels, right, y), background);

        let veil = map.highlight(&s.tree, "log", &|| false).expect("a veil");
        assert_eq!(veil.len(), pixels.len());
        // The closed folder holds only such files, the plain file is none.
        assert_eq!(at(&veil, x, y)[3], 0);
        let file = cell(&map, s.file).rect;
        let middle = (file.x + file.w / 2.0, file.y + file.h / 2.0);
        assert!(at(&veil, middle.0, middle.1)[3] > 150);
    }
}

#[test]
fn random_trees_with_random_open_folders() {
    for seed in 0..20 {
        let label = format!("seed {seed}");
        let tree = generate(seed, 3000);
        let mut rng = Rng::new(seed);
        let count = u32::try_from(tree.len()).expect("a small tree");
        let ids = || (0..count).map(NodeId);
        let open: BTreeSet<NodeId> = ids()
            .filter(|&id| tree.kind(id) == NodeKind::Dir && rng.below(2) == 0)
            .collect();
        let list: Vec<NodeId> = open.iter().copied().collect();
        let mut wanted = options(tree.root(), &list);
        wanted.free = tree.total_allocated(tree.root()) / 3 * (seed % 2);
        let map = build(&tree, wanted);
        check(&map, &label);
        for (index, item) in map.items().iter().enumerate() {
            let Tile::Node(node) = item.id else { continue };
            if !item.leaf {
                assert!(node == tree.root() || open.contains(&node), "{label}");
            }
            match map.block_click(&tree, index) {
                // A click on a closed folder with room is one that had not been opened.
                Some(BlockClick::Split(id)) => {
                    assert!(item.leaf && id == node && !open.contains(&id), "{label}");
                }
                Some(BlockClick::TooSmall(id)) => assert!(item.leaf && id == node, "{label}"),
                Some(BlockClick::Merge(id)) => assert!(!item.leaf && id == node, "{label}"),
                None => {}
            }
        }
        for id in ids().filter(|&id| tree.total_allocated(id) > 0) {
            assert!(map.locate(&tree, id).is_some(), "{label}: {id:?}");
        }
    }
}
