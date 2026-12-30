//! Guards the facts that must agree before a version is published.
//!
//! austeris ships to GitHub and, eventually, to crates.io and GHCR, and each
//! renders its own copy of the README. Drift is only visible after publishing,
//! when it is too late to take back, so these checks run in CI instead.

use std::fs;
use std::path::{Path, PathBuf};

/// The workspace root, two levels up from this crate.
fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn read(path: impl AsRef<Path>) -> String {
    let path = repo_root().join(path);
    fs::read_to_string(&path).unwrap_or_else(|e| panic!("cannot read {}: {e}", path.display()))
}

/// Reads a top-level `key = "value"` from one section of a manifest.
///
/// Deliberately naive: it stops at the next section, which is all these checks
/// need, and avoids a TOML parser as a dev-dependency.
fn manifest_field(manifest: &str, section: &str, key: &str) -> Option<String> {
    let mut inside = false;
    for line in manifest.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            if inside {
                break;
            }
            inside = line == section;
            continue;
        }
        if !inside {
            continue;
        }
        let Some((name, value)) = line.split_once('=') else { continue };
        // Exact match, so `rust-version` cannot answer a lookup for `version`.
        if name.trim() != key {
            continue;
        }
        return Some(value.trim().trim_matches('"').to_string());
    }
    None
}

/// The version the workspace is releasing.
fn workspace_version() -> String {
    manifest_field(&read("Cargo.toml"), "[workspace.package]", "version").expect("[workspace.package] has no version")
}

/// Every crate in the workspace, by its directory.
fn member_manifests() -> Vec<(String, String)> {
    let workspace = read("Cargo.toml");
    // From `members` to the bracket that closes it, on one line or several.
    let start = workspace
        .lines()
        .position(|l| l.trim_start().starts_with("members"))
        .expect("the workspace manifest has no members list");
    let members: String = workspace
        .lines()
        .skip(start)
        .scan(false, |closed, line| {
            if *closed {
                return None;
            }
            *closed = line.contains(']');
            Some(line)
        })
        .collect::<Vec<_>>()
        .join("\n");

    members
        .split('"')
        .filter(|part| part.starts_with("crates/"))
        .map(|dir| (dir.to_string(), read(format!("{dir}/Cargo.toml"))))
        .collect()
}

#[test]
fn every_crate_ships_the_workspace_version() {
    // A crate that pins its own version drifts silently: the tag says one
    // thing, the published crate another, and only a stranger's `cargo add`
    // finds out.
    let expected = workspace_version();
    let members = member_manifests();
    assert!(!members.is_empty(), "no workspace members were found; the parser above is wrong");

    for (dir, manifest) in members {
        // Members inherit through `version.workspace = true`, which this naive
        // parser sees as the key `version.workspace`; an explicit `version` is
        // the case worth catching.
        let declared = manifest_field(&manifest, "[package]", "version")
            .or_else(|| manifest_field(&manifest, "[package]", "version.workspace").map(|_| expected.clone()))
            .unwrap_or_else(|| panic!("{dir} declares no version at all"));
        assert!(declared == expected, "{dir} declares version {declared}, the workspace is at {expected}");
    }
}

#[test]
fn readme_links_resolve_off_github() {
    // The same file is rendered on crates.io, where a relative path has no
    // repository to resolve against: the banner turns into a broken image and
    // the links 404.
    let readme = read("README.md");

    for (line_no, line) in readme.lines().enumerate() {
        for (marker, kind) in [("src=\"", "image"), ("](", "link")] {
            let mut rest = line;
            while let Some(at) = rest.find(marker) {
                let target = &rest[at + marker.len()..];
                let end = if marker == "](" { ')' } else { '"' };
                let target = &target[..target.find(end).unwrap_or(target.len())];

                let relative = !target.starts_with("http") && !target.starts_with('#') && !target.is_empty();
                assert!(
                    !relative,
                    "README line {}: relative {kind} `{target}` breaks on crates.io; use an absolute URL",
                    line_no + 1
                );

                rest = &rest[at + marker.len()..];
            }
        }
    }
}

