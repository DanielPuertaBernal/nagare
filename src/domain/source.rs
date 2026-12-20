//! Classifies user input (URLs, ids, free text) into a download source.

use url::Url;

/// What a piece of user input points to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    /// A single YouTube video, identified by its 11-character id.
    Video { id: String },
    /// A YouTube playlist (`/playlist?list=...`).
    Playlist { id: String },
    /// A YouTube channel; `url` is normalized to a concrete tab (`/videos` by default).
    Channel { url: String },
    /// Free text to search on YouTube (first result is used).
    Search { query: String },
    /// Any other http(s) URL; passed through to the engine as-is.
    Other { url: String },
}

const YOUTUBE_HOSTS: &[&str] = &[
    "youtube.com",
    "www.youtube.com",
    "m.youtube.com",
    "music.youtube.com",
    "youtube-nocookie.com",
    "www.youtube-nocookie.com",
];

const CHANNEL_TABS: &[&str] = &[
    "videos",
    "shorts",
    "streams",
    "playlists",
    "releases",
    "podcasts",
    "featured",
];

impl Source {
    /// Classifies a CLI argument. Anything that is not a URL becomes a search query.
    pub fn parse(input: &str) -> Source {
        let input = input.trim();
        if let Some(source) = parse_url(input) {
            return source;
        }
        if let Some(query) = strip_search_prefix(input) {
            return Source::Search {
                query: query.trim().to_string(),
            };
        }
        Source::Search {
            query: input.to_string(),
        }
    }

    /// The string handed to the extractor engine.
    pub fn target(&self) -> String {
        match self {
            Source::Video { id } => watch_url(id),
            Source::Playlist { id } => format!("https://www.youtube.com/playlist?list={id}"),
            Source::Channel { url } | Source::Other { url } => url.clone(),
            Source::Search { query } => format!("ytsearch1:{query}"),
        }
    }

    /// Video id when it is known without contacting the network.
    pub fn video_id(&self) -> Option<&str> {
        match self {
            Source::Video { id } => Some(id),
            _ => None,
        }
    }

    /// True for sources that expand into several videos.
    pub fn is_collection(&self) -> bool {
        matches!(self, Source::Playlist { .. } | Source::Channel { .. })
    }
}

/// Canonical watch URL for a video id.
pub fn watch_url(id: &str) -> String {
    format!("https://www.youtube.com/watch?v={id}")
}

/// True when `s` has the shape of a YouTube video id (11 chars of `[A-Za-z0-9_-]`).
pub fn is_video_id(s: &str) -> bool {
    s.len() == 11
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

fn parse_url(input: &str) -> Option<Source> {
    let lower = input.to_ascii_lowercase();
    let candidate = if lower.starts_with("http://") || lower.starts_with("https://") {
        input.to_string()
    } else if looks_like_bare_youtube_url(&lower) {
        format!("https://{input}")
    } else {
        return None;
    };
    let url = Url::parse(&candidate).ok()?;
    let host = url.host_str()?.to_ascii_lowercase();

    if host == "youtu.be" || host == "www.youtu.be" {
        let id = url.path_segments()?.next()?.to_string();
        return Some(video_or_other(id, &url));
    }
    if !YOUTUBE_HOSTS.contains(&host.as_str()) {
        return Some(Source::Other {
            url: url.to_string(),
        });
    }

    let segments: Vec<&str> = url
        .path_segments()
        .map(|s| s.filter(|p| !p.is_empty()).collect())
        .unwrap_or_default();
    let query = |key: &str| {
        url.query_pairs()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.into_owned())
    };

    match segments.first().copied() {
        Some("watch") => {
            if let Some(id) = query("v") {
                return Some(video_or_other(id, &url));
            }
            query("list").map(|id| Source::Playlist { id })
        }
        Some("playlist") => query("list").map(|id| Source::Playlist { id }),
        Some("shorts" | "live" | "embed" | "v") => segments
            .get(1)
            .map(|id| video_or_other((*id).to_string(), &url)),
        Some(first) if first.starts_with('@') => Some(channel(&segments, 1)),
        Some("channel" | "c" | "user") => Some(channel(&segments, 2)),
        _ => Some(Source::Other {
            url: url.to_string(),
        }),
    }
}

/// Strips `ytsearch:` / `ytsearchN:` prefixes (only the first result is used).
fn strip_search_prefix(input: &str) -> Option<&str> {
    let rest = input.strip_prefix("ytsearch")?;
    let digits = rest.chars().take_while(char::is_ascii_digit).count();
    rest[digits..].strip_prefix(':')
}

fn looks_like_bare_youtube_url(lower: &str) -> bool {
    [
        "youtube.com/",
        "www.youtube.com/",
        "m.youtube.com/",
        "music.youtube.com/",
        "youtu.be/",
    ]
    .iter()
    .any(|p| lower.starts_with(p))
}

fn video_or_other(id: String, url: &Url) -> Source {
    if is_video_id(&id) {
        Source::Video { id }
    } else {
        Source::Other {
            url: url.to_string(),
        }
    }
}

