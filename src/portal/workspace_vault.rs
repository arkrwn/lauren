//! Markdown vault index for the Notes view. Notes are the `.md` files of the
//! profile workspace, plus encrypted `.md.enc` notes in its `Private` folder;
//! this module only reads them through `WorkspaceFiles`.
use super::{workspace_files::WorkspaceFiles, workspace_seal::is_sealed};
use anyhow::{Result, ensure};
use serde::Serialize;
use std::collections::BTreeMap;

const MAX_NOTES: usize = 2000;
const MAX_BYTES: usize = 32 * 1024 * 1024;
const MAX_LINKS: usize = 200;
const MAX_TAGS: usize = 32;
const TAG_MAX: usize = 32;
const MAX_HITS: usize = 100;
const QUERY_MAX: usize = 256;
const QUERY_TERMS: usize = 8;
const SNIPPET_CHARS: usize = 160;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(super) struct Link {
    pub target: String,
    pub resolved: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub(super) struct NoteInfo {
    pub path: String,
    pub title: String,
    pub folder: String,
    pub tags: Vec<String>,
    pub pinned: bool,
    /// Stored encrypted on disk.
    pub sealed: bool,
    pub links: Vec<Link>,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub(super) struct TagCount {
    pub tag: String,
    pub count: usize,
}

#[derive(Debug, Serialize)]
pub(super) struct Vault {
    pub notes: Vec<NoteInfo>,
    pub tags: Vec<TagCount>,
    pub truncated: bool,
    /// Encrypted notes this server's key cannot open.
    pub locked: usize,
}

#[derive(Debug, Serialize)]
pub(super) struct Hit {
    pub path: String,
    pub title: String,
    pub snippet: String,
}

#[derive(Debug, Serialize)]
pub(super) struct Found {
    pub hits: Vec<Hit>,
    pub total: usize,
    pub truncated: bool,
}

fn tag(value: &str) -> Option<String> {
    let value = value.trim().trim_start_matches('#').to_lowercase();
    let valid = !value.is_empty()
        && value.chars().count() <= TAG_MAX
        && value
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '/'))
        && !value.chars().all(|c| c.is_ascii_digit());
    valid.then_some(value)
}

fn unquote(value: &str) -> &str {
    let value = value.trim();
    value
        .strip_prefix('"')
        .and_then(|v| v.strip_suffix('"'))
        .or_else(|| value.strip_prefix('\'').and_then(|v| v.strip_suffix('\'')))
        .unwrap_or(value)
}

/// Reads Obsidian style front matter: `tags` as a flow list, a comma list or a
/// block list, and `pinned: true`. Returns the tags, the pin and the byte
/// offset where the body starts.
pub(super) fn front_matter(text: &str) -> (Vec<String>, bool, usize) {
    let mut tags = Vec::new();
    let mut pinned = false;
    let Some(rest) = text
        .strip_prefix("---\n")
        .or_else(|| text.strip_prefix("---\r\n"))
    else {
        return (tags, pinned, 0);
    };
    let mut offset = text.len() - rest.len();
    let mut in_tags = false;
    for line in rest.split_inclusive('\n') {
        offset += line.len();
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed == "---" || trimmed == "..." {
            tags.sort();
            tags.dedup();
            tags.truncate(MAX_TAGS);
            return (tags, pinned, offset);
        }
        if in_tags {
            if let Some(item) = trimmed.trim_start().strip_prefix("- ") {
                tags.extend(tag(unquote(item)));
                continue;
            }
            in_tags = false;
        }
        let Some((key, value)) = trimmed.split_once(':') else {
            continue;
        };
        let value = value.trim();
        match key.trim() {
            "tags" | "tag" => {
                let list = value
                    .strip_prefix('[')
                    .and_then(|v| v.strip_suffix(']'))
                    .unwrap_or(value);
                if list.is_empty() {
                    in_tags = true;
                }
                tags.extend(list.split(',').filter_map(|t| tag(unquote(t))));
            }
            "pinned" => pinned = value.eq_ignore_ascii_case("true"),
            _ => {}
        }
    }
    (Vec::new(), false, 0)
}