/// Pulls `"version": "x.y.z"` out of a package.json without a JSON dependency:
/// the field is the only thing these checks care about.
fn package_json_version(path: &str) -> String {
    let manifest = read(path);
    let key = "\"version\"";
    let at = manifest.find(key).unwrap_or_else(|| panic!("{path} has no version field"));
    let rest = &manifest[at + key.len()..];
    let open = rest.find('"').unwrap_or_else(|| panic!("{path}: malformed version field"));
    let rest = &rest[open + 1..];
    let close = rest.find('"').unwrap_or_else(|| panic!("{path}: unterminated version string"));
    rest[..close].to_string()
}

#[test]
fn the_web_interface_ships_the_workspace_version() {
    // The interface is compiled into the binary and says its version in the
    // person's menu, from its own package.json (ADR 0011). A bump that misses
    // it ships a binary whose two halves disagree about what release they are.
    assert_eq!(
        package_json_version("web/package.json"),
        workspace_version(),
        "web/package.json disagrees with Cargo.toml about the version"
    );
}

#[test]
fn the_web_interface_was_built_before_this_release() {
    // `web/dist` is gitignored and the embed tolerates its absence, so a
    // binary built without it compiles perfectly and answers every page with
    // "no web interface was built into this binary". A release like that looks
    // complete. The check is for the built document, not the directory.
    let index = repo_root().join("web/dist/index.html");
    assert!(
        index.exists(),
        "web/dist/index.html is missing; run `pnpm --dir web build` before testing, packaging or tagging"
    );
}

#[test]
fn readme_is_not_duplicated() {
    // One README for every storefront. A second copy is where descriptions
    // start to drift; the docs and web milestones must reuse the root file
    // rather than fork it.
    for candidate in ["docs/README.md", "web/README.md", "crates/austeris/README.md", "crates/common/README.md"] {
        assert!(
            !repo_root().join(candidate).exists(),
            "{candidate} exists; it will drift from the root README, which is the single source"
        );
    }
}

#[test]
fn the_configuration_page_documents_every_environment_variable() {
    // The configuration table is the only place an operator learns these
    // exist. A variable read by the code and missing from the table is
    // invisible until someone reads the source, which is not what a
    // self-hosted product can ask of them.
    //
    // The table lives on the documentation site. It used to live in the README,
    // and when the README became a storefront the table moved while this check
    // kept reading the old place - and went red on the first variable, which is
    // the good way for a moved gate to fail.
    //
    // The whole workspace is searched, not one file: the settings live wherever
    // they are used - the first-user address in the binary, the cookie flag in
    // identity, the pool size in common - and a gate that only reads `config.rs`
    // is blind to every one added anywhere else. The compose files are searched
    // too: `AUSTERIS_VERSION` is read by nothing but compose, and is exactly
    // the setting an operator has to know about.
    let page = read(CONFIGURATION_PAGE);
    let mut checked = 0;

    let mut sources = rust_sources(&repo_root().join("crates"));
    sources.extend(compose_files());
    for source in sources {
        let text = fs::read_to_string(&source).expect("reading a source file");
        for name in variables_in(&text) {
            assert!(
                page.contains(&format!("`{name}`")),
                "{name} is read by {} but missing from {CONFIGURATION_PAGE}",
                source.display()
            );
            checked += 1;
        }
    }

    assert!(
        checked > 0,
        "no AUSTERIS_ variable was found anywhere; the search is looking in the wrong place"
    );
}

/// Where an operator reads what can be set.
const CONFIGURATION_PAGE: &str = "docs/src/content/docs/reference/configuration.md";

/// Every compose file at the root: the development one and the install one.
fn compose_files() -> Vec<PathBuf> {
    let found: Vec<PathBuf> = fs::read_dir(repo_root())
        .expect("reading the repository root")
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.extension().is_some_and(|extension| extension == "yml")
                && path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.starts_with("docker-compose"))
        })
        .collect();
    assert!(!found.is_empty(), "no compose file was found at the repository root");
    found
}

/// Every `AUSTERIS_*` name a source file names, whole or as a suffix format.
fn variables_in(text: &str) -> Vec<String> {
    let mut found = Vec::new();

    // Literal names: `"AUSTERIS_BIND"`, `format!("AUSTERIS_{}_ADDR", ...)`.
    let mut rest = text;
    while let Some(at) = rest.find("AUSTERIS_") {
        let tail = &rest[at..];
        let name: String = tail.chars().take_while(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || *c == '_').collect();
        // A name built by interpolation ends at the `{`; what survives is the
        // stem, and the README must at least carry that.
        if name.len() > "AUSTERIS_".len() {
            found.push(name);
        }
        rest = &tail["AUSTERIS_".len()..];
    }

    // Names assembled from a bare suffix, as `config.rs` does through its own
    // prefixing helpers.
    for call in ["optional(\"", "parsed(\""] {
        let mut rest = text;
        while let Some(at) = rest.find(call) {
            let tail = &rest[at + call.len()..];
            if let Some((name, _)) = tail.split_once('"')
                && !name.is_empty()
                && name.chars().all(|c| c.is_ascii_uppercase() || c == '_')
            {
                found.push(format!("AUSTERIS_{name}"));
            }
            rest = tail;
        }
    }

    found.sort_unstable();
    found.dedup();
    found
}

