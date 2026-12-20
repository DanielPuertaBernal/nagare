//! Reads `.m3u` / `.m3u8` playlists and plain `.txt` URL lists into queue items.

use std::fs;
use std::path::Path;

use anyhow::{Context, Result};

use crate::domain::media::split_artist_title;
use crate::domain::source::{is_video_id, watch_url};

/// One line of work coming from an import file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportItem {
    /// URL or `ytsearch1:` query understood by the engine.
    pub target: String,
    pub artist: Option<String>,
    pub title: Option<String>,
    /// Folder/category, from `#PLAYLIST`, `#EXTGRP`, `group-title` or the file name.
    pub category: Option<String>,
}

/// A parsed import file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportList {
    pub name: String,
    pub items: Vec<ImportItem>,
}

const MEDIA_EXTENSIONS: &[&str] = &[
    "mp3", "m4a", "opus", "ogg", "flac", "wav", "aac", "mp4", "mkv", "webm", "avi", "mov",
];

/// Reads and parses an import file; the format is chosen by content, not extension.
pub fn read(path: &Path) -> Result<ImportList> {
    let bytes = fs::read(path).with_context(|| format!("reading {}", path.display()))?;
    let text = String::from_utf8_lossy(&bytes);
    let name = path
        .file_stem()
        .map(|s| s.to_string_lossy().replace('_', " "))
        .unwrap_or_else(|| "import".into());
    Ok(parse(&text, &name))
}

/// Parses M3U (extended or plain) and one-entry-per-line text lists.
pub fn parse(text: &str, default_name: &str) -> ImportList {
    let mut name = default_name.trim().to_string();
    let mut group: Option<String> = None;
    let mut pending: Option<ExtInf> = None;
    let mut items = Vec::new();

    for raw in text.trim_start_matches('\u{feff}').lines() {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        if let Some(directive) = line.strip_prefix('#') {
            if let Some(rest) = directive.strip_prefix("EXTINF:") {
                pending = Some(parse_extinf(rest));
            } else if let Some(rest) = directive.strip_prefix("PLAYLIST:") {
                if !rest.trim().is_empty() {
                    name = rest.trim().to_string();
                }
            } else if let Some(rest) = directive.strip_prefix("EXTGRP:") {
                group = Some(rest.trim().to_string()).filter(|g| !g.is_empty());
            }
            continue;
        }
        let info = pending.take().unwrap_or_default();
        let Some(target) = target_for(line, info.title.as_deref()) else {
            continue;
        };
        let (artist, title) = match info.title.as_deref().map(str::trim) {
            Some(t) if !t.is_empty() => match split_artist_title(t) {
                Some((a, t)) => (Some(a), Some(t)),
                None => (None, Some(t.to_string())),
            },
            _ => (None, None),
        };
        items.push(ImportItem {
            target,
            artist,
            title,
            category: info.group.or_else(|| group.clone()),
        });
    }

    let fallback = Some(name.clone()).filter(|n| !n.is_empty());
    for item in &mut items {
        if item.category.is_none() {
            item.category = fallback.clone();
        }
    }
    ImportList { name, items }
}

#[derive(Debug, Default)]
struct ExtInf {
    title: Option<String>,
    group: Option<String>,
}

/// Parses `-1 tvg-name="x" group-title="Cat",Artist - Title`.
fn parse_extinf(rest: &str) -> ExtInf {
    let mut in_quotes = false;
    let mut split_at = None;
    for (i, c) in rest.char_indices() {
        match c {
            '"' => in_quotes = !in_quotes,
            ',' if !in_quotes => {
                split_at = Some(i);
                break;
            }
            _ => {}
        }
    }
    let (attrs, title) = match split_at {
        Some(i) => (&rest[..i], Some(rest[i + 1..].trim().to_string())),
        None => (rest, None),
    };
    ExtInf {
        title: title.filter(|t| !t.is_empty()),
        group: attribute(attrs, "group-title"),
    }
}

fn attribute(attrs: &str, key: &str) -> Option<String> {
    let start = attrs.find(&format!("{key}=\""))? + key.len() + 2;
    let len = attrs[start..].find('"')?;
    Some(attrs[start..start + len].trim().to_string()).filter(|v| !v.is_empty())
}

/// Converts one entry line into an engine target.
fn target_for(line: &str, title: Option<&str>) -> Option<String> {
    let lower = line.to_ascii_lowercase();
    if lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("ytsearch")
    {
        return Some(line.to_string());
    }
    if is_video_id(line)
        && line
            .chars()
            .any(|c| c.is_ascii_digit() || c == '_' || c == '-')
    {
        return Some(watch_url(line));
    }
    if is_local_media_path(&lower) {
        // A local file entry: search YouTube for its title (or its file name).
        let file = line.rsplit(['/', '\\']).next().unwrap_or(line);
        let stem = file.rsplit_once('.').map_or(file, |(stem, _)| stem);
        let query = title.unwrap_or(stem);
        return Some(format!("ytsearch1:{query}"));
    }
    Some(format!("ytsearch1:{line}"))
}