/// Lines outside fenced code blocks, with inline code removed.
fn prose(body: &str) -> impl Iterator<Item = String> + '_ {
    let mut fenced = false;
    body.lines().filter_map(move |line| {
        if line.trim_start().starts_with("```") || line.trim_start().starts_with("~~~") {
            fenced = !fenced;
            return None;
        }
        if fenced {
            return None;
        }
        let mut out = String::with_capacity(line.len());
        let mut code = false;
        for c in line.chars() {
            if c == '`' {
                code = !code;
            } else if !code {
                out.push(c);
            }
        }
        Some(out)
    })
}

fn inline_tags(line: &str, into: &mut Vec<String>) {
    let mut previous = ' ';
    for (index, c) in line.char_indices() {
        if c == '#' && previous.is_whitespace() {
            let word: String = line[index + 1..]
                .chars()
                .take_while(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '/'))
                .collect();
            into.extend(tag(&word));
        }
        previous = c;
    }
}

fn wikilinks(line: &str, into: &mut Vec<String>) {
    let mut rest = line;
    while let Some(start) = rest.find("[[") {
        let after = &rest[start + 2..];
        let Some(end) = after.find("]]") else {
            break;
        };
        let inner = &after[..end];
        let target = inner.split('|').next().unwrap_or_default();
        let target = target.split('#').next().unwrap_or_default().trim();
        if !target.is_empty() && target.len() <= 256 && !target.contains('[') && !is_picture(target)
        {
            into.push(target.to_owned());
        }
        rest = &after[end + 2..];
    }
}

/// Pictures embedded with `![[name.png]]` are attachments, not notes, so
/// they are left out of links and backlinks.
fn is_picture(target: &str) -> bool {
    let lower = target.to_ascii_lowercase();
    [".png", ".jpg", ".jpeg", ".gif", ".webp"]
        .iter()
        .any(|ext| lower.ends_with(ext))
}

fn stem(path: &str) -> &str {
    let name = path.rsplit('/').next().unwrap_or(path);
    let name = if is_sealed(name) {
        &name[..name.len() - 4]
    } else {
        name
    };
    let lower = name.to_ascii_lowercase();
    if lower.ends_with(".markdown") {
        &name[..name.len() - 9]
    } else if lower.ends_with(".md") {
        &name[..name.len() - 3]
    } else {
        name
    }
}

fn folder(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(dir, _)| dir)
}

/// Resolves a wiki link the way Obsidian does: a path match first, then the
/// file name without extension, case insensitive. Ties prefer the linking
/// note's folder, then the shortest path, then the path order.
pub(super) fn resolve(notes: &[NoteInfo], from: &str, target: &str) -> Option<String> {
    let target = target.trim().trim_start_matches('/');
    let bare = stem(target).to_lowercase();
    let wanted = if target.contains('/') {
        let dir = folder(target).to_lowercase();
        Some(if dir.is_empty() {
            bare.clone()
        } else {
            format!("{dir}/{bare}")
        })
    } else {
        None
    };
    let here = folder(from);
    notes
        .iter()
        .filter(|n| {
            let name = stem(&n.path).to_lowercase();
            match &wanted {
                Some(path) => {
                    let full = if n.folder.is_empty() {
                        name
                    } else {
                        format!("{}/{name}", n.folder.to_lowercase())
                    };
                    full == *path || full.ends_with(&format!("/{path}"))
                }
                None => name == bare,
            }
        })
        .min_by(|a, b| {
            (a.folder != here)
                .cmp(&(b.folder != here))
                .then(a.path.len().cmp(&b.path.len()))
                .then(a.path.cmp(&b.path))
        })
        .map(|n| n.path.clone())
}

