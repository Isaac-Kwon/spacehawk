use super::*;
use crate::names::wide;
use crate::{NewNode, synth};

const GIB: u64 = 1 << 30;

/// Adds the entry at `path` with its missing folders. A trailing `\` makes it a folder.
fn put(tree: &mut Tree, path: &str, size: u64) -> NodeId {
    put_with(tree, path, size, NodeFlags::default())
}

fn put_with(tree: &mut Tree, path: &str, size: u64, flags: NodeFlags) -> NodeId {
    let mut current = tree.root();
    let mut names = path.split_terminator('\\').peekable();
    while let Some(name) = names.next() {
        let is_last = names.peek().is_none();
        let known = tree
            .children(current)
            .into_iter()
            .find(|&child| tree.name_lossy(child) == name);
        if let Some(known) = known {
            current = known;
            continue;
        }
        let kind = if is_last && !path.ends_with('\\') {
            NodeKind::File
        } else {
            NodeKind::Dir
        };
        let node = NewNode {
            name: &wide(name),
            kind,
            flags: if is_last { flags } else { NodeFlags::default() },
            logical: if is_last { size } else { 0 },
            allocated: if is_last { size } else { 0 },
            modified: 0,
            created: 0,
            attributes: 0,
        };
        current = tree.add_child(current, &node).expect("add");
    }
    current
}

fn group(tree: &Tree, kind: HintKind) -> Option<HintGroup> {
    let mut groups = find_hints(tree);
    groups.retain(|group| group.kind == kind);
    assert!(groups.len() <= 1);
    groups.pop()
}

/// The kinds found in a drive that holds nothing but `paths`.
fn kinds(paths: &[&str]) -> Vec<HintKind> {
    let mut tree = Tree::new(&wide("C:\\"));
    for path in paths {
        put(&mut tree, path, 1);
    }
    find_hints(&tree).iter().map(|group| group.kind).collect()
}

#[test]
fn recognizes_places_ignoring_case() {
    for path in [
        r"Users\me\AppData\Local\npm-cache\_cacache\x",
        r"Users\me\AppData\Local\Yarn\Cache\x",
        r"Users\me\AppData\Local\pnpm\store\v3\x",
        r"Users\me\AppData\Local\pip\Cache\x",
        r"USERS\ME\.CARGO\REGISTRY\x",
        r"Users\me\.nuget\packages\x",
        r"Users\me\.gradle\caches\x",
        r"Users\me\.m2\repository\x",
        r"Users\me\go\pkg\mod\x",
        r"Users\me\miniconda3\pkgs\x",
    ] {
        assert_eq!(kinds(&[path]), [HintKind::PackageCache], "{path}");
    }
    for path in [
        r"Windows\Installer\$PatchCache$\Managed\x",
        r"windows\softwaredistribution\DOWNLOAD\x",
        r"ProgramData\Package Cache\x",
        r"Windows\Temp\x",
        r"Users\me\AppData\Local\Temp\x",
        r"Users\me\Downloads\Setup.EXE",
        r"Users\me\Downloads\tool.msi",
    ] {
        assert_eq!(kinds(&[path]), [HintKind::InstallerLeftover], "{path}");
    }
    assert_eq!(kinds(&[r"$RECYCLE.BIN\S-1-5\$R1"]), [HintKind::RecycleBin]);
}

