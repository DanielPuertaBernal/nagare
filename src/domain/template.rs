//! Output filename templates such as `{artist} - {title}.{ext}` and safe filenames.

use std::collections::BTreeMap;
use std::path::PathBuf;

use thiserror::Error;

/// Placeholders a template may use.
pub const FIELDS: &[&str] = &[
    "title",
    "artist",
    "uploader",
    "channel",
    "id",
    "ext",
    "playlist",
    "playlist_index",
    "category",
    "upload_date",
    "year",
    "quality",
];

/// Longest file or folder name we emit, in bytes (most filesystems allow 255).
const MAX_COMPONENT_BYTES: usize = 180;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum TemplateError {
    #[error("unknown template field {{{0}}}; known fields: {fields}", fields = FIELDS.join(", "))]
    UnknownField(String),
    #[error("unclosed '{{' in template")]
    Unclosed,
    #[error("template is empty")]
    Empty,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Piece {
    Literal(String),
    Field(String),
}

/// A parsed output template. `/` separates sub-folders.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutputTemplate {
    components: Vec<Vec<Piece>>,
}

impl OutputTemplate {
    pub fn parse(template: &str) -> Result<Self, TemplateError> {
        let template = template.trim();
        if template.is_empty() {
            return Err(TemplateError::Empty);
        }
        let components = template
            .split(['/', '\\'])
            .filter(|c| !c.is_empty())
            .map(parse_component)
            .collect::<Result<Vec<_>, _>>()?;
        if components.is_empty() {
            return Err(TemplateError::Empty);
        }
        Ok(Self { components })
    }

    /// True when the template places the extension itself.
    pub fn has_ext(&self) -> bool {
        self.components
            .last()
            .is_some_and(|c| c.iter().any(|p| *p == Piece::Field("ext".into())))
    }

    /// Renders a relative path. Every field value is sanitized so it cannot
    /// create folders or invalid names; empty components are dropped.
    /// When the template has no `{ext}`, `.ext` is appended to the file name.
    pub fn render(&self, fields: &BTreeMap<&str, String>) -> PathBuf {
        let mut path = PathBuf::new();
        let last = self.components.len() - 1;
        for (i, component) in self.components.iter().enumerate() {
            let mut name = String::new();
            for piece in component {
                match piece {
                    Piece::Literal(text) => name.push_str(text),
                    Piece::Field(field) => {
                        let value = fields.get(field.as_str()).map(String::as_str).unwrap_or("");
                        name.push_str(&sanitize_component(value));
                    }
                }
            }
            if i == last && !self.has_ext() {
                if let Some(ext) = fields.get("ext").filter(|e| !e.is_empty()) {
                    name.push('.');
                    name.push_str(ext);
                }
            }
            let name = if i == last {
                finish_file_name(&name)
            } else {
                sanitize_component(&name)
            };
            if !name.is_empty() {
                path.push(name);
            }
        }
        path
    }
}

fn parse_component(component: &str) -> Result<Vec<Piece>, TemplateError> {
    let mut pieces = Vec::new();
    let mut rest = component;
    while let Some(start) = rest.find('{') {
        if start > 0 {
            pieces.push(Piece::Literal(rest[..start].to_string()));
        }
        let after = &rest[start + 1..];
        let end = after.find('}').ok_or(TemplateError::Unclosed)?;
        let field = after[..end].trim();
        if !FIELDS.contains(&field) {
            return Err(TemplateError::UnknownField(field.to_string()));
        }
        pieces.push(Piece::Field(field.to_string()));
        rest = &after[end + 1..];
    }
    if !rest.is_empty() {
        pieces.push(Piece::Literal(rest.to_string()));
    }
    Ok(pieces)
}

/// Makes `value` safe as a single file or folder name on Linux, macOS and Windows.
pub fn sanitize_component(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for c in value.chars() {
        let mapped = match c {
            '/' | '\\' | '|' => Some('-'),
            ':' => Some(' '),
            '*' | '?' | '"' | '<' | '>' => None,
            c if c.is_control() => None,
            c => Some(c),
        };
        if let Some(c) = mapped {
            if c.is_whitespace() {
                if !out.ends_with(' ') && !out.is_empty() {
                    out.push(' ');
                }
            } else {
                out.push(c);
            }
        }
    }
    let trimmed = out.trim_matches(|c: char| c == ' ' || c == '.');
    let mut name = truncate_bytes(trimmed, MAX_COMPONENT_BYTES).to_string();
    name = name.trim_end_matches([' ', '.']).to_string();
    if is_windows_reserved(&name) {
        name.push('_');
    }
    name
}

