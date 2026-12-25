#![forbid(unsafe_code)]

use hawk_treemap::{
    Item, LayoutOptions, Rect, TreeSource, extension_color, hit_test, layout, render_bgra,
};

/// Small seeded generator (splitmix64).
struct Rng(u64);

impl Rng {
    fn below(&mut self, bound: u64) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        (z ^ (z >> 31)) % bound
    }
}

#[derive(Default)]
struct Tree {
    children: Vec<Vec<usize>>,
    size: Vec<u64>,
    dir: Vec<bool>,
}

impl Tree {
    fn new() -> Tree {
        let mut tree = Tree::default();
        tree.push(0, true);
        tree
    }

    fn push(&mut self, size: u64, dir: bool) -> usize {
        self.children.push(Vec::new());
        self.size.push(size);
        self.dir.push(dir);
        self.size.len() - 1
    }

    fn add(&mut self, parent: usize, size: u64, dir: bool) -> usize {
        let id = self.push(size, dir);
        self.children[parent].push(id);
        id
    }

    /// Sets every directory to the sum of its children. Children have larger indices.
    fn total(&mut self) {
        for id in (0..self.size.len()).rev() {
            if self.dir[id] {
                self.size[id] = self.children[id].iter().map(|&c| self.size[c]).sum();
            }
        }
    }

    fn random(seed: u64, nodes: usize) -> Tree {
        let mut rng = Rng(seed);
        let mut tree = Tree::new();
        let mut dirs = vec![0];
        for _ in 0..nodes {
            let parent = dirs[rng.below(dirs.len() as u64) as usize];
            if rng.below(6) == 0 {
                dirs.push(tree.add(parent, 0, true));
            } else {
                let size = rng.below(1000) * rng.below(1000);
                tree.add(parent, size, false);
            }
        }
        tree.total();
        tree
    }
}

impl TreeSource for Tree {
    type Id = usize;

    fn children(&self, id: usize, out: &mut Vec<usize>) {
        out.extend_from_slice(&self.children[id]);
    }

    fn size(&self, id: usize) -> u64 {
        self.size[id]
    }

    fn is_leaf(&self, id: usize) -> bool {
        !self.dir[id]
    }
}

const BOUNDS: Rect = Rect {
    x: 10.0,
    y: 20.0,
    w: 800.0,
    h: 600.0,
};

fn options(min_side: f32) -> LayoutOptions {
    LayoutOptions {
        min_side,
        max_depth: u32::MAX,
        padding: 0.0,
    }
}

fn area(rect: Rect) -> f64 {
    f64::from(rect.w) * f64::from(rect.h)
}

fn assert_tiles(items: &[Item<usize>], bounds: Rect, seed: u64) {
    let slack = 0.01;
    let leaves: Vec<Rect> = items.iter().filter(|i| i.leaf).map(|i| i.rect).collect();
    for (n, a) in leaves.iter().enumerate() {
        assert!(
            [a.x, a.y, a.w, a.h].iter().all(|v| v.is_finite()) && a.w >= 0.0 && a.h >= 0.0,
            "seed {seed}: bad rect {a:?}"
        );
        assert!(
            a.x >= bounds.x - slack
                && a.y >= bounds.y - slack
                && a.x + a.w <= bounds.x + bounds.w + slack
                && a.y + a.h <= bounds.y + bounds.h + slack,
            "seed {seed}: {a:?} outside {bounds:?}"
        );
        for b in &leaves[n + 1..] {
            let w = (a.x + a.w).min(b.x + b.w) - a.x.max(b.x);
            let h = (a.y + a.h).min(b.y + b.h) - a.y.max(b.y);
            assert!(
                w <= slack || h <= slack,
                "seed {seed}: {a:?} overlaps {b:?}"
            );
        }
    }
    let covered: f64 = leaves.iter().map(|&r| area(r)).sum();
    assert!(
        (covered - area(bounds)).abs() <= area(bounds) * 1e-4,
        "seed {seed}: covered {covered} of {}",
        area(bounds)
    );
}

