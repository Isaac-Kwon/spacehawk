//! The repository rules of KICKOFF section 4.
//!
//! The tree is first read into memory ([`load`]) and then judged ([`check`]), so that every
//! rule can be tested without touching the disk.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs;
use std::path::Path;

use crate::lexer::{self, Kind, Token};
use crate::toml::{self, Table, Value};

const ALLOWED_CRATES: [&str; 4] = [
    "windows",
    "windows-reactor",
    "windows-canvas",
    "windows-text",
];
const REGISTRY: &str = "registry+https://github.com/rust-lang/crates.io-index";
const DOC_PATH: &str = "docs/dependencies.md";
const FOREIGN_EXTENSIONS: [&str; 32] = [
    "c", "h", "cc", "cpp", "cxx", "hpp", "hxx", "asm", "s", "m", "mm", "cs", "fs", "vb", "java",
    "kt", "go", "py", "js", "ts", "dll", "lib", "a", "obj", "o", "so", "dylib", "exe", "bat",
    "cmd", "vbs", "wsf",
];
/// Script types that are allowed only for the CI harness.
const SCRIPT_EXTENSIONS: [&str; 4] = ["ps1", "psm1", "psd1", "sh"];
const DEPENDENCY_TABLES: [&str; 5] = [
    "dependencies",
    "dev-dependencies",
    "build-dependencies",
    "dev_dependencies",
    "build_dependencies",
];
/// Nesting limit of `use` trees, so that recursion stays bounded.
const MAX_USE_DEPTH: usize = 32;

/// One broken rule.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Violation {
    pub path: String,
    pub line: usize,
    pub rule: &'static str,
    pub message: String,
}

impl fmt::Display for Violation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Violation {
            path,
            line,
            rule,
            message,
        } = self;
        write!(f, "{path}:{line}: {rule}: {message}")
    }
}

/// Every file of the repository, keyed by its path relative to the root (forward slashes).
/// The text is kept only for files that a rule reads.
#[derive(Debug, Default)]
pub struct Repo {
    pub files: BTreeMap<String, Option<String>>,
}

/// The outcome of a run.
#[derive(Debug)]
pub struct Report {
    pub violations: Vec<Violation>,
    pub rust_files: usize,
    pub manifests: usize,
}

#[derive(Default)]
struct Findings(Vec<Violation>);

impl Findings {
    fn add(&mut self, path: &str, line: usize, rule: &'static str, message: impl Into<String>) {
        self.0.push(Violation {
            path: path.to_string(),
            line,
            rule,
            message: message.into(),
        });
    }
}

fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

fn extension(path: &str) -> Option<String> {
    file_name(path)
        .rsplit_once('.')
        .map(|(_, ext)| ext.to_ascii_lowercase())
}

fn is_rust(path: &str) -> bool {
    extension(path).as_deref() == Some("rs")
}

/// Joins two repository paths, resolving `.` and `..`. `None` if the result leaves the root.
fn join(dir: &str, relative: &str) -> Option<String> {
    let mut parts: Vec<&str> = Vec::new();
    for part in dir.split('/').chain(relative.split(['/', '\\'])) {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            other => parts.push(other),
        }
    }
    Some(parts.join("/"))
}

// ---------------------------------------------------------------------------------------
// Rules about Rust sources
// ---------------------------------------------------------------------------------------

fn punct_at(tokens: &[Token], index: usize, c: char) -> bool {
    tokens.get(index).is_some_and(|t| t.is_punct(c))
}

fn path_separator_at(tokens: &[Token], index: usize) -> bool {
    punct_at(tokens, index, ':') && punct_at(tokens, index + 1, ':')
}

/// Reads one `use` tree starting at `*index` and collects the lines on which it brings
/// `std::process::Command` into scope. `prefix` is the path leading to this tree.
fn use_tree(
    tokens: &[Token],
    index: &mut usize,
    prefix: &mut Vec<String>,
    depth: usize,
    hits: &mut Vec<usize>,
) {
    if depth > MAX_USE_DEPTH {
        return;
    }
    let base = prefix.len();
    if path_separator_at(tokens, *index) {
        *index += 2;
    }
    while let Some(token) = tokens.get(*index) {
        if token.is_punct('{') {
            *index += 1;
            while *index < tokens.len() && !punct_at(tokens, *index, '}') {
                let before = *index;
                use_tree(tokens, index, prefix, depth + 1, hits);
                if punct_at(tokens, *index, ',') {
                    *index += 1;
                }
                if *index == before {
                    break;
                }
            }
            *index += 1;
            break;
        }
        if token.is_punct('*') {
            // A glob of `std::process` imports `Command` too.
            if prefix.iter().eq(["std", "process"]) {
                hits.push(token.line);
            }
            *index += 1;
            break;
        }
        if !matches!(token.kind, Kind::Ident { .. }) {
            break;
        }
        prefix.push(token.text.clone());
        *index += 1;
        if path_separator_at(tokens, *index) {
            *index += 2;
            continue;
        }
        let renamed = tokens.get(*index).is_some_and(|t| t.is_keyword("as"));
        // Renaming the module itself would hide the later `Command` path.
        if prefix.iter().eq(["std", "process", "Command"])
            || (renamed
                && (prefix.iter().eq(["std", "process"])
                    || prefix.iter().eq(["std", "process", "self"])))
        {
            hits.push(token.line);
        }
        if renamed {
            *index += 2;
        }
        break;
    }
    prefix.truncate(base);
}