/// Cleans the final file name while keeping its extension intact.
fn finish_file_name(name: &str) -> String {
    match name.rsplit_once('.') {
        Some((stem, ext))
            if !stem.trim().is_empty()
                && !ext.is_empty()
                && ext.len() <= 5
                && !ext.contains(' ') =>
        {
            let stem = sanitize_component(stem);
            let stem = truncate_bytes(&stem, MAX_COMPONENT_BYTES - ext.len() - 1);
            format!("{}.{ext}", stem.trim_end_matches([' ', '.']))
        }
        _ => sanitize_component(name),
    }
}

fn truncate_bytes(s: &str, max: usize) -> &str {
    if s.len() <= max {
        return s;
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

fn is_windows_reserved(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or("").to_ascii_uppercase();
    matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || ((stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.len() == 4
            && stem.as_bytes()[3].is_ascii_digit())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fields(pairs: &[(&'static str, &str)]) -> BTreeMap<&'static str, String> {
        pairs.iter().map(|(k, v)| (*k, (*v).to_string())).collect()
    }

    #[test]
    fn renders_the_default_template() {
        let t = OutputTemplate::parse("{artist} - {title}.{ext}").unwrap();
        let path = t.render(&fields(&[
            ("artist", "Tony Camargo"),
            ("title", "El Año Viejo"),
            ("ext", "mp3"),
        ]));
        assert_eq!(path, PathBuf::from("Tony Camargo - El Año Viejo.mp3"));
    }

    #[test]
    fn appends_extension_when_template_has_none() {
        let t = OutputTemplate::parse("{title}").unwrap();
        assert!(!t.has_ext());
        let path = t.render(&fields(&[("title", "Song"), ("ext", "m4a")]));
        assert_eq!(path, PathBuf::from("Song.m4a"));
    }

    #[test]
    fn slashes_make_folders_but_values_cannot() {
        let t = OutputTemplate::parse("{uploader}/{title}.{ext}").unwrap();
        let path = t.render(&fields(&[
            ("uploader", "AC/DC"),
            ("title", "Back: In/Black?"),
            ("ext", "mp4"),
        ]));
        assert_eq!(path, PathBuf::from("AC-DC").join("Back In-Black.mp4"));
    }

    #[test]
    fn empty_fields_drop_empty_folders() {
        let t = OutputTemplate::parse("{playlist}/{title}.{ext}").unwrap();
        let path = t.render(&fields(&[("title", "Song"), ("ext", "mp3")]));
        assert_eq!(path, PathBuf::from("Song.mp3"));
    }

    #[test]
    fn rejects_unknown_fields_and_bad_syntax() {
        assert_eq!(
            OutputTemplate::parse("{nope}.{ext}"),
            Err(TemplateError::UnknownField("nope".into()))
        );
        assert_eq!(
            OutputTemplate::parse("{title"),
            Err(TemplateError::Unclosed)
        );
        assert_eq!(OutputTemplate::parse("  "), Err(TemplateError::Empty));
    }

    #[test]
    fn sanitizes_names_for_every_platform() {
        assert_eq!(sanitize_component("a<b>c:d\"e|f?g*h"), "abc de-fgh");
        assert_eq!(sanitize_component("  ..hidden.. "), "hidden");
        assert_eq!(sanitize_component("tab\tand\nnewline"), "tabandnewline");
        assert_eq!(sanitize_component("many    spaces"), "many spaces");
        assert_eq!(sanitize_component("CON"), "CON_");
        assert_eq!(sanitize_component("com1"), "com1_");
        assert_eq!(sanitize_component("Console"), "Console");
    }

    #[test]
    fn long_names_are_truncated_on_char_boundaries() {
        let long = "ñ".repeat(200);
        let name = sanitize_component(&long);
        assert!(name.len() <= MAX_COMPONENT_BYTES);
        assert!(name.chars().all(|c| c == 'ñ'));

        let t = OutputTemplate::parse("{title}.{ext}").unwrap();
        let path = t.render(&fields(&[("title", &"x".repeat(400)), ("ext", "opus")]));
        let file = path.to_str().unwrap();
        assert!(file.ends_with(".opus"));
        assert!(file.len() <= MAX_COMPONENT_BYTES);
    }
}