/// Builds a channel source; `base_len` is how many segments identify the channel.
fn channel(segments: &[&str], base_len: usize) -> Source {
    let base = segments
        .iter()
        .take(base_len)
        .copied()
        .collect::<Vec<_>>()
        .join("/");
    let tab = segments
        .get(base_len)
        .filter(|t| CHANNEL_TABS.contains(t))
        .copied()
        .unwrap_or("videos");
    Source::Channel {
        url: format!("https://www.youtube.com/{base}/{tab}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn video(id: &str) -> Source {
        Source::Video { id: id.into() }
    }

    #[test]
    fn watch_urls_in_all_shapes() {
        for input in [
            "https://www.youtube.com/watch?v=aqz-KE-bpKQ",
            "https://youtube.com/watch?v=aqz-KE-bpKQ&t=42s",
            "https://m.youtube.com/watch?v=aqz-KE-bpKQ",
            "https://music.youtube.com/watch?v=aqz-KE-bpKQ&feature=share",
            "https://youtu.be/aqz-KE-bpKQ?si=abc",
            "https://www.youtube.com/shorts/aqz-KE-bpKQ",
            "https://www.youtube.com/live/aqz-KE-bpKQ",
            "https://www.youtube.com/embed/aqz-KE-bpKQ",
            "youtube.com/watch?v=aqz-KE-bpKQ",
            "youtu.be/aqz-KE-bpKQ",
        ] {
            assert_eq!(Source::parse(input), video("aqz-KE-bpKQ"), "{input}");
        }
    }

    #[test]
    fn watch_with_list_prefers_the_video() {
        let s = Source::parse("https://www.youtube.com/watch?v=aqz-KE-bpKQ&list=PL123");
        assert_eq!(s, video("aqz-KE-bpKQ"));
    }

    #[test]
    fn playlists() {
        let s = Source::parse("https://www.youtube.com/playlist?list=PLabc_DEF-123");
        assert_eq!(
            s,
            Source::Playlist {
                id: "PLabc_DEF-123".into()
            }
        );
        assert!(s.is_collection());
        assert_eq!(
            s.target(),
            "https://www.youtube.com/playlist?list=PLabc_DEF-123"
        );
        assert_eq!(
            Source::parse("https://www.youtube.com/watch?list=PLx"),
            Source::Playlist { id: "PLx".into() }
        );
    }

    #[test]
    fn channels_are_normalized_to_a_tab() {
        let cases = [
            (
                "https://www.youtube.com/@BlenderOfficial",
                "@BlenderOfficial/videos",
            ),
            (
                "https://www.youtube.com/@BlenderOfficial/featured",
                "@BlenderOfficial/featured",
            ),
            (
                "https://www.youtube.com/@BlenderOfficial/shorts",
                "@BlenderOfficial/shorts",
            ),
            (
                "https://www.youtube.com/@BlenderOfficial/about",
                "@BlenderOfficial/videos",
            ),
            (
                "https://www.youtube.com/channel/UCSMOQeBJ2RAnuFungnQOxLg",
                "channel/UCSMOQeBJ2RAnuFungnQOxLg/videos",
            ),
            (
                "https://www.youtube.com/c/BlenderFoundation/playlists",
                "c/BlenderFoundation/playlists",
            ),
            (
                "https://www.youtube.com/user/BlenderFoundation",
                "user/BlenderFoundation/videos",
            ),
        ];
        for (input, expected) in cases {
            let s = Source::parse(input);
            assert_eq!(
                s,
                Source::Channel {
                    url: format!("https://www.youtube.com/{expected}")
                },
                "{input}"
            );
            assert!(s.is_collection());
        }
    }

    #[test]
    fn free_text_is_a_search() {
        let s = Source::parse("  Tony Camargo El año viejo ");
        assert_eq!(
            s,
            Source::Search {
                query: "Tony Camargo El año viejo".into()
            }
        );
        assert_eq!(s.target(), "ytsearch1:Tony Camargo El año viejo");
        for input in ["ytsearch:lofi", "ytsearch1:lofi", "ytsearch5: lofi"] {
            assert_eq!(
                Source::parse(input),
                Source::Search {
                    query: "lofi".into()
                },
                "{input}"
            );
        }
    }

    #[test]
    fn other_sites_and_malformed_ids_pass_through() {
        assert_eq!(
            Source::parse("https://vimeo.com/123"),
            Source::Other {
                url: "https://vimeo.com/123".into()
            }
        );
        assert!(matches!(
            Source::parse("https://www.youtube.com/watch?v=short"),
            Source::Other { .. }
        ));
    }

    #[test]
    fn video_id_shape() {
        assert!(is_video_id("dQw4w9WgXcQ"));
        assert!(is_video_id("l2_uuh5u_68"));
        assert!(!is_video_id("too-short"));
        assert!(!is_video_id("has space!!"));
        assert_eq!(video("aqz-KE-bpKQ").video_id(), Some("aqz-KE-bpKQ"));
    }
}