#[test]
fn leaves_tile_the_bounds_in_proportion_to_size() {
    for seed in 0..40 {
        let tree = Tree::random(seed, 300);
        if tree.size[0] == 0 {
            continue;
        }
        let items = layout(&tree, 0, BOUNDS, &options(0.0));
        assert_tiles(&items, BOUNDS, seed);
        let scale = area(BOUNDS) / tree.size[0] as f64;
        for item in &items {
            let expected = tree.size[item.id] as f64 * scale;
            assert!(
                (area(item.rect) - expected).abs() <= 0.2 + expected * 1e-4,
                "seed {seed}: node {} has area {} instead of {expected}",
                item.id,
                area(item.rect)
            );
        }
        let files = (0..tree.size.len())
            .filter(|&i| !tree.dir[i] && tree.size[i] > 0)
            .count();
        let shown = items.iter().filter(|i| !tree.dir[i.id]).count();
        assert_eq!(shown, files, "seed {seed}");
    }
}

#[test]
fn merged_cells_account_for_the_merged_sizes() {
    for seed in 0..40 {
        let mut rng = Rng(seed);
        let mut tree = Tree::new();
        for _ in 0..5 {
            tree.add(0, 100_000 + rng.below(100_000), false);
        }
        let mut small = Vec::new();
        for _ in 0..2 + rng.below(200) {
            let size = 1 + rng.below(3);
            small.push(size);
            tree.add(0, size, false);
        }
        tree.total();
        let items = layout(&tree, 0, BOUNDS, &options(8.0));
        assert_tiles(&items, BOUNDS, seed);
        let merged: Vec<_> = items.iter().filter(|i| i.merged > 0).collect();
        assert_eq!(merged.len(), 1, "seed {seed}");
        assert_eq!(merged[0].merged as usize, small.len(), "seed {seed}");
        assert!(merged[0].leaf, "seed {seed}");
        assert_eq!(items.len(), 1 + 5 + 1, "seed {seed}");
        let sum: u64 = small.iter().sum();
        let expected = sum as f64 * area(BOUNDS) / tree.size[0] as f64;
        assert!(
            (area(merged[0].rect) - expected).abs() <= 0.2 + expected * 1e-3,
            "seed {seed}: {} instead of {expected}",
            area(merged[0].rect)
        );
    }
}

#[test]
fn layout_is_deterministic_and_sorted_by_size() {
    let tree = Tree::random(7, 2000);
    let first = layout(&tree, 0, BOUNDS, &options(2.0));
    assert_eq!(first, layout(&tree, 0, BOUNDS, &options(2.0)));
    assert!(first.windows(2).all(|p| p[0].depth <= p[1].depth));
}

#[test]
fn follows_the_example_of_the_paper() {
    let mut tree = Tree::new();
    for size in [2, 6, 4, 1, 6, 3, 2] {
        tree.add(0, size, false);
    }
    tree.total();
    let bounds = Rect {
        x: 0.0,
        y: 0.0,
        w: 6.0,
        h: 4.0,
    };
    let items = layout(&tree, 0, bounds, &options(0.0));
    let sizes: Vec<u64> = items.iter().skip(1).map(|i| tree.size[i.id]).collect();
    assert_eq!(sizes, [6, 6, 4, 3, 2, 2, 1]);
    let close = |r: Rect, x: f32, y: f32, w: f32, h: f32| {
        [r.x - x, r.y - y, r.w - w, r.h - h]
            .iter()
            .all(|d| d.abs() < 1e-4)
    };
    assert!(close(items[1].rect, 0.0, 0.0, 3.0, 2.0));
    assert!(close(items[2].rect, 0.0, 2.0, 3.0, 2.0));
    assert!(close(items[3].rect, 3.0, 0.0, 12.0 / 7.0, 7.0 / 3.0));
}

#[test]
fn padding_and_depth_limit_and_hit_test() {
    let mut tree = Tree::new();
    let dir = tree.add(0, 0, true);
    let file = tree.add(dir, 10, false);
    tree.total();
    let padded = LayoutOptions {
        padding: 5.0,
        ..options(1.0)
    };
    let items = layout(&tree, 0, BOUNDS, &padded);
    assert_eq!(items.len(), 3);
    assert_eq!(items[2].id, file);
    assert_eq!(items[2].rect.x, BOUNDS.x + 10.0);
    assert_eq!(items[2].rect.w, BOUNDS.w - 20.0);
    assert_eq!(hit_test(&items, 400.0, 300.0), Some(2));
    assert_eq!(hit_test(&items, BOUNDS.x + 7.0, 300.0), Some(1));
    assert_eq!(hit_test(&items, BOUNDS.x, BOUNDS.y), Some(0));
    assert_eq!(hit_test(&items, 0.0, 0.0), None);
    assert_eq!(hit_test(&items, f32::NAN, 0.0), None);

    let shallow = LayoutOptions {
        max_depth: 1,
        ..options(1.0)
    };
    let items = layout(&tree, 0, BOUNDS, &shallow);
    assert_eq!(items.len(), 2);
    assert!(items[1].leaf);
}

