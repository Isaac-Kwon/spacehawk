#![forbid(unsafe_code)]

//! The treemap of a `hawk_model::Tree`.

use hawk_model::synth::{Rng, generate};
use hawk_model::{NewNode, NodeFlags, NodeId, NodeKind, Tree};
use hawk_treemap::{Item, MapOptions, Rect, Tile, Treemap, hit_test, zoom_step};

const WIDTH: u32 = 800;
const HEIGHT: u32 = 600;

fn options(zoom: NodeId) -> MapOptions {
    MapOptions {
        zoom,
        width: WIDTH,
        height: HEIGHT,
        free: 0,
        unexplained: 0,
        dark: false,
        color: Default::default(),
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

fn new_tree() -> Tree {
    Tree::new(&"root".encode_utf16().collect::<Vec<u16>>())
}

/// The folder with the most files below the root.
fn largest_folder(tree: &Tree) -> NodeId {
    tree.children(tree.root())
        .into_iter()
        .filter(|&id| tree.kind(id) == NodeKind::Dir)
        .max_by_key(|&id| tree.total_allocated(id))
        .expect("a folder")
}

fn area(r: Rect) -> f64 {
    f64::from(r.w) * f64::from(r.h)
}

fn inside(a: Rect, b: Rect) -> bool {
    let slack = 0.01;
    a.x >= b.x - slack
        && a.y >= b.y - slack
        && a.x + a.w <= b.x + b.w + slack
        && a.y + a.h <= b.y + b.h + slack
}

fn overlap(a: Rect, b: Rect) -> bool {
    let slack = 0.01;
    let w = (a.x + a.w).min(b.x + b.w) - a.x.max(b.x);
    let h = (a.y + a.h).min(b.y + b.h) - a.y.max(b.y);
    w > slack && h > slack
}

/// Checks every cell against its parent, its siblings and its size. Cells that do not
/// overlap their siblings and stay inside their parents overlap no other cell either.
fn check(map: &Treemap, label: &str) {
    let items = map.items();
    let whole = f64::from(map.options().width) * f64::from(map.options().height);
    let scale = whole / items[0].size as f64;
    let mut siblings: Vec<Vec<Rect>> = vec![Vec::new(); items.len()];
    for item in items {
        let expected = item.size as f64 * scale;
        assert!(
            (area(item.rect) - expected).abs() <= 0.5 + expected * 1e-3,
            "{label}: {item:?} should have area {expected}"
        );
    }
    for item in &items[1..] {
        let parent = item.parent as usize;
        assert!(
            inside(item.rect, items[parent].rect),
            "{label}: {item:?} is outside {:?}",
            items[parent]
        );
        siblings[parent].push(item.rect);
    }
    for group in &siblings {
        for (index, &a) in group.iter().enumerate() {
            for &b in &group[index + 1..] {
                assert!(!overlap(a, b), "{label}: {a:?} overlaps {b:?}");
            }
        }
    }
    // The contents of a folder add up to the folder.
    let mut sums = vec![0u64; items.len()];
    for item in &items[1..] {
        sums[item.parent as usize] += item.size;
    }
    for (item, sum) in items.iter().zip(sums) {
        assert!(item.leaf || item.size == sum, "{label}: {item:?} has {sum}");
    }
}

#[test]
fn cells_are_proportional_and_do_not_overlap() {
    for seed in 0..12 {
        let tree = generate(seed, 3000);
        check(&build(&tree, options(tree.root())), &format!("seed {seed}"));
        let zoomed = build(&tree, options(largest_folder(&tree)));
        check(&zoomed, &format!("seed {seed}, zoomed"));
    }
}

#[test]
fn hit_tests_equal_a_linear_search() {
    for seed in 0..12 {
        let mut rng = Rng::new(seed);
        let tree = generate(seed, 5000);
        let map = build(&tree, options(tree.root()));
        let mut points = vec![
            (0.0, 0.0),
            (WIDTH as f32, HEIGHT as f32),
            (-1.0, 5.0),
            (f32::NAN, 5.0),
            (f32::INFINITY, 5.0),
        ];
        for _ in 0..3000 {
            let x = rng.below(u64::from(WIDTH) * 1000) as f32 / 1000.0;
            let y = rng.below(u64::from(HEIGHT) * 1000) as f32 / 1000.0;
            points.push((x, y));
        }
        // Corners are where neighbours meet.
        for item in map.items().iter().step_by(7) {
            points.push((item.rect.x, item.rect.y));
            points.push((item.rect.x + item.rect.w, item.rect.y + item.rect.h));
        }
        for (x, y) in points {
            assert_eq!(
                map.hit(x, y),
                hit_test(map.items(), x, y),
                "seed {seed} at {x}, {y}"
            );
        }
    }
}

#[test]
fn free_and_unexplained_space_get_their_share() {
    let mut tree = new_tree();
    let root = tree.root();
    let file = add(&mut tree, root, "a.bin", NodeKind::File, 50_000);
    let with_space = MapOptions {
        free: 30_000,
        unexplained: 20_000,
        ..options(root)
    };
    let map = build(&tree, with_space);
    check(&map, "tiles");
    let find = |tile: Tile| {
        let index = map.items().iter().position(|item| item.id == tile);
        index.expect("a tile")
    };
    let whole = f64::from(WIDTH) * f64::from(HEIGHT);
    let free = find(Tile::Free);
    assert!((area(map.items()[free].rect) / whole - 0.3).abs() < 1e-3);
    assert_eq!(map.node_of(free), None);
    let unexplained = find(Tile::Unexplained);
    assert!((area(map.items()[unexplained].rect) / whole - 0.2).abs() < 1e-3);
    assert_eq!(map.node_of(unexplained), None);
    assert_eq!(map.node_of(find(Tile::Node(file))), Some(file));

    let plain = build(&tree, options(root));
    assert_eq!(plain.items()[0].id, Tile::Node(root));
    assert_eq!(plain.items().len(), 2);
}

#[test]
fn the_space_of_a_folder_itself_is_shown() {
    let mut tree = new_tree();
    let root = tree.root();
    let folder = add(&mut tree, root, "folder", NodeKind::Dir, 4096);
    add(&mut tree, folder, "a.bin", NodeKind::File, 4096 * 3);
    let map = build(&tree, options(root));
    check(&map, "own share");
    let own = map
        .items()
        .iter()
        .position(|item| item.id == Tile::Own(folder))
        .expect("the folder's own share");
    assert_eq!(map.node_of(own), Some(folder));
}

#[test]
fn locates_nodes_or_their_nearest_visible_ancestor() {
    let mut tree = new_tree();
    let root = tree.root();
    let folder = add(&mut tree, root, "folder", NodeKind::Dir, 0);
    let large = add(&mut tree, folder, "large.bin", NodeKind::File, 1 << 40);
    let empty = add(&mut tree, folder, "empty.bin", NodeKind::File, 0);
    let deep = add(&mut tree, folder, "deep", NodeKind::Dir, 0);
    let small = add(&mut tree, deep, "small.bin", NodeKind::File, 1);
    let other = add(&mut tree, root, "other.bin", NodeKind::File, 1 << 40);
    let map = build(&tree, options(root));
    let rect_of = |node: NodeId| {
        let shown = |item: &&Item<Tile>| item.id == Tile::Node(node);
        map.items().iter().find(shown).map(|item| item.rect)
    };
    assert_eq!(map.locate(&tree, large), rect_of(large));
    assert!(rect_of(large).is_some());
    assert_eq!(map.locate(&tree, empty), rect_of(folder));
    // `deep` is far below one pixel, so it has a cell but no contents.
    assert_eq!(rect_of(small), None);
    assert_eq!(map.locate(&tree, small), rect_of(deep));
    assert_eq!(map.locate(&tree, NodeId(u32::MAX)), None);

    let zoomed = build(&tree, options(folder));
    assert_eq!(zoomed.locate(&tree, other), None);
    assert_eq!(zoomed.locate(&tree, root), None);
    assert_eq!(
        zoomed.locate(&tree, folder).map(area),
        Some(f64::from(WIDTH) * f64::from(HEIGHT))
    );
}

#[test]
fn zooms_one_folder_at_a_time() {
    let mut tree = new_tree();
    let root = tree.root();
    let outer = add(&mut tree, root, "outer", NodeKind::Dir, 0);
    let inner = add(&mut tree, outer, "inner", NodeKind::Dir, 0);
    let file = add(&mut tree, inner, "file", NodeKind::File, 1);
    assert_eq!(zoom_step(&tree, root, file), Some(outer));
    assert_eq!(zoom_step(&tree, outer, file), Some(inner));
    assert_eq!(zoom_step(&tree, inner, file), None);
    assert_eq!(zoom_step(&tree, root, root), None);
    assert_eq!(zoom_step(&tree, inner, outer), None);
}

#[test]
fn highlights_one_extension() {
    let mut tree = new_tree();
    let root = tree.root();
    let log = add(&mut tree, root, "a.LOG", NodeKind::File, 1 << 20);
    let text = add(&mut tree, root, "b.txt", NodeKind::File, 1 << 20);
    let map = build(&tree, options(root));
    let overlay = map
        .highlight(&tree, "log", &|| false)
        .expect("not cancelled");
    let alpha_at_center = |node: NodeId| {
        let r = map.locate(&tree, node).expect("a cell");
        let (x, y) = ((r.x + r.w / 2.0) as usize, (r.y + r.h / 2.0) as usize);
        overlay[(y * WIDTH as usize + x) * 4 + 3]
    };
    assert_eq!(alpha_at_center(log), 0);
    assert!(alpha_at_center(text) > 100);
    // Premultiplied: no colour exceeds the opacity.
    for pixel in overlay.as_chunks::<4>().0 {
        assert!(pixel[..3].iter().all(|&c| c <= pixel[3]), "{pixel:?}");
    }
}

#[test]
fn pictures_are_opaque_and_shaded() {
    let tree = generate(5, 2000);
    let space = MapOptions {
        free: tree.total_allocated(tree.root()) / 4,
        unexplained: tree.total_allocated(tree.root()) / 4,
        ..options(tree.root())
    };
    let map = build(&tree, space);
    let picture = map.render(&tree, &|| false).expect("not cancelled");
    assert_eq!(picture.len(), (WIDTH * HEIGHT * 4) as usize);
    let pixels = picture.as_chunks::<4>().0;
    assert!(pixels.iter().all(|pixel| pixel[3] == 255));
    // The cells cover everything. An edge exactly between two pixels may leave a line where
    // the light theme's background shows.
    let bare = pixels.iter().filter(|p| **p == [243, 243, 243, 255]);
    assert!(bare.count() < pixels.len() / 100);
}

#[test]
fn extreme_sizes_and_shapes() {
    let mut tree = new_tree();
    let root = tree.root();
    for size in [u64::MAX / 4, u64::MAX / 4, 1, 1, 0] {
        add(&mut tree, root, "f", NodeKind::File, size);
    }
    for (width, height) in [(800, 600), (1, 1), (1, 5000), (5000, 1), (3, 2)] {
        let map = build(
            &tree,
            MapOptions {
                width,
                height,
                ..options(root)
            },
        );
        check(&map, &format!("{width} x {height}"));
        let picture = map.render(&tree, &|| false).expect("a picture");
        assert_eq!(picture.len(), (width * height * 4) as usize);
    }

    let empty = build(&new_tree(), options(NodeId(0)));
    assert!(empty.items().is_empty());
    assert_eq!(empty.hit(1.0, 1.0), None);
    assert!(empty.render(&new_tree(), &|| false).is_some());
    let huge = MapOptions {
        width: u32::MAX,
        height: u32::MAX,
        ..options(root)
    };
    assert!(build(&tree, huge).render(&tree, &|| false).is_none());
}

#[test]
fn every_step_can_be_cancelled() {
    let tree = generate(1, 2000);
    let map = build(&tree, options(tree.root()));
    assert!(Treemap::build(&tree, options(tree.root()), &|| true).is_none());
    assert!(map.render(&tree, &|| true).is_none());
    assert!(map.highlight(&tree, "rs", &|| true).is_none());
}