/// The token rules for one Rust file.
fn check_rust(path: &str, source: &str, found: &mut Findings) {
    let tokens = match lexer::lex(source) {
        Ok(tokens) => tokens,
        Err(error) => {
            found.add(path, error.line, "lex-error", error.message);
            return;
        }
    };
    let may_launch = path.starts_with("crates/hawk-platform/") || path.starts_with("xtask/");
    for (index, token) in tokens.iter().enumerate() {
        let next = tokens.get(index + 1);
        if token.is_name("unsafe") {
            found.add(path, token.line, "unsafe-token", "the keyword is banned");
        }
        if token.is_keyword("extern")
            && next.is_some_and(|t| t.kind == Kind::Str || t.is_punct('{') || t.is_keyword("fn"))
        {
            found.add(
                path,
                token.line,
                "extern-abi",
                "FFI declarations are banned",
            );
        }
        if token.is_name("include")
            && next.is_some_and(|t| t.is_punct('!'))
            && ['(', '[', '{']
                .iter()
                .any(|&c| punct_at(&tokens, index + 2, c))
        {
            found.add(path, token.line, "include-macro", "include! is banned");
        }
        if may_launch {
            continue;
        }
        let mut launches = Vec::new();
        if token.is_name("process")
            && path_separator_at(&tokens, index + 1)
            && let Some(command) = tokens.get(index + 3).filter(|t| t.is_name("Command"))
        {
            launches.push(command.line);
        }
        if token.is_keyword("use") {
            let mut cursor = index + 1;
            use_tree(&tokens, &mut cursor, &mut Vec::new(), 0, &mut launches);
        }
        for line in launches {
            found.add(
                path,
                line,
                "process-launch",
                "std::process::Command is allowed only in hawk-platform and xtask",
            );
        }
    }
}

/// True if the crate-level inner attributes include `#![forbid(unsafe_code)]`. Only the
/// leading attributes count: the same attribute inside a nested module covers less.
fn has_forbid_attribute(tokens: &[Token]) -> bool {
    let mut start = 0;
    while punct_at(tokens, start, '#')
        && punct_at(tokens, start + 1, '!')
        && punct_at(tokens, start + 2, '[')
    {
        let mut depth = 1usize;
        let mut end = start + 3;
        while depth > 0 {
            let Some(token) = tokens.get(end) else {
                return false;
            };
            if token.is_punct('[') {
                depth += 1;
            } else if token.is_punct(']') {
                depth -= 1;
            }
            end += 1;
        }
        let body = tokens.iter().take(end - 1).skip(start + 3);
        if body
            .map(|t| t.text.as_str())
            .eq(["forbid", "(", "unsafe_code", ")"])
        {
            return true;
        }
        start = end;
    }
    false
}

/// True for the paths, relative to a package, that Cargo discovers as crate roots.
fn is_default_crate_root(relative: &str) -> bool {
    let parts: Vec<&str> = relative.split('/').collect();
    match parts.as_slice() {
        ["build.rs"] | ["src", "lib.rs" | "main.rs"] => true,
        ["src", "bin", file] | ["examples" | "tests" | "benches", file] => is_rust(file),
        ["src", "bin", _, "main.rs"] | ["examples" | "tests" | "benches", _, "main.rs"] => true,
        _ => false,
    }
}

/// Crate roots that the manifest names explicitly, relative to the package.
fn named_crate_roots(manifest: &Table) -> Vec<&str> {
    let mut roots = Vec::new();
    for key in ["lib", "bin", "example", "test", "bench"] {
        match manifest.get(key) {
            Some(Value::Table(target)) => roots.extend(target.string("path")),
            Some(Value::TableArray(targets)) => {
                roots.extend(targets.iter().filter_map(|t| t.string("path")));
            }
            Some(Value::Array(targets)) => {
                roots.extend(targets.iter().filter_map(|item| match &item.value {
                    Value::Table(target) => target.string("path"),
                    _ => None,
                }));
            }
            _ => {}
        }
    }
    roots.extend(manifest.table("package").and_then(|p| p.string("build")));
    roots
}

