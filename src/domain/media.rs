//! Engine-independent media metadata.

/// Metadata of one downloadable video.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MediaInfo {
    pub id: String,
    pub title: String,
    pub uploader: Option<String>,
    pub channel: Option<String>,
    /// Music metadata when YouTube provides it (auto-generated "Topic" uploads).
    pub artist: Option<String>,
    pub track: Option<String>,
    pub duration: Option<u64>,
    pub upload_date: Option<String>,
    pub thumbnail: Option<String>,
    pub webpage_url: String,
    pub formats: Vec<Format>,
    /// Opaque backend payload (yt-dlp keeps its info JSON here to avoid a
    /// second extraction when downloading).
    pub raw: Option<std::sync::Arc<str>>,
}

/// One stream variant offered for a video.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Format {
    pub id: String,
    pub ext: String,
    pub height: Option<u32>,
    pub fps: Option<f64>,
    pub vcodec: Option<String>,
    pub acodec: Option<String>,
    pub bitrate_kbps: Option<f64>,
    pub filesize: Option<u64>,
    pub note: Option<String>,
}

impl Format {
    pub fn has_video(&self) -> bool {
        self.vcodec.as_deref().is_some_and(|c| c != "none")
    }

    pub fn has_audio(&self) -> bool {
        self.acodec.as_deref().is_some_and(|c| c != "none")
    }
}

/// A playlist or channel listing.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Collection {
    pub id: String,
    pub title: String,
    pub entries: Vec<Entry>,
}

/// A lightweight playlist entry (no stream data yet).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Entry {
    pub id: String,
    pub url: String,
    pub title: Option<String>,
    pub duration: Option<u64>,
}

/// Artist/title chosen for naming a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Credits {
    pub artist: String,
    pub title: String,
}

impl MediaInfo {
    /// Picks the best artist/title pair: explicit hints win, then YouTube's music
    /// metadata, then an "Artist - Title" video title, then the uploader.
    pub fn credits(&self, hint_artist: Option<&str>, hint_title: Option<&str>) -> Credits {
        let split = split_artist_title(&self.title);
        let artist = hint_artist
            .map(str::to_string)
            .or_else(|| self.artist.clone().map(|a| first_artist(&a)))
            .or_else(|| split.as_ref().map(|(a, _)| a.clone()))
            .or_else(|| self.uploader.clone().map(|u| strip_topic(&u)))
            .or_else(|| self.channel.clone().map(|c| strip_topic(&c)))
            .unwrap_or_else(|| "Unknown Artist".to_string());
        let title = hint_title
            .map(str::to_string)
            .or_else(|| self.track.clone())
            .or_else(|| split.map(|(_, t)| t))
            .unwrap_or_else(|| clean_title(&self.title));
        Credits { artist, title }
    }
}

/// Splits "Artist - Title (Official Video)" into ("Artist", "Title").
pub fn split_artist_title(raw: &str) -> Option<(String, String)> {
    let cleaned = clean_title(raw);
    for sep in [" - ", " – ", " — "] {
        if let Some((artist, title)) = cleaned.split_once(sep) {
            let (artist, title) = (artist.trim(), title.trim());
            if !artist.is_empty() && !title.is_empty() {
                return Some((artist.to_string(), title.to_string()));
            }
        }
    }
    None
}

/// Removes common noise from video titles: "| Label", "(Official Video)", "[HD]"...
pub fn clean_title(raw: &str) -> String {
    let mut title = raw.split(" | ").next().unwrap_or(raw).to_string();
    for (open, close) in [('(', ')'), ('[', ']')] {
        title = remove_noise_groups(&title, open, close);
    }
    title.split_whitespace().collect::<Vec<_>>().join(" ")
}

const NOISE: &[&str] = &[
    "official",
    "oficial",
    "video",
    "vídeo",
    "audio",
    "lyric",
    "letra",
    "hd",
    "4k",
    "visualizer",
    "remaster",
    "en vivo",
    "live",
];

fn remove_noise_groups(title: &str, open: char, close: char) -> String {
    let mut out = String::new();
    let mut rest = title;
    while let Some(start) = rest.find(open) {
        let Some(len) = rest[start..].find(close) else {
            break;
        };
        let group = &rest[start + 1..start + len];
        let lower = group.to_lowercase();
        out.push_str(&rest[..start]);
        if !NOISE.iter().any(|n| lower.contains(n)) {
            out.push_str(&rest[start..=start + len]);
        }
        rest = &rest[start + len + 1..];
    }
    out.push_str(rest);
    out
}

fn first_artist(artists: &str) -> String {
    artists
        .split(',')
        .next()
        .unwrap_or(artists)
        .trim()
        .to_string()
}

fn strip_topic(name: &str) -> String {
    name.strip_suffix(" - Topic").unwrap_or(name).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_common_music_titles() {
        assert_eq!(
            split_artist_title("Tony Camargo - El Año Viejo"),
            Some(("Tony Camargo".into(), "El Año Viejo".into()))
        );
        assert_eq!(
            split_artist_title(
                "Ron de Vinola - Guillermo Buitrago y sus Muchachos (Video Oficial) | Discos Fuentes"
            ),
            Some(("Ron de Vinola".into(), "Guillermo Buitrago y sus Muchachos".into()))
        );
        assert_eq!(split_artist_title("Big Buck Bunny 60fps 4K"), None);
    }

    #[test]
    fn cleans_noise_but_keeps_meaningful_groups() {
        assert_eq!(
            clean_title("Año Nuevo (Video Oficial) [HD] (feat. Someone)"),
            "Año Nuevo (feat. Someone)"
        );
        assert_eq!(clean_title("Song (Lyric Video) | Label"), "Song");
    }

    #[test]
    fn credits_precedence() {
        let info = MediaInfo {
            title: "Tony Camargo - El Año Viejo (Audio)".into(),
            uploader: Some("Discos Fuentes".into()),
            ..Default::default()
        };
        let c = info.credits(None, None);
        assert_eq!(
            (c.artist.as_str(), c.title.as_str()),
            ("Tony Camargo", "El Año Viejo")
        );

        let c = info.credits(Some("Hint Artist"), Some("Hint Title"));
        assert_eq!(
            (c.artist.as_str(), c.title.as_str()),
            ("Hint Artist", "Hint Title")
        );

        let music = MediaInfo {
            title: "El Año Viejo".into(),
            artist: Some("Tony Camargo, Others".into()),
            track: Some("El año viejo".into()),
            uploader: Some("Tony Camargo - Topic".into()),
            ..Default::default()
        };
        let c = music.credits(None, None);
        assert_eq!(
            (c.artist.as_str(), c.title.as_str()),
            ("Tony Camargo", "El año viejo")
        );

        let plain = MediaInfo {
            title: "Big Buck Bunny 60fps 4K - Official Blender Foundation Short Film".into(),
            uploader: Some("Blender".into()),
            ..Default::default()
        };
        // Non-music "A - B" titles round-trip through "{artist} - {title}".
        let c = plain.credits(None, None);
        assert_eq!(format!("{} - {}", c.artist, c.title), plain.title);

        let topic = MediaInfo {
            title: "Song".into(),
            uploader: Some("Band - Topic".into()),
            ..Default::default()
        };
        assert_eq!(topic.credits(None, None).artist, "Band");
    }
}