#[test]
fn leaves_similar_names_alone() {
    for path in [
        r"Temp\x",
        r"data\Installer\$PatchCache$\x",
        r"Windows\Installer\product.msi",
        r"work\registry\x",
        r"work\cache\x",
        r"work\packages\x",
        r"Users\me\Downloads\movie.mp4",
        r"Users\me\Downloads\project\app.exe",
        r"Downloads\app.exe",
        r"work\node_modules.txt",
        r"work\my_node_modules\x",
        r"work\disk.vhdx",
    ] {
        assert_eq!(kinds(&[path]), [], "{path}");
    }
    // A file and a link with the right names.
    let mut tree = Tree::new(&wide("C:\\"));
    put(&mut tree, r"a\node_modules", 1);
    put_with(&mut tree, r"b\node_modules\", 0, NodeFlags::LINK);
    assert!(find_hints(&tree).is_empty());
}

#[test]
fn recognizes_system_browser_shader_and_phone_data() {
    use HintKind::{BrowserCache, Hibernation, MemoryDump, OldWindows, PhoneBackup, ShaderCache};
    for (kind, path) in [
        (OldWindows, r"WINDOWS.OLD\Windows\System32\x"),
        (MemoryDump, r"Windows\MEMORY.DMP"),
        (MemoryDump, r"Windows\Minidump\122524-1.dmp"),
        (MemoryDump, r"Windows\LiveKernelReports\WATCHDOG\x.dmp"),
        (MemoryDump, r"Users\me\AppData\Local\CrashDumps\a.exe.1.dmp"),
        (
            BrowserCache,
            r"Users\me\AppData\Local\Google\Chrome\User Data\Default\Cache\x",
        ),
        (
            BrowserCache,
            r"Users\me\AppData\Local\Google\Chrome\User Data\Profile 2\Code Cache\x",
        ),
        (
            BrowserCache,
            r"Users\me\AppData\Local\Microsoft\Edge\User Data\Default\GPUCache\x",
        ),
        (
            BrowserCache,
            r"Users\me\AppData\Local\BraveSoftware\Brave-Browser\User Data\Default\Cache\x",
        ),
        (
            BrowserCache,
            r"Users\me\AppData\Local\Mozilla\Firefox\Profiles\ab.default-release\cache2\x",
        ),
        (ShaderCache, r"Users\me\AppData\Local\NVIDIA\DXCache\x"),
        (ShaderCache, r"Users\me\AppData\Local\NVIDIA\GLCache\x"),
        (
            ShaderCache,
            r"Users\me\AppData\LocalLow\NVIDIA\PerDriverVersion\DXCache\x",
        ),
        (ShaderCache, r"Users\me\AppData\Local\AMD\DxCache\x"),
        (ShaderCache, r"Users\me\AppData\Local\D3DSCache\x"),
        (
            ShaderCache,
            r"Games\SteamLibrary\steamapps\shadercache\730\x",
        ),
        (
            PhoneBackup,
            r"Users\me\AppData\Roaming\Apple Computer\MobileSync\Backup\0\x",
        ),
        (PhoneBackup, r"Users\me\Apple\MobileSync\Backup\0\x"),
        (Hibernation, r"hiberfil.sys"),
    ] {
        assert_eq!(kinds(&[path]), [kind], "{path}");
    }
}

#[test]
fn leaves_look_alikes_and_profile_data_alone() {
    for path in [
        r"backup\Windows.old\x",
        r"Windows.old",
        r"Windows.older\x",
        r"backup\hiberfil.sys",
        r"hiberfil.sys\x",
        r"pagefile.sys",
        r"MEMORY.DMP",
        r"work\Windows\MEMORY.DMP",
        r"work\Windows\Minidump\x",
        r"Windows\other.dmp",
        r"work\CrashDumps\x",
        r"Users\me\AppData\Local\Google\Chrome\User Data\Default\History",
        r"Users\me\AppData\Local\Google\Chrome\User Data\Default\Login Data",
        r"Users\me\AppData\Local\Google\Chrome\User Data\Default\IndexedDB\x",
        r"Users\me\AppData\Local\Google\Chrome\User Data\Default\Extensions\a\Cache\x",
        r"Users\me\AppData\Local\Google\Chrome\Cache\x",
        r"Users\me\AppData\Local\Other\User Data\Default\Cache\x",
        r"Users\me\AppData\Local\Mozilla\Firefox\Profiles\ab.default\settings\x",
        r"Users\me\AppData\Roaming\Mozilla\Firefox\Profiles\ab.default\places.sqlite",
        r"work\cache2\x",
        r"work\DXCache\x",
        r"Users\me\AppData\Local\NVIDIA\other\x",
        r"work\shadercache\x",
        r"SteamLibrary\steamapps\common\x",
        r"work\MobileSync\Backup\x",
        r"Users\me\AppData\Roaming\Apple Computer\MobileSync\x",
        r"Users\me\Backup\x",
    ] {
        assert_eq!(kinds(&[path]), [], "{path}");
    }
    let mut tree = Tree::new(&wide("C:\\"));
    put_with(&mut tree, r"Windows.old\", 0, NodeFlags::LINK);
    put_with(&mut tree, "hiberfil.sys", 1, NodeFlags::LINK);
    assert!(find_hints(&tree).is_empty());
}

#[test]
fn drives_are_recognized_however_the_root_is_written() {
    for root in ["D:", r"d:\", r"\\?\D:\"] {
        let mut tree = Tree::new(&wide(root));
        put(&mut tree, "hiberfil.sys", 1);
        assert!(group(&tree, HintKind::Hibernation).is_some(), "{root}");
    }
    assert_eq!(find_hints(&Tree::new(&wide(r"C:\Windows.old"))).len(), 1);
    // A folder or a share is not a drive.
    for root in [r"C:\copy", r"\\server\c"] {
        let mut tree = Tree::new(&wide(root));
        put(&mut tree, "hiberfil.sys", 1);
        put(&mut tree, r"Windows.old\x", 1);
        assert!(find_hints(&tree).is_empty(), "{root}");
    }
}

#[test]
fn a_previous_windows_counts_everything_inside_once() {
    let mut tree = Tree::new(&wide("C:\\"));
    let old = put(&mut tree, r"Windows.old\", 0);
    put(&mut tree, r"Windows.old\Windows\Temp\x", 1);
    put(&mut tree, r"Windows.old\Windows\MEMORY.DMP", 2);
    put(&mut tree, r"Windows.old\hiberfil.sys", 4);
    put(
        &mut tree,
        r"Windows.old\Users\me\AppData\Local\CrashDumps\x",
        8,
    );
    let disk = put(&mut tree, r"Windows.old\Users\me\ext4.vhdx", 16);
    let dump = put(&mut tree, r"Windows\MEMORY.DMP", 32);
    let small = put(&mut tree, r"Windows\Minidump\", 0);
    put(&mut tree, r"Windows\Minidump\MEMORY.DMP", 7);

    let groups = find_hints(&tree);
    let found: Vec<_> = groups
        .iter()
        .map(|group| (group.kind, group.nodes.as_slice(), group.allocated))
        .collect();
    assert_eq!(
        found,
        [
            (HintKind::MemoryDump, [dump, small].as_slice(), 39),
            (HintKind::VirtualDisk, [disk].as_slice(), 16),
            (HintKind::OldWindows, [old].as_slice(), 15),
        ]
    );
    let sum: u64 = groups.iter().map(|group| group.allocated).sum();
    assert_eq!(sum, tree.total_allocated(tree.root()));
}

#[test]
fn finds_virtual_disks() {
    let mut tree = Tree::new(&wide("C:\\"));
    let ubuntu = r"Users\me\AppData\Local\Packages\Ubuntu_79\LocalState\EXT4.VHDX";
    let wsl = put(&mut tree, ubuntu, 50);
    let docker = r"Users\me\AppData\Local\Docker\wsl\disk\docker_data.vhdx";
    let docker = put(&mut tree, docker, 70);
    let local = r"ProgramData\Microsoft\Windows\Hyper-V\Virtual Hard Disks\a.avhdx";
    let hyper_v = put(&mut tree, local, 60);
    let large = put(&mut tree, r"vm\big.vhd", GIB);
    put(&mut tree, r"vm\small.vhd", GIB - 1);
    put(&mut tree, r"vm\big.iso", 5 * GIB);
    assert_eq!(
        find_hints(&tree),
        [HintGroup {
            kind: HintKind::VirtualDisk,
            nodes: vec![large, docker, hyper_v, wsl],
            allocated: GIB + 180,
        }]
    );
}

#[test]
fn nested_matches_count_once() {
    let mut tree = Tree::new(&wide("C:\\"));
    put(&mut tree, r"web\node_modules\a\node_modules\b\x.js", 10);
    put(&mut tree, r"web\node_modules\y.js", 5);
    let outermost = put(&mut tree, r"web\node_modules\", 0);
    let temp = put(&mut tree, r"Users\me\AppData\Local\Temp\", 0);
    put(
        &mut tree,
        r"Users\me\AppData\Local\Temp\t\node_modules\z",
        7,
    );
    let swap = r"Users\me\AppData\Local\Temp\0a\swap.vhdx";
    let swap = put(&mut tree, swap, 100);
    let bin = put(&mut tree, r"$Recycle.Bin\", 0);
    put(&mut tree, r"$Recycle.Bin\S-1\$R\ext4.vhdx", 1000);
    put(&mut tree, r"$Recycle.Bin\S-1\$R\node_modules\x", 1);

    let expected = |kind, node, allocated| HintGroup {
        kind,
        nodes: vec![node],
        allocated,
    };
    let groups = find_hints(&tree);
    assert_eq!(
        groups,
        [
            expected(HintKind::RecycleBin, bin, 1001),
            expected(HintKind::VirtualDisk, swap, 100),
            expected(HintKind::NodeModules, outermost, 15),
            expected(HintKind::InstallerLeftover, temp, 7),
        ]
    );
    let sum: u64 = groups.iter().map(|group| group.allocated).sum();
    assert_eq!(sum, tree.total_allocated(tree.root()));
}

#[test]
fn rust_targets_need_evidence() {
    let rust = [HintKind::RustTarget];
    assert_eq!(kinds(&[r"a\target\CACHEDIR.TAG"]), rust);
    assert_eq!(kinds(&[r"a\target\.rustc_info.json"]), rust);
    assert_eq!(kinds(&[r"a\target\debug\x", r"a\Cargo.toml"]), rust);
    assert_eq!(kinds(&[r"a\target\release\x", r"a\Cargo.toml"]), rust);
    assert_eq!(kinds(&[r"a\target\debug\x"]), []);
    assert_eq!(kinds(&[r"a\target\classes\x", r"a\Cargo.toml"]), []);
    assert_eq!(kinds(&[r"a\target\classes\x", r"a\pom.xml"]), []);
}

#[test]
fn the_path_of_the_root_counts() {
    let mut tree = Tree::new(&wide(r"C:\Users\me\AppData\Local"));
    let temp = put(&mut tree, r"Temp\", 3);
    let group = group(&tree, HintKind::InstallerLeftover).expect("found");
    assert_eq!(group.nodes, [temp]);

    let tree = Tree::new(&wide(r"D:\web\node_modules"));
    assert_eq!(find_hints(&tree).len(), 1);

    // Several drives below one artificial root.
    let mut tree = Tree::new(&wide("Computer"));
    let drive = NewNode {
        name: &wide("C:\\"),
        kind: NodeKind::Dir,
        flags: NodeFlags::default(),
        logical: 0,
        allocated: 0,
        modified: 0,
        created: 0,
        attributes: 0,
    };
    let root = tree.root();
    let drive = tree.add_child(root, &drive).expect("add");
    for name in ["Windows", "Temp"] {
        let parent = NodeId(u32::try_from(tree.len() - 1).expect("small"));
        let node = NewNode {
            name: &wide(name),
            kind: NodeKind::Dir,
            flags: NodeFlags::default(),
            logical: 0,
            allocated: 0,
            modified: 0,
            created: 0,
            attributes: 0,
        };
        tree.add_child(parent, &node).expect("add");
    }
    assert_eq!(tree.dir_count(drive), 2);
    assert_eq!(find_hints(&tree).len(), 1);
}

#[test]
fn every_kind_is_explained() {
    for kind in HintKind::ALL {
        assert!(!kind.to_string().is_empty());
        assert!(kind.explanation().len() > 40, "{kind}");
    }
    let disks = HintKind::VirtualDisk.explanation();
    assert!(disks.contains("Do not delete the file") && disks.contains("compact"));
    let phone = HintKind::PhoneBackup.explanation();
    assert!(phone.contains("only backup"));
    let hibernation = HintKind::Hibernation.explanation();
    assert!(hibernation.contains("powercfg /h off") && hibernation.contains("fast startup"));
}

#[test]
fn groups_of_generated_trees_do_not_overlap() {
    for seed in 1..5 {
        println!("seed: {seed}");
        let tree = synth::generate(seed, 50_000);
        let sum: u64 = find_hints(&tree).iter().map(|group| group.allocated).sum();
        assert!(sum <= tree.total_allocated(tree.root()));
    }
}