fn note(path: &str, text: &str) -> NoteInfo {
    let (mut tags, pinned, body) = front_matter(text);
    let mut targets = Vec::new();
    for line in prose(&text[body..]) {
        inline_tags(&line, &mut tags);
        if targets.len() < MAX_LINKS {
            wikilinks(&line, &mut targets);
        }
    }
    tags.sort();
    tags.dedup();
    tags.truncate(MAX_TAGS);
    targets.truncate(MAX_LINKS);
    let mut seen = std::collections::HashSet::new();
    targets.retain(|t| seen.insert(t.to_lowercase()));
    NoteInfo {
        path: path.to_owned(),
        title: stem(path).to_owned(),
        folder: folder(path).to_owned(),
        tags,
        pinned,
        sealed: is_sealed(path),
        links: targets
            .into_iter()
            .map(|target| Link {
                target,
                resolved: None,
            })
            .collect(),
    }
}

pub(super) fn build(documents: &[(String, String)], truncated: bool) -> Vault {
    let mut notes = documents
        .iter()
        .map(|(path, text)| note(path, text))
        .collect::<Vec<_>>();
    let resolved = notes
        .iter()
        .map(|n| {
            n.links
                .iter()
                .map(|l| resolve(&notes, &n.path, &l.target))
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>();
    let mut counts = BTreeMap::<String, usize>::new();
    for (note, targets) in notes.iter_mut().zip(resolved) {
        for (link, target) in note.links.iter_mut().zip(targets) {
            link.resolved = target;
        }
        for tag in &note.tags {
            *counts.entry(tag.clone()).or_default() += 1;
        }
    }
    let mut tags = counts
        .into_iter()
        .map(|(tag, count)| TagCount { tag, count })
        .collect::<Vec<_>>();
    tags.sort_by(|a, b| b.count.cmp(&a.count).then(a.tag.cmp(&b.tag)));
    Vault {
        notes,
        tags,
        truncated,
        locked: 0,
    }
}

pub(super) fn index(files: &WorkspaceFiles) -> Result<Vault> {
    let walk = files.walk_markdown(MAX_NOTES, MAX_BYTES)?;
    let mut vault = build(&walk.documents, walk.truncated);
    vault.locked = walk.locked;
    Ok(vault)
}

fn snippet(text: &str, at: usize) -> String {
    let start = text[..at]
        .char_indices()
        .rev()
        .nth(SNIPPET_CHARS / 3)
        .map_or(0, |(i, _)| i);
    let piece: String = text[start..].chars().take(SNIPPET_CHARS).collect();
    let piece = piece.split_whitespace().collect::<Vec<_>>().join(" ");
    if start > 0 {
        format!("…{piece}")
    } else {
        piece
    }
}

pub(super) fn find(
    documents: &[(String, String)],
    truncated: bool,
    query: &str,
    tag_filter: Option<&str>,
    pinned_only: bool,
) -> Result<Found> {
    ensure!(query.len() <= QUERY_MAX, "Search is too long.");
    let terms = query
        .split_whitespace()
        .map(str::to_lowercase)
        .collect::<Vec<_>>();
    ensure!(terms.len() <= QUERY_TERMS, "Use up to 8 search words.");
    let tag_filter = match tag_filter.filter(|t| !t.is_empty()) {
        Some(value) => Some(tag(value).ok_or_else(|| anyhow::anyhow!("Choose a valid tag."))?),
        None => None,
    };
    let mut hits = Vec::new();
    let mut total = 0;
    for (path, text) in documents {
        let info = note(path, text);
        if pinned_only && !info.pinned {
            continue;
        }
        if let Some(wanted) = &tag_filter
            && !info.tags.contains(wanted)
        {
            continue;
        }
        let (_, _, body) = front_matter(text);
        let body = &text[body..];
        let haystack = format!("{}\n{}", info.title, body).to_lowercase();
        if !terms.iter().all(|t| haystack.contains(t.as_str())) {
            continue;
        }
        total += 1;
        if hits.len() >= MAX_HITS {
            continue;
        }
        let lower = body.to_lowercase();
        let at = terms
            .first()
            .and_then(|t| lower.find(t.as_str()))
            .filter(|&i| lower.len() == body.len() && body.is_char_boundary(i))
            .unwrap_or(0);
        hits.push(Hit {
            path: path.clone(),
            title: info.title,
            snippet: snippet(body, at),
        });
    }
    hits.sort_by_key(|a| a.title.to_lowercase());
    Ok(Found {
        hits,
        total,
        truncated,
    })
}

pub(super) fn search(
    files: &WorkspaceFiles,
    query: &str,
    tag_filter: Option<&str>,
    pinned_only: bool,
) -> Result<Found> {
    let walk = files.walk_markdown(MAX_NOTES, MAX_BYTES)?;
    find(
        &walk.documents,
        walk.truncated,
        query,
        tag_filter,
        pinned_only,
    )
}

const CONTEXT_NOTES: usize = 4;
const CONTEXT_LINES: usize = 12;
const CONTEXT_CHARS: usize = 1200;
const CONTEXT_TERMS: usize = 12;
const STOP_WORDS: &[&str] = &[
    "the", "and", "for", "with", "what", "that", "this", "from", "about", "have", "are", "was",
    "you", "your", "can", "how", "why", "when", "where", "who", "which", "does", "into", "please",
    "yang", "dan", "ini", "itu", "dari", "untuk", "apa", "ada", "gak", "aja", "dengan", "atau",
    "bisa", "kalau", "gimana", "kenapa", "tolong", "buat", "sama", "udah", "sudah", "jadi",
];

/// A passage of a note sent to the model as context for one chat turn.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub(super) struct Excerpt {
    pub path: String,
    pub title: String,
    pub start_line: usize,
    pub end_line: usize,
    pub text: String,
}

/// Notes in the top level `Private` folder, which chat leaves out unless the
/// owner includes them for the turn.
pub(super) fn in_private(path: &str) -> bool {
    path == "Private" || path.starts_with("Private/")
}

fn query_terms(query: &str) -> Vec<String> {
    let mut terms = Vec::new();
    for word in query.split(|c: char| !c.is_alphanumeric()) {
        let word = word.to_lowercase();
        if word.chars().count() < 3 || STOP_WORDS.contains(&word.as_str()) || terms.contains(&word)
        {
            continue;
        }
        terms.push(word);
        if terms.len() == CONTEXT_TERMS {
            break;
        }
    }
    terms
}

/// Picks up to four notes that share the most words with `query`, and from
/// each the window of lines that holds the most of them.
pub(super) fn excerpts(
    documents: &[(String, String)],
    query: &str,
    include_private: bool,
) -> Vec<Excerpt> {
    let terms = query_terms(query);
    if terms.is_empty() {
        return Vec::new();
    }
    let mut ranked = Vec::new();
    for (path, text) in documents {
        if in_private(path) && !include_private {
            continue;
        }
        let info = note(path, text);
        let title = info.title.to_lowercase();
        let (_, _, body) = front_matter(text);
        let first = text[..body].matches('\n').count();
        let lines = text[body..]
            .lines()
            .map(str::to_lowercase)
            .collect::<Vec<_>>();
        let mut distinct = 0;
        let mut score = 0;
        for term in &terms {
            let hits = lines.iter().filter(|l| l.contains(term.as_str())).count();
            let named = title.contains(term.as_str());
            if hits > 0 || named {
                distinct += 1;
            }
            score += hits.min(5) + if named { 3 } else { 0 };
        }
        if distinct == 0 {
            continue;
        }
        ranked.push((distinct, score, path, text, info.title, first, lines));
    }
    ranked.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.cmp(&a.1)).then(a.2.cmp(b.2)));
    ranked
        .into_iter()
        .take(CONTEXT_NOTES)
        .map(|(_, _, path, text, title, first, lower)| {
            let mut best = (0, 0, 0);
            for start in 0..lower.len().max(1) {
                let window =
                    &lower[start.min(lower.len())..(start + CONTEXT_LINES).min(lower.len())];
                let distinct = terms
                    .iter()
                    .filter(|t| window.iter().any(|l| l.contains(t.as_str())))
                    .count();
                let hits = window
                    .iter()
                    .map(|l| terms.iter().filter(|t| l.contains(t.as_str())).count())
                    .sum::<usize>();
                if (distinct, hits) > (best.0, best.1) {
                    best = (distinct, hits, start);
                }
            }
            let start = best.2;
            let body = text
                .lines()
                .skip(first + start)
                .take(CONTEXT_LINES)
                .collect::<Vec<_>>();
            let shown = body.len().max(1);
            let mut excerpt: String = body.join("\n").chars().take(CONTEXT_CHARS).collect();
            excerpt.truncate(excerpt.trim_end().len());
            Excerpt {
                path: path.clone(),
                title,
                start_line: first + start + 1,
                end_line: first + start + shown,
                text: excerpt,
            }
        })
        .collect()
}