#[test]
fn a_million_leaves_finish() {
    let mut rng = Rng(1);
    let mut tree = Tree::new();
    for _ in 0..1000 {
        let dir = tree.add(0, 0, true);
        for _ in 0..1000 {
            tree.add(dir, 1 + rng.below(10_000), false);
        }
    }
    tree.total();
    let bounds = Rect {
        x: 0.0,
        y: 0.0,
        w: 3840.0,
        h: 2160.0,
    };
    let items = layout(&tree, 0, bounds, &options(4.0));
    // At most one file cell per 16 pixels, plus the root, the directories and one merged
    // cell per directory.
    assert!(!items.is_empty() && items.len() <= 3840 * 2160 / 16 + 2001);
}

#[test]
fn a_deep_chain_does_not_overflow_the_stack() {
    let mut tree = Tree::new();
    let mut parent = 0;
    for _ in 0..100_000 {
        parent = tree.add(parent, 0, true);
    }
    tree.add(parent, 1, false);
    // `total` walks from the last node to the first, so it needs no recursion either.
    tree.total();
    let items = layout(&tree, 0, BOUNDS, &options(1.0));
    // Depth is a `u16`.
    assert_eq!(items.len(), usize::from(u16::MAX) + 1);
    assert_eq!(items.iter().filter(|i| i.leaf).count(), 1);
}

#[test]
fn degenerate_inputs() {
    let mut tree = Tree::new();
    tree.add(0, 0, false);
    tree.add(0, 0, false);
    tree.total();
    assert!(layout(&tree, 0, BOUNDS, &options(1.0)).is_empty());

    let tree = Tree::random(3, 100);
    for bounds in [
        Rect::default(),
        Rect { w: -1.0, ..BOUNDS },
        Rect {
            h: f32::NAN,
            ..BOUNDS
        },
        Rect {
            w: f32::INFINITY,
            ..BOUNDS
        },
    ] {
        assert!(layout(&tree, 0, bounds, &options(1.0)).is_empty());
    }

    let odd = LayoutOptions {
        min_side: f32::NAN,
        max_depth: u32::MAX,
        padding: f32::NAN,
    };
    assert_tiles(&layout(&tree, 0, BOUNDS, &odd), BOUNDS, 3);

    let mut huge = Tree::new();
    huge.add(0, u64::MAX, false);
    huge.add(0, u64::MAX, false);
    huge.add(0, 1, false);
    huge.size[0] = u64::MAX;
    assert_tiles(&layout(&huge, 0, BOUNDS, &options(0.0)), BOUNDS, 0);
}

#[test]
fn renders_bgra_with_borders() {
    let mut tree = Tree::new();
    tree.add(0, 1, false);
    tree.total();
    let bounds = Rect {
        x: 0.0,
        y: 0.0,
        w: 4.0,
        h: 4.0,
    };
    let items = layout(&tree, 0, bounds, &options(1.0));
    let pixels = render_bgra(&items, 5, 4, |_| [100, 150, 200]);
    assert_eq!(pixels.len(), 5 * 4 * 4);
    assert_eq!(pixels[0..4], [120, 90, 60, 255]);
    assert_eq!(pixels[(5 + 1) * 4..(5 + 2) * 4], [200, 150, 100, 255]);
    assert_eq!(pixels[4 * 4..5 * 4], [32, 32, 32, 255]);
    assert!(pixels.as_chunks::<4>().0.iter().all(|p| p[3] == 255));

    assert!(render_bgra(&items, 0, 4, |_| [0; 3]).is_empty());
    assert!(render_bgra(&items, 10_000, 10_000, |_| [0; 3]).is_empty());
    assert!(render_bgra(&items, u32::MAX, u32::MAX, |_| [0; 3]).is_empty());
}

#[test]
fn extension_colors_are_stable_and_spread() {
    assert_eq!(extension_color("JPG"), extension_color("jpg"));
    let names = [
        "", "jpg", "png", "mp4", "mkv", "exe", "dll", "zip", "iso", "txt", "rs", "pdf",
    ];
    let mut colors: Vec<[u8; 3]> = names.iter().map(|n| extension_color(n)).collect();
    colors.sort_unstable();
    colors.dedup();
    assert_eq!(colors.len(), names.len());
}