fn is_local_media_path(lower: &str) -> bool {
    lower
        .rsplit_once('.')
        .is_some_and(|(_, ext)| MEDIA_EXTENSIONS.contains(&ext))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extended_m3u_with_titles_and_playlist_name() {
        let text = "\u{feff}#EXTM3U\r\n#PLAYLIST:Parranda Diciembre\r\n\
            #EXTINF:187,Tony Camargo - El Año Viejo\r\n\
            https://www.youtube.com/watch?v=l2_uuh5u_68\r\n\
            #EXTINF:-1,Billo's Caracas Boys - Año Nuevo\r\n\
            https://youtu.be/ZpLhNDKZGio\r\n";
        let list = parse(text, "file-name");
        assert_eq!(list.name, "Parranda Diciembre");
        assert_eq!(list.items.len(), 2);
        assert_eq!(
            list.items[0],
            ImportItem {
                target: "https://www.youtube.com/watch?v=l2_uuh5u_68".into(),
                artist: Some("Tony Camargo".into()),
                title: Some("El Año Viejo".into()),
                category: Some("Parranda Diciembre".into()),
            }
        );
        assert_eq!(
            list.items[1].artist.as_deref(),
            Some("Billo's Caracas Boys")
        );
    }

    #[test]
    fn group_title_and_extgrp_set_categories() {
        let text = "#EXTM3U\n\
            #EXTINF:-1 tvg-name=\"a,b\" group-title=\"Vallenato\",Song One\n\
            https://www.youtube.com/watch?v=aqz-KE-bpKQ\n\
            #EXTGRP:Cumbia\n\
            #EXTINF:100,Song Two\n\
            https://www.youtube.com/watch?v=dQw4w9WgXcQ\n";
        let list = parse(text, "Mix");
        assert_eq!(list.items[0].category.as_deref(), Some("Vallenato"));
        assert_eq!(list.items[0].title.as_deref(), Some("Song One"));
        assert_eq!(list.items[0].artist, None);
        assert_eq!(list.items[1].category.as_deref(), Some("Cumbia"));
    }

    #[test]
    fn plain_text_lists_accept_urls_ids_and_queries() {
        let text = "# my list\n\
            https://www.youtube.com/watch?v=aqz-KE-bpKQ\n\
            \n\
            l2_uuh5u_68\n\
            Guillermo Buitrago Ron de vinola\n\
            ytsearch1:Pastor López Traicionera\n";
        let list = parse(text, "list");
        let targets: Vec<_> = list.items.iter().map(|i| i.target.as_str()).collect();
        assert_eq!(
            targets,
            [
                "https://www.youtube.com/watch?v=aqz-KE-bpKQ",
                "https://www.youtube.com/watch?v=l2_uuh5u_68",
                "ytsearch1:Guillermo Buitrago Ron de vinola",
                "ytsearch1:Pastor López Traicionera",
            ]
        );
        assert!(list
            .items
            .iter()
            .all(|i| i.category.as_deref() == Some("list")));
    }

    #[test]
    fn local_file_entries_become_searches() {
        let text = "#EXTM3U\n\
            #EXTINF:200,Rodolfo Aicardi - Adonde Vas\n\
            Music/Rodolfo Aicardi - Adonde Vas.mp3\n\
            C:\\Música\\Los Hispanos - Cariñito.flac\n";
        let list = parse(text, "Local");
        assert_eq!(
            list.items[0].target,
            "ytsearch1:Rodolfo Aicardi - Adonde Vas"
        );
        assert_eq!(list.items[0].artist.as_deref(), Some("Rodolfo Aicardi"));
        assert_eq!(list.items[1].target, "ytsearch1:Los Hispanos - Cariñito");
    }

    #[test]
    fn words_shaped_like_ids_are_searches() {
        let list = parse("Traicionera\nabcdefghijk\n", "x");
        assert_eq!(list.items[1].target, "ytsearch1:abcdefghijk");
    }

    #[test]
    fn reads_files_and_names_lists_after_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Diciembre_Clasicos.m3u");
        fs::write(
            &path,
            "#EXTM3U\n#EXTINF:1,A - B\nhttps://youtu.be/aqz-KE-bpKQ\n",
        )
        .unwrap();
        let list = read(&path).unwrap();
        assert_eq!(list.name, "Diciembre Clasicos");
        assert_eq!(
            list.items[0].category.as_deref(),
            Some("Diciembre Clasicos")
        );
    }
}