/// Excerpts for a chat turn from the notes of an opened workspace.
pub(super) fn context(
    files: &WorkspaceFiles,
    query: &str,
    include_private: bool,
) -> Result<Vec<Excerpt>> {
    let walk = files.walk_markdown(MAX_NOTES, MAX_BYTES)?;
    Ok(excerpts(&walk.documents, query, include_private))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn docs(items: &[(&str, &str)]) -> Vec<(String, String)> {
        items
            .iter()
            .map(|(p, t)| ((*p).to_owned(), (*t).to_owned()))
            .collect()
    }

    #[test]
    fn parses_front_matter_and_inline_tags() {
        let (tags, pinned, offset) =
            front_matter("---\ntags: [Work, \"ideas\"]\npinned: true\nsource: x\n---\nBody");
        assert_eq!(tags, ["ideas", "work"]);
        assert!(pinned);
        assert_eq!(
            &"---\ntags: [Work, \"ideas\"]\npinned: true\nsource: x\n---\nBody"[offset..],
            "Body"
        );
        let (tags, _, _) = front_matter("---\ntags:\n  - alpha\n  - beta/two\naliases: x\n---\n");
        assert_eq!(tags, ["alpha", "beta/two"]);
        assert_eq!(
            front_matter("---\ntags: [a]\nno end"),
            (Vec::new(), false, 0)
        );
        assert_eq!(front_matter("No front matter").2, 0);
        let info = note(
            "Daily/Today.md",
            "---\ntags: work\n---\n# Heading\nSee #Pentest and #2026 and a#b\n```\n#code [[Hidden]]\n```\nInline `#nope` [[Plan|the plan]] [[Plan#Goals]] [[ ]]",
        );
        assert_eq!(info.tags, ["pentest", "work"]);
        assert_eq!(info.title, "Today");
        assert_eq!(info.folder, "Daily");
        assert_eq!(
            info.links
                .iter()
                .map(|l| l.target.as_str())
                .collect::<Vec<_>>(),
            ["Plan"]
        );
    }

    #[test]
    fn resolves_links_like_obsidian() {
        let vault = build(
            &docs(&[
                (
                    "Plan.md",
                    "[[Work/Plan]] [[Missing]] [[notes]] ![[Attachments/Shot.PNG]]",
                ),
                ("Work/Plan.md", "[[Plan]] [[a/Notes.markdown]]"),
                ("Work/Deep/Plan.md", ""),
                ("a/Notes.markdown", ""),
                ("b/Notes.md", ""),
            ]),
            false,
        );
        let links = |path: &str| {
            vault
                .notes
                .iter()
                .find(|n| n.path == path)
                .unwrap()
                .links
                .iter()
                .map(|l| l.resolved.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            links("Plan.md"),
            [Some("Work/Plan.md".into()), None, Some("b/Notes.md".into())]
        );
        assert_eq!(
            links("Work/Plan.md"),
            [Some("Work/Plan.md".into()), Some("a/Notes.markdown".into())]
        );
    }

    #[test]
    fn search_matches_title_and_body_with_snippet() -> Result<()> {
        let documents = docs(&[
            (
                "Pentest.md",
                "---\ntags: [sec]\npinned: true\n---\nFound an IDOR in the cashback API.",
            ),
            ("Groceries.md", "Milk and eggs"),
            ("Work/Notes.md", "Cashback promo engine review #sec"),
        ]);
        let found = find(&documents, false, "cashback", None, false)?;
        assert_eq!(found.total, 2);
        assert_eq!(found.hits[0].title, "Notes");
        assert!(found.hits[1].snippet.contains("cashback API"));
        assert_eq!(find(&documents, false, "groceries", None, false)?.total, 1);
        assert_eq!(find(&documents, false, "", Some("sec"), false)?.total, 2);
        assert_eq!(find(&documents, false, "", Some("#SEC"), true)?.total, 1);
        assert_eq!(
            find(&documents, false, "idor engine", None, false)?.total,
            0
        );
        assert!(find(&documents, false, &"a ".repeat(9), None, false).is_err());
        assert!(find(&documents, false, "", Some("bad tag!"), false).is_err());
        Ok(())
    }

    #[test]
    fn encrypted_notes_keep_titles_and_links() {
        let vault = build(
            &docs(&[
                ("Plan.md", "[[Launch]] [[Private/Launch.md]]"),
                ("Private/Launch.md.enc", "[[Plan]]"),
            ]),
            false,
        );
        let launch = &vault.notes[1];
        assert_eq!(launch.title, "Launch");
        assert_eq!(launch.folder, "Private");
        assert!(launch.sealed && !vault.notes[0].sealed);
        assert_eq!(launch.links[0].resolved.as_deref(), Some("Plan.md"));
        let resolved = vault.notes[0]
            .links
            .iter()
            .map(|l| l.resolved.as_deref())
            .collect::<Vec<_>>();
        assert_eq!(
            resolved,
            [Some("Private/Launch.md.enc"), Some("Private/Launch.md.enc")]
        );
    }

    #[test]
    fn index_reports_truncation_and_counts_tags() {
        let vault = build(&docs(&[("a.md", "#x #y"), ("b.md", "#x")]), true);
        assert!(vault.truncated);
        assert_eq!(
            vault.tags,
            [
                TagCount {
                    tag: "x".into(),
                    count: 2
                },
                TagCount {
                    tag: "y".into(),
                    count: 1
                }
            ]
        );
    }
    #[test]
    fn chat_excerpts_pick_matching_notes_and_skip_private() {
        let documents = docs(&[
            (
                "Ops/Rotation.md",
                "---\ntags: [ops]\n---\n# Rotation\nIntro\n\nThe oncall rotation for Wazuh starts Monday.\nPager goes to Arie.\n",
            ),
            ("Private/Salary.md.enc", "Wazuh oncall bonus is secret."),
            ("Recipes.md", "Pancakes need flour."),
            ("Ideas.md", "Wazuh rules tuning ideas."),
        ]);
        let found = excerpts(&documents, "Who is oncall for Wazuh?", false);
        assert_eq!(
            found.iter().map(|e| e.path.as_str()).collect::<Vec<_>>(),
            ["Ops/Rotation.md", "Ideas.md"]
        );
        let first = &found[0];
        assert_eq!(first.title, "Rotation");
        assert_eq!(first.start_line, 4);
        assert!(first.text.contains("oncall rotation for Wazuh"));
        assert!(!first.text.contains("tags:"));
        assert!(first.end_line >= 7);
        let private = excerpts(&documents, "Wazuh oncall", true);
        assert!(private.iter().any(|e| e.path == "Private/Salary.md.enc"));
        assert!(excerpts(&documents, "the and yang", false).is_empty());
        assert!(in_private("Private/x.md") && !in_private("Privately.md"));
        let launch = docs(&[(
            "Private/Launch.md.enc",
            "# Launch\nfixture embargo date #ops\n",
        )]);
        assert_eq!(
            excerpts(&launch, "When is the EMBARGO date?", true).len(),
            1
        );
    }
}