fn check_crate_roots(
    repo: &Repo,
    dir: &str,
    manifest_path: &str,
    manifest: &Table,
    found: &mut Findings,
) {
    let prefix = if dir.is_empty() {
        String::new()
    } else {
        format!("{dir}/")
    };
    let mut roots: BTreeSet<String> = repo
        .files
        .keys()
        .filter(|path| {
            path.strip_prefix(&prefix)
                .is_some_and(is_default_crate_root)
        })
        .cloned()
        .collect();
    for named in named_crate_roots(manifest) {
        match join(dir, named) {
            Some(path) => {
                roots.insert(path);
            }
            None => found.add(
                manifest_path,
                0,
                "forbid-attr",
                format!("crate root '{named}' is outside the repository"),
            ),
        }
    }
    for root in roots {
        match repo.files.get(&root) {
            None => found.add(&root, 0, "forbid-attr", "named crate root does not exist"),
            Some(None) => found.add(&root, 0, "forbid-attr", "crate root is not a readable .rs"),
            // A lexing failure is already reported by `check_rust`.
            Some(Some(source)) => {
                if lexer::lex(source).is_ok_and(|tokens| !has_forbid_attribute(&tokens)) {
                    found.add(
                        &root,
                        0,
                        "forbid-attr",
                        "crate root lacks #![forbid(unsafe_code)]",
                    );
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------------------
// Rules about manifests
// ---------------------------------------------------------------------------------------

/// Parses a TOML file of the repository, reporting why it cannot be used.
fn read_toml(repo: &Repo, path: &str, rule: &'static str, found: &mut Findings) -> Option<Table> {
    let Some(Some(text)) = repo.files.get(path) else {
        found.add(path, 0, rule, "file is missing or unreadable");
        return None;
    };
    match toml::parse(text) {
        Ok(table) => Some(table),
        Err(error) => {
            found.add(path, error.line, "toml-parse", error.message);
            None
        }
    }
}

fn is_banned_feature(feature: &str) -> bool {
    // `crate/feature` in a [features] table enables the feature just as well.
    feature
        .split('/')
        .any(|part| part.starts_with("Win32") || part.starts_with("Wdk"))
}

/// Looks for banned feature names; `inside` is true below a `features` key.
fn check_features(path: &str, line: usize, value: &Value, inside: bool, found: &mut Findings) {
    match value {
        Value::String(text) if inside && is_banned_feature(text) => {
            found.add(
                path,
                line,
                "win32-feature",
                format!("feature '{text}' is banned"),
            );
        }
        Value::Array(items) => {
            for item in items {
                check_features(path, item.line, &item.value, inside, found);
            }
        }
        Value::Table(table) => check_table_features(path, table, inside, found),
        Value::TableArray(tables) => {
            for table in tables {
                check_table_features(path, table, inside, found);
            }
        }
        _ => {}
    }
}

fn check_table_features(path: &str, table: &Table, inside: bool, found: &mut Findings) {
    for (key, item) in &table.entries {
        let inside = inside || key == "features";
        check_features(path, item.line, &item.value, inside, found);
    }
}

/// Every dependency table of a member manifest, platform-specific ones included.
fn dependency_tables<'a>(path: &str, manifest: &'a Table, found: &mut Findings) -> Vec<&'a Table> {
    let mut scopes = vec![manifest];
    if let Some(targets) = manifest.table("target") {
        for (name, item) in &targets.entries {
            match &item.value {
                Value::Table(target) => scopes.push(target),
                _ => found.add(
                    path,
                    item.line,
                    "dep-allowlist",
                    format!("target '{name}' is not a table"),
                ),
            }
        }
    }
    let mut tables = Vec::new();
    for scope in scopes {
        for key in DEPENDENCY_TABLES {
            let Some(item) = scope.entries.get(key) else {
                continue;
            };
            match &item.value {
                Value::Table(table) => tables.push(table),
                _ => found.add(
                    path,
                    item.line,
                    "dep-allowlist",
                    format!("'{key}' is not a table"),
                ),
            }
        }
    }
    tables
}

/// The dependency rules that apply to a member manifest in directory `dir`.
fn check_member_dependencies(path: &str, dir: &str, manifest: &Table, found: &mut Findings) {
    for table in dependency_tables(path, manifest, found) {
        for (key, item) in &table.entries {
            let line = item.line;
            let spec = match &item.value {
                Value::Table(spec) => Some(spec),
                _ => None,
            };
            let name = spec.and_then(|s| s.string("package")).unwrap_or(key);
            let has = |k: &str| spec.is_some_and(|s| s.get(k).is_some());
            let inherited =
                spec.is_some_and(|s| matches!(s.get("workspace"), Some(Value::Boolean(true))));
            if name.starts_with("hawk-") {
                if !inherited && !has("path") {
                    let message = format!("'{name}' must be an internal path or workspace crate");
                    found.add(path, line, "dep-allowlist", message);
                }
                continue;
            }
            if !ALLOWED_CRATES.contains(&name) {
                let message = format!("'{name}' is not an allowed crate");
                found.add(path, line, "dep-allowlist", message);
                continue;
            }
            let home = if name == "windows" {
                "crates/hawk-platform"
            } else {
                "crates/hawk-gui"
            };
            if dir != home {
                let message = format!("'{name}' may be a dependency only of {home}");
                found.add(path, line, "dep-placement", message);
            }
            if !inherited || has("version") || has("git") || has("path") {
                let message = format!("'{name}' must be referred to with 'workspace = true' only");
                found.add(path, line, "dep-pin", message);
            }
        }
    }
}

/// The dependency rules of `[workspace.dependencies]`.
fn check_workspace_dependencies(path: &str, dependencies: &Table, found: &mut Findings) {
    let mut first_version: Option<&str> = None;
    for (key, item) in &dependencies.entries {
        let line = item.line;
        let (spec, mut version) = match &item.value {
            Value::Table(spec) => (Some(spec), spec.string("version")),
            Value::String(text) => (None, Some(text.as_str())),
            _ => (None, None),
        };
        let name = spec.and_then(|s| s.string("package")).unwrap_or(key);
        let has = |k: &str| spec.is_some_and(|s| s.get(k).is_some());
        if name.starts_with("hawk-") {
            if !has("path") {
                let message = format!("internal crate '{name}' needs a path");
                found.add(path, line, "dep-allowlist", message);
            }
            continue;
        }
        if !ALLOWED_CRATES.contains(&name) {
            let message = format!("'{name}' is not an allowed crate");
            found.add(path, line, "dep-allowlist", message);
            continue;
        }
        if has("git") || has("path") {
            let message = format!("'{name}' must come from crates.io");
            found.add(path, line, "dep-pin", message);
        }
        version = version.and_then(|v| v.strip_prefix('=')).map(str::trim);
        let Some(version) = version else {
            let message = format!("'{name}' must be pinned with '='");
            found.add(path, line, "dep-pin", message);
            continue;
        };
        let expected = *first_version.get_or_insert(version);
        if version != expected {
            let message = format!("'{name}' is at {version} but another crate is at {expected}");
            found.add(path, line, "dep-pin", message);
        }
    }
}

/// Checks the root manifest, every member and any stray manifest. Returns the package
/// names of the members, which `Cargo.lock` may list without a source.
fn check_manifests(repo: &Repo, found: &mut Findings) -> BTreeSet<String> {
    const ROOT: &str = "Cargo.toml";
    let mut packages = BTreeSet::new();
    let Some(root) = read_toml(repo, ROOT, "lints-table", found) else {
        return packages;
    };
    let workspace = root.table("workspace");
    let level = workspace
        .and_then(|w| w.table("lints"))
        .and_then(|l| l.table("rust"))
        .and_then(|r| r.string("unsafe_code"));
    if level != Some("forbid") {
        found.add(
            ROOT,
            0,
            "lints-table",
            "[workspace.lints.rust] must set unsafe_code = \"forbid\"",
        );
    }
    check_table_features(ROOT, &root, false, found);
    if let Some(dependencies) = workspace.and_then(|w| w.table("dependencies")) {
        check_workspace_dependencies(ROOT, dependencies, found);
    }

    let mut members = BTreeSet::new();
    if root.table("package").is_some() {
        members.insert(String::new());
    }
    match workspace.and_then(|w| w.get("members")) {
        Some(Value::Array(items)) => {
            for item in items {
                let dir = match &item.value {
                    Value::String(text) if !text.contains(['*', '?', '[']) => join("", text),
                    _ => None,
                };
                match dir {
                    Some(dir) => {
                        members.insert(dir);
                    }
                    None => found.add(
                        ROOT,
                        item.line,
                        "lints-inherit",
                        "members must be plain paths inside the repository",
                    ),
                }
            }
        }
        _ => found.add(ROOT, 0, "lints-inherit", "[workspace] members is missing"),
    }

    let mut listed = BTreeSet::from([ROOT.to_string()]);
    for dir in &members {
        let path = if dir.is_empty() {
            ROOT.to_string()
        } else {
            format!("{dir}/{ROOT}")
        };
        listed.insert(path.clone());
        let Some(manifest) = read_toml(repo, &path, "lints-inherit", found) else {
            continue;
        };
        let inherits = manifest
            .table("lints")
            .is_some_and(|l| matches!(l.get("workspace"), Some(Value::Boolean(true))));
        if !inherits {
            found.add(&path, 0, "lints-inherit", "needs [lints] workspace = true");
        }
        if let Some(name) = manifest.table("package").and_then(|p| p.string("name")) {
            packages.insert(name.to_string());
        }
        check_table_features(&path, &manifest, false, found);
        check_member_dependencies(&path, dir, &manifest, found);
        check_crate_roots(repo, dir, &path, &manifest, found);
    }

    for path in repo.files.keys() {
        if file_name(path) == ROOT && !listed.contains(path) {
            found.add(path, 0, "lints-inherit", "not a listed workspace member");
        }
    }
    packages
}

// ---------------------------------------------------------------------------------------
// Rules about Cargo.lock and the dependency document
// ---------------------------------------------------------------------------------------

/// Checks `Cargo.lock` and returns the external packages as (name, version) with their line,
/// or `None` if the file cannot be used.
fn check_lock(
    repo: &Repo,
    members: &BTreeSet<String>,
    found: &mut Findings,
) -> Option<BTreeMap<(String, String), usize>> {
    const LOCK: &str = "Cargo.lock";
    let lock = read_toml(repo, LOCK, "lock-source", found)?;
    let Some(Value::TableArray(packages)) = lock.get("package") else {
        found.add(LOCK, 0, "lock-source", "no [[package]] entries");
        return None;
    };
    let mut external = BTreeMap::new();
    for package in packages {
        let line = package.entries.get("name").map_or(0, |item| item.line);
        let (Some(name), Some(version)) = (package.string("name"), package.string("version"))
        else {
            found.add(LOCK, line, "lock-source", "package without name or version");
            continue;
        };
        if package.get("source").is_none() {
            if !members.contains(name) {
                let message = format!("'{name}' has no source and is not a workspace member");
                found.add(LOCK, line, "lock-source", message);
            }
            continue;
        }
        if package.string("source") != Some(REGISTRY) {
            let message = format!("'{name}' does not come from crates.io");
            found.add(LOCK, line, "lock-source", message);
        }
        if package.string("checksum").is_none_or(str::is_empty) {
            let message = format!("'{name}' has no checksum");
            found.add(LOCK, line, "lock-source", message);
        }
        external.insert((name.to_string(), version.to_string()), line);
    }
    Some(external)
}

/// Reads a table row whose first cell is one crate name in backticks and whose second cell
/// is a bare version number.
fn doc_row(line: &str) -> Option<(&str, &str)> {
    let mut cells = line.trim().strip_prefix('|')?.split('|').map(str::trim);
    let name = cells.next()?.strip_prefix('`')?.strip_suffix('`')?;
    let version = cells.next()?;
    let name_ok = !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    let version_ok = version.starts_with(|c: char| c.is_ascii_digit())
        && version.chars().all(|c| c.is_ascii_digit() || c == '.');
    (name_ok && version_ok).then_some((name, version))
}

fn check_dependency_document(
    repo: &Repo,
    external: &BTreeMap<(String, String), usize>,
    found: &mut Findings,
) {
    let Some(Some(text)) = repo.files.get(DOC_PATH) else {
        found.add(DOC_PATH, 0, "deps-doc", "file is missing or unreadable");
        return;
    };
    let mut documented = BTreeSet::new();
    for (index, line) in text.lines().enumerate() {
        let Some((name, version)) = doc_row(line) else {
            continue;
        };
        let key = (name.to_string(), version.to_string());
        if !external.contains_key(&key) {
            let message = format!("stale row: {name} {version} is not in Cargo.lock");
            found.add(DOC_PATH, index + 1, "deps-doc", message);
        }
        documented.insert(key);
    }
    for (name, version) in external.keys() {
        if !documented.contains(&(name.clone(), version.clone())) {
            let message = format!("{name} {version} from Cargo.lock is not documented");
            found.add(DOC_PATH, 0, "deps-doc", message);
        }
    }
}

// ---------------------------------------------------------------------------------------
// Entry points
// ---------------------------------------------------------------------------------------

fn check_file_type(path: &str, found: &mut Findings) {
    let Some(ext) = extension(path) else {
        return;
    };
    let ext = ext.as_str();
    if FOREIGN_EXTENSIONS.contains(&ext) {
        let message = format!("'.{ext}' files are not allowed");
        found.add(path, 0, "foreign-source", message);
    } else if SCRIPT_EXTENSIONS.contains(&ext)
        && !path.starts_with("ci/")
        && !path.starts_with(".github/")
    {
        let message = format!("'.{ext}' scripts are allowed only under ci/ and .github/");
        found.add(path, 0, "foreign-source", message);
    }
}

/// Applies every rule to an in-memory repository.
pub fn check(repo: &Repo) -> Report {
    let mut found = Findings::default();
    let mut rust_files = 0;
    let mut manifests = 0;
    for (path, text) in &repo.files {
        check_file_type(path, &mut found);
        if file_name(path) == "Cargo.toml" {
            manifests += 1;
        }
        if is_rust(path) {
            rust_files += 1;
            if let Some(source) = text {
                check_rust(path, source, &mut found);
            }
        }
    }
    let members = check_manifests(repo, &mut found);
    if let Some(external) = check_lock(repo, &members, &mut found) {
        check_dependency_document(repo, &external, &mut found);
    }
    let mut violations = found.0;
    violations.sort();
    violations.dedup();
    Report {
        violations,
        rust_files,
        manifests,
    }
}

fn needs_text(path: &str) -> bool {
    is_rust(path) || file_name(path) == "Cargo.toml" || path == "Cargo.lock" || path == DOC_PATH
}

/// Reads the tree below `root`, skipping `.git` and `target` directories.
fn load(root: &Path, found: &mut Findings) -> Repo {
    let mut repo = Repo::default();
    let mut pending = vec![(root.to_path_buf(), String::new())];
    while let Some((directory, prefix)) = pending.pop() {
        let entries = fs::read_dir(&directory).and_then(Iterator::collect::<Result<Vec<_>, _>>);
        let entries = match entries {
            Ok(entries) => entries,
            Err(error) => {
                found.add(&prefix, 0, "io-error", error.to_string());
                continue;
            }
        };
        for entry in entries {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name == ".git" || name == "target" {
                continue;
            }
            let path = if prefix.is_empty() {
                name
            } else {
                format!("{prefix}/{name}")
            };
            match entry.file_type() {
                // A link would let the compiler read files that this walk never sees.
                Ok(kind) if kind.is_symlink() => {
                    found.add(&path, 0, "symlink", "links are not allowed");
                }
                Ok(kind) if kind.is_dir() => pending.push((entry.path(), path)),
                Ok(_) => {
                    let text = if needs_text(&path) {
                        fs::read_to_string(entry.path())
                            .map_err(|error| {
                                found.add(&path, 0, "io-error", error.to_string());
                            })
                            .ok()
                    } else {
                        None
                    };
                    repo.files.insert(path, text);
                }
                Err(error) => found.add(&path, 0, "io-error", error.to_string()),
            }
        }
    }
    repo
}

/// Loads the repository at `root` and checks it.
pub fn run(root: &Path) -> Report {
    let mut found = Findings::default();
    let repo = load(root, &mut found);
    let mut report = check(&repo);
    report.violations.extend(found.0);
    report.violations.sort();
    report
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The banned keyword, built at run time so that the repository scan stays clean.
    fn word() -> String {
        ["un", "safe"].concat()
    }

    const ROOT: &str = "[workspace]\nmembers = [\"crates/hawk-gui\", \"crates/hawk-platform\"]\n\
        [workspace.lints.rust]\nunsafe_code = \"forbid\"\n\
        [workspace.dependencies]\nwindows = { version = \"=1.0.0\" }\n\
        windows-reactor = { version = \"=1.0.0\" }\n";
    const GUI: &str = "[package]\nname = \"hawk-gui\"\n[lints]\nworkspace = true\n\
        [dependencies]\nwindows-reactor = { workspace = true }\n";
    const PLATFORM: &str = "[package]\nname = \"hawk-platform\"\n[lints]\nworkspace = true\n\
        [target.'cfg(windows)'.dependencies]\nwindows.workspace = true\n";
    const HEADER: &str = "#![forbid(unsafe_code)]\n";
    const LOCK: &str = "version = 4\n[[package]]\nname = \"hawk-gui\"\nversion = \"0.1.0\"\n\
        [[package]]\nname = \"windows\"\nversion = \"1.0.0\"\n\
        source = \"registry+https://github.com/rust-lang/crates.io-index\"\nchecksum = \"00\"\n";
    const DOC: &str = "| Crate | Version | Use |\n|---|---|---|\n| `windows` | 1.0.0 | WinRT |\n";

    fn set(repo: &mut Repo, path: &str, text: &str) {
        repo.files.insert(path.to_string(), Some(text.to_string()));
    }

    fn clean() -> Repo {
        let mut repo = Repo::default();
        set(&mut repo, "Cargo.toml", ROOT);
        set(&mut repo, "Cargo.lock", LOCK);
        set(&mut repo, DOC_PATH, DOC);
        set(&mut repo, "crates/hawk-gui/Cargo.toml", GUI);
        set(&mut repo, "crates/hawk-gui/src/main.rs", HEADER);
        set(&mut repo, "crates/hawk-platform/Cargo.toml", PLATFORM);
        set(&mut repo, "crates/hawk-platform/src/lib.rs", HEADER);
        repo
    }

    fn rules(repo: &Repo) -> Vec<&'static str> {
        check(repo).violations.iter().map(|v| v.rule).collect()
    }

    fn rules_with(path: &str, text: &str) -> Vec<&'static str> {
        let mut repo = clean();
        set(&mut repo, path, text);
        rules(&repo)
    }

    fn source_rules(path: &str, source: &str) -> Vec<&'static str> {
        let mut found = Findings::default();
        check_rust(path, source, &mut found);
        found.0.sort();
        found.0.dedup();
        found.0.iter().map(|v| v.rule).collect()
    }

    #[test]
    fn a_clean_repository_passes() {
        let report = check(&clean());
        assert_eq!(report.violations, Vec::new());
        assert_eq!((report.rust_files, report.manifests), (2, 3));
    }

    #[test]
    fn violation_line_format() {
        let mut found = Findings::default();
        found.add("a/b.rs", 3, "extern-abi", "no");
        assert_eq!(found.0[0].to_string(), "a/b.rs:3: extern-abi: no");
    }

    #[test]
    fn lint_table_and_inheritance() {
        let root = ROOT.replace("\"forbid\"", "\"deny\"");
        assert_eq!(rules_with("Cargo.toml", &root), ["lints-table"]);
        let gui = GUI.replace("workspace = true\n[dep", "workspace = false\n[dep");
        assert_eq!(
            rules_with("crates/hawk-gui/Cargo.toml", &gui),
            ["lints-inherit"]
        );
        assert_eq!(
            rules_with("fuzz/Cargo.toml", "[package]\nname = \"f\"\n"),
            ["lints-inherit"]
        );
    }

    #[test]
    fn crate_roots_need_the_attribute() {
        for path in [
            "crates/hawk-gui/build.rs",
            "crates/hawk-gui/examples/e.rs",
            "crates/hawk-gui/examples/e/main.rs",
            "crates/hawk-gui/src/bin/b.rs",
            "crates/hawk-gui/src/bin/b/main.rs",
            "crates/hawk-gui/tests/t.rs",
            "crates/hawk-gui/benches/b.rs",
        ] {
            assert_eq!(rules_with(path, "fn main() {}"), ["forbid-attr"], "{path}");
        }
        // Modules are not crate roots, and a nested attribute does not cover the crate.
        assert!(rules_with("crates/hawk-gui/src/view.rs", "").is_empty());
        let nested = "mod m { #![forbid(unsafe_code)] }";
        assert_eq!(
            rules_with("crates/hawk-gui/src/main.rs", nested),
            ["forbid-attr"]
        );
        let after_others = "//! Docs.\n#![allow(dead_code)]\n#![forbid(unsafe_code)]\n";
        assert!(rules_with("crates/hawk-gui/src/main.rs", after_others).is_empty());
        let named = format!("{GUI}[[example]]\nname = \"x\"\npath = \"demo/x.rs\"\n");
        let mut repo = clean();
        set(&mut repo, "crates/hawk-gui/Cargo.toml", &named);
        assert_eq!(rules(&repo), ["forbid-attr"]);
        set(&mut repo, "crates/hawk-gui/demo/x.rs", HEADER);
        assert!(rules(&repo).is_empty());
    }

    #[test]
    fn token_rules() {
        let w = word();
        let path = "crates/hawk-model/src/a.rs";
        assert_eq!(
            source_rules(path, &format!("fn f() {{ {w} {{}} }}")),
            ["unsafe-token"]
        );
        assert_eq!(source_rules(path, &format!("r#{w}")), ["unsafe-token"]);
        for source in ["extern \"C\" {}", "extern {}", "extern fn f() {}"] {
            assert_eq!(source_rules(path, source), ["extern-abi"], "{source}");
        }
        assert!(source_rules(path, "extern crate core; r#extern {}").is_empty());
        assert_eq!(source_rules(path, "include!(\"x\");"), ["include-macro"]);
        assert!(source_rules(path, "include_str!(\"x\"); include_bytes!(\"y\");").is_empty());
        assert_eq!(source_rules(path, "\"open"), ["lex-error"]);
    }

    #[test]
    fn process_launch_is_confined() {
        let path = "crates/hawk-scan/src/a.rs";
        for source in [
            "fn f() { std::process::Command::new(\"x\"); }",
            "use std::process::Command;",
            "use std::process::{Command, Stdio};",
            "use std::{fs, process::{self, Command as Run}};",
            "use ::std::process::{\n    Command,\n};",
            "use std::process::*;",
            "use std::process as p;",
        ] {
            assert_eq!(source_rules(path, source), ["process-launch"], "{source}");
            assert!(source_rules("crates/hawk-platform/src/a.rs", source).is_empty());
            assert!(source_rules("xtask/src/a.rs", source).is_empty());
        }
        let allowed =
            "use std::process::{self, ExitCode}; use crate::Command; fn f() { process::exit(1) }";
        assert!(source_rules(path, allowed).is_empty());
    }

    #[test]
    fn foreign_sources_and_scripts() {
        assert_eq!(rules_with("crates/x.C", ""), ["foreign-source"]);
        assert_eq!(rules_with("tool.wsf", ""), ["foreign-source"]);
        assert_eq!(rules_with("scripts/run.ps1", ""), ["foreign-source"]);
        assert!(rules_with("ci/run.ps1", "").is_empty());
        assert!(rules_with(".github/run.sh", "").is_empty());
    }

    #[test]
    fn dependency_allowlist_and_placement() {
        let path = "crates/hawk-gui/Cargo.toml";
        for extra in [
            "serde = \"1\"\n",
            "[dev-dependencies]\nrand = { workspace = true }\n",
            "[build-dependencies.cc]\nversion = \"1\"\n",
            "[target.x.dev-dependencies]\nother = { workspace = true, package = \"libc\" }\n",
            "hawk-fake = \"1\"\n",
        ] {
            let text = format!("{GUI}{extra}");
            assert_eq!(rules_with(path, &text), ["dep-allowlist"], "{extra}");
        }
        let misplaced = format!("{GUI}windows = {{ workspace = true }}\n");
        assert_eq!(rules_with(path, &misplaced), ["dep-placement"]);
        let internal = format!("{GUI}hawk-model = {{ workspace = true }}\n");
        assert!(rules_with(path, &internal).is_empty());
    }

    #[test]
    fn dependency_pins() {
        let path = "crates/hawk-gui/Cargo.toml";
        let own = GUI.replace("{ workspace = true }", "\"=1.0.0\"");
        assert_eq!(rules_with(path, &own), ["dep-pin"]);
        let loose = ROOT.replace("windows = { version = \"=1.0.0\" }", "windows = \"1.0.0\"");
        assert_eq!(rules_with("Cargo.toml", &loose), ["dep-pin"]);
        let mixed = ROOT.replace(
            "windows-reactor = { version = \"=1.0.0\" }",
            "windows-reactor = { version = \"=1.0.1\" }",
        );
        assert_eq!(rules_with("Cargo.toml", &mixed), ["dep-pin"]);
    }

    #[test]
    fn banned_features_are_found_everywhere() {
        let path = "crates/hawk-platform/Cargo.toml";
        let multi_line = PLATFORM.replace(
            "windows.workspace = true",
            "windows = { workspace = true, features = [\n \"Storage\",\n \"Win32_Foundation\",\n] }",
        );
        assert_eq!(rules_with(path, &multi_line), ["win32-feature"]);
        let forwarded = format!("{PLATFORM}[features]\nx = [\"windows/Wdk_System\"]\n");
        assert_eq!(rules_with(path, &forwarded), ["win32-feature"]);
    }

    #[test]
    fn lock_sources() {
        let git = LOCK.replace(
            "registry+https://github.com/rust-lang/crates.io-index",
            "git+x",
        );
        assert_eq!(rules_with("Cargo.lock", &git), ["lock-source"]);
        let unchecked = LOCK.replace("checksum = \"00\"\n", "");
        assert_eq!(rules_with("Cargo.lock", &unchecked), ["lock-source"]);
        let local = format!("{LOCK}[[package]]\nname = \"vendored\"\nversion = \"1.0.0\"\n");
        assert_eq!(rules_with("Cargo.lock", &local), ["lock-source"]);
        let mut repo = clean();
        repo.files.remove("Cargo.lock");
        assert_eq!(rules(&repo), ["lock-source"]);
    }

    #[test]
    fn dependency_document() {
        let stale = format!("{DOC}| `gone` | 2.0.0 | x |\n");
        assert_eq!(rules_with(DOC_PATH, &stale), ["deps-doc"]);
        assert_eq!(rules_with(DOC_PATH, "nothing"), ["deps-doc"]);
        let mut repo = clean();
        repo.files.remove(DOC_PATH);
        assert_eq!(rules(&repo), ["deps-doc"]);
    }

    #[test]
    fn markdown_rows() {
        assert_eq!(
            doc_row("| `windows-core` | 0.101.0 | yes | no |"),
            Some(("windows-core", "0.101.0"))
        );
        for line in [
            "| windows-core | 0.101.0 |",
            "| `a` `b` | 1.0 |",
            "| `windows-core` | v1.0 |",
            "| `windows-core` | |",
            "| Crate | Version |",
            "|---|---|",
            "`windows-core` | 0.101.0",
        ] {
            assert_eq!(doc_row(line), None, "{line}");
        }
    }

    #[test]
    fn unreadable_manifest_fails_closed() {
        assert!(rules_with("crates/hawk-gui/Cargo.toml", "a = 1.5").contains(&"toml-parse"));
    }

    #[test]
    fn paths_are_joined() {
        assert_eq!(join("a/b", "./c.rs").as_deref(), Some("a/b/c.rs"));
        assert_eq!(join("a/b", "..\\c.rs").as_deref(), Some("a/c.rs"));
        assert_eq!(join("", "../c.rs"), None);
    }
}
