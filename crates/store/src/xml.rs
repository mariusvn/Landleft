//! OpenStreetMap's XML, written for the server's answers and for files.

use crate::query::RevisionInfo;
use crate::types::*;
use crate::time;
use std::borrow::Cow;
use std::fmt::Write;

/// For XML and HTML, text or attribute. Line ends are written as numbers, or reading an attribute turns them into spaces;
/// characters that XML forbids are left out, or the editor refuses the whole download.
pub fn escaped(text: &str) -> Cow<'_, str> {
    let is_special = |c: char| matches!(c, '&' | '<' | '>' | '"' | '\'' | '\u{0}'..='\u{1f}' | '\u{fffe}' | '\u{ffff}');
    if !text.contains(is_special) {
        return Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len() + 16);
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            '\n' => out.push_str("&#10;"),
            '\r' => out.push_str("&#13;"),
            '\t' => out.push_str("&#9;"),
            c if is_special(c) => {}
            c => out.push(c),
        }
    }
    Cow::Owned(out)
}

/// Seven decimals: exactly what is stored.
pub struct Degrees(pub i32);

impl std::fmt::Display for Degrees {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (sign, value) = (if self.0 < 0 { "-" } else { "" }, self.0.unsigned_abs());
        write!(f, "{sign}{}.{:07}", value / 10_000_000, value % 10_000_000)
    }
}

/// Changeset, date and user of a revision, as attributes.
pub fn origin(info: &RevisionInfo) -> String {
    format!("changeset=\"{}\" timestamp=\"{}\" user=\"{}\" uid=\"{}\"", info.changeset, time::format(info.at), escaped(&info.user_name), info.user)
}

pub fn write_bounds(text: &mut String, area: Area) {
    let [min_lat, min_lon, max_lat, max_lon] = [area.min_lat, area.min_lon, area.max_lat, area.max_lon].map(Degrees);
    let _ = writeln!(text, "<bounds minlat=\"{min_lat}\" minlon=\"{min_lon}\" maxlat=\"{max_lat}\" maxlon=\"{max_lon}\"/>");
}

pub fn write_tags(text: &mut String, tags: &Tags) {
    for (key, value) in tags {
        let _ = writeln!(text, "<tag k=\"{}\" v=\"{}\"/>", escaped(key), escaped(value));
    }
}

/// `origin`: attributes that say who made this version, as `origin` gives.
pub fn write_object(text: &mut String, object: &Object, origin: &str) {
    let kind = object.kind().name();
    let _ = write!(text, "<{kind} id=\"{}\" visible=\"{}\" version=\"{}\" {origin}", object.id, object.visible, object.version);
    // a deleted node has a last place in the world file, but none for editors
    if let (Data::Node { lat, lon }, true) = (&object.data, object.visible) {
        let _ = write!(text, " lat=\"{}\" lon=\"{}\"", Degrees(*lat), Degrees(*lon));
    }
    let is_empty = object.tags.is_empty() && matches!(object.data, Data::Node { .. });
    if is_empty {
        text.push_str("/>\n");
        return;
    }
    text.push_str(">\n");
    match &object.data {
        Data::Node { .. } => {}
        Data::Way(nodes) => {
            for node in nodes {
                let _ = writeln!(text, "<nd ref=\"{node}\"/>");
            }
        }
        Data::Relation(members) => {
            for member in members {
                let _ = writeln!(text, "<member type=\"{}\" ref=\"{}\" role=\"{}\"/>", member.kind.name(), member.id, escaped(&member.role));
            }
        }
    }
    write_tags(text, &object.tags);
    let _ = writeln!(text, "</{kind}>");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coordinates_keep_seven_decimals() {
        for (value, text) in [(0, "0.0000000"), (-1, "-0.0000001"), (436_100_000, "43.6100000"), (-1_800_000_000, "-180.0000000")] {
            assert_eq!(Degrees(value).to_string(), text);
        }
    }

    #[test]
    fn text_survives_xml() {
        assert_eq!(escaped("Hôtel"), "Hôtel");
        assert_eq!(escaped("<a href='x'>\n&\u{1}\""), "&lt;a href=&#39;x&#39;&gt;&#10;&amp;&quot;");
    }
}