/// The quoted value of `key: 'value'` in the documentation site's config.
fn site_setting(config: &str, key: &str) -> Option<String> {
    config.lines().find_map(|line| {
        let value = line.trim().strip_prefix(key)?.strip_prefix(':')?.trim().trim_end_matches(',');
        let quoted = value.strip_prefix(['\'', '"'])?.strip_suffix(['\'', '"'])?;
        Some(quoted.to_owned())
    })
}

/// Every link written from the root of the site on a page: Markdown links and
/// `href`s, outside code.
fn root_links(page: &str) -> Vec<String> {
    let mut fenced = false;
    let mut found = Vec::new();
    for line in page.lines() {
        if line.trim_start().starts_with("```") {
            fenced = !fenced;
            continue;
        }
        if fenced {
            continue;
        }
        // The odd pieces between backticks are code.
        for prose in line.split('`').step_by(2) {
            for (marker, end) in [("](/", ')'), ("href=\"/", '"')] {
                let mut rest = prose;
                while let Some(at) = rest.find(marker) {
                    // From the slash the marker ends with.
                    let target = &rest[at + marker.len() - 1..];
                    let target = &target[..target.find(end).unwrap_or(target.len())];
                    found.push(target.to_owned());
                    rest = &rest[at + marker.len()..];
                }
            }
        }
    }
    found
}

/// Every page of the documentation site, by the path it is served under.
fn documentation_pages() -> Vec<(String, String)> {
    let root = repo_root().join("docs/src/content/docs");
    let mut found = Vec::new();
    let mut queue = vec![(root, String::new())];
    while let Some((dir, prefix)) = queue.pop() {
        for entry in fs::read_dir(&dir).expect("reading the documentation pages").flatten() {
            let name = entry.file_name().into_string().expect("a UTF-8 file name");
            if entry.path().is_dir() {
                queue.push((entry.path(), format!("{prefix}{name}/")));
            } else if let Some(stem) = name.strip_suffix(".mdx").or_else(|| name.strip_suffix(".md")) {
                let slug = if stem == "index" { prefix.clone() } else { format!("{prefix}{stem}/") };
                found.push((slug, fs::read_to_string(entry.path()).expect("reading a page")));
            }
        }
    }
    found
}

#[test]
fn the_docs_site_agrees_with_itself_about_where_it_lives() {
    // Two arrangements work: a project site under `owner.github.io/name`, with
    // `base: '/name'`, or a domain of its own named in `public/CNAME`, with no
    // base. A mixture builds without a word and breaks in the browser: every
    // page asks for its stylesheet under a path nothing serves. The links in
    // the pages are written by hand and rewritten by nothing, so they follow
    // the same address or lead off the site.
    let config = read("docs/astro.config.mjs");
    let site = site_setting(&config, "site").expect("docs/astro.config.mjs sets no `site`");
    let base = site_setting(&config, "base").unwrap_or_default();
    let base = base.trim_matches('/');
    let host = site.trim_start_matches("https://").trim_end_matches('/');

    if let Ok(domain) = fs::read_to_string(repo_root().join("docs/public/CNAME")) {
        assert_eq!(domain.trim(), host, "public/CNAME names another domain than the site is built for");
        assert!(base.is_empty(), "a domain of its own is served from the root; `base` is `/{base}`");
    } else {
        assert!(host.ends_with(".github.io"), "the site is built for {host}, and no public/CNAME names it");
        assert_eq!(base, "austeris", "a project site is served under the repository's name");
    }

    let prefix = if base.is_empty() { "/".to_owned() } else { format!("/{base}/") };
    let homepage = manifest_field(&read("Cargo.toml"), "[workspace.package]", "homepage").expect("the workspace has no homepage");
    assert_eq!(
        homepage,
        format!("https://{host}{prefix}"),
        "the homepage in Cargo.toml is not where the site lives"
    );

    let pages = documentation_pages();
    let mut checked = 0;
    for (slug, page) in &pages {
        for link in root_links(page) {
            let path = link.split(['#', '?']).next().unwrap_or_default();
            let Some(target) = path.strip_prefix(&prefix) else {
                panic!("{slug}: `{link}` leaves the site; links start with `{prefix}`");
            };
            // The API reference is generated at build time from the binary.
            let generated = target.starts_with("api/");
            assert!(
                generated || pages.iter().any(|(served, _)| served == target),
                "{slug}: `{link}` leads to no page"
            );
            checked += 1;
        }
    }
    assert!(checked > 0, "no link was found in the documentation; the search is looking in the wrong place");
}

/// Every `.rs` file under a directory.
fn rust_sources(root: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut queue = vec![root.to_path_buf()];

    while let Some(dir) = queue.pop() {
        let Ok(entries) = fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                queue.push(path);
            } else if path.extension().is_some_and(|e| e == "rs") {
                found.push(path);
            }
        }
    }

    found
}

#[test]
fn the_changelog_covers_the_version_being_shipped() {
    // The tag drives an irreversible publish, and the release notes are cut
    // from the changelog. A manifest bumped without a changelog entry ships a
    // version nobody can read the changes of.
    let version = workspace_version();
    let changelog = read("CHANGELOG.md");
    let heading = format!("## [{version}]");

    assert!(
        changelog.contains(&heading),
        "CHANGELOG.md has no `{heading}` section; run `git-cliff --tag v{version}` before tagging"
    );
}

#[test]
fn the_install_guide_pins_the_version_being_shipped() {
    // The guide tells a stranger to pin a version, and shows one. It showed
    // 0.7.0 for twelve releases: whoever copied it installed austeris without
    // a web interface.
    let version = workspace_version();
    assert!(
        read("docs/src/content/docs/getting-started.md").contains(&format!("\nAUSTERIS_VERSION={version}\n")),
        "getting-started.md pins another version than {version}"
    );
}

#[test]
fn the_adr_index_has_no_gaps() {
    // The ADRs are the product's memory and the README links them by number.
    // A skipped number means a decision was written and lost.
    let dir = repo_root().join("docs/adr");
    let mut numbers: Vec<u32> = fs::read_dir(&dir)
        .expect("docs/adr is missing")
        .filter_map(|entry| {
            let name = entry.ok()?.file_name().into_string().ok()?;
            name.split_once('-')?.0.parse().ok()
        })
        .collect();
    numbers.sort_unstable();

    assert!(!numbers.is_empty(), "docs/adr holds no decisions");
    for (index, number) in numbers.iter().enumerate() {
        let expected = u32::try_from(index).unwrap() + 1;
        assert_eq!(*number, expected, "ADR {expected:04} is missing from docs/adr");
    }
}

#[test]
fn every_migration_can_be_undone() {
    // Rolling back a bad release is a migration, not a restore from backup
    // (v0.2.0). That only holds while every `.up.sql` has its `.down.sql`:
    // one missing pair makes the whole rollback refuse, and it is found at the
    // worst possible moment - during the rollback.
    let mut checked = 0;
    for dir in migration_dirs(&repo_root()) {
        for entry in fs::read_dir(&dir).expect("reading a migrations directory") {
            let name = entry.expect("a directory entry").file_name().into_string().expect("a UTF-8 file name");
            let Some(stem) = name.strip_suffix(".up.sql") else { continue };

            let down = dir.join(format!("{stem}.down.sql"));
            assert!(
                down.exists(),
                "{} has no .down.sql; a release carrying it cannot be rolled back",
                dir.join(&name).display()
            );
            checked += 1;
        }
    }

    // A gate that checks nothing passes silently. Until a service owns a
    // schema, the only migrations are the test fixtures - but there must be
    // some, or this test is measuring an empty search.
    assert!(checked > 0, "no .up.sql was found anywhere; the search below is looking in the wrong place");
}

/// Every directory in the workspace holding sqlx migrations.
fn migration_dirs(root: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut queue = vec![root.join("crates")];

    while let Some(dir) = queue.pop() {
        let Ok(entries) = fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            if path.file_name().is_some_and(|n| n == "migrations") {
                found.push(path);
            } else {
                queue.push(path);
            }
        }
    }

    found
}
