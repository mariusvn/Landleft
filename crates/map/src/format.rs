//! The text of a style: one statement per line, `//` before a comment, indentation as one likes.
//!
//! ```text
//! style Atlas
//! font Noto Sans | Segoe UI                      the first one that is there
//! background land $land                          what covers a world of land, and "background ocean" the other
//! colour sea #a9cfe0                             a colour of the palette, used as $sea or, lighter, $sea 40%
//!
//! group Roads                                    subject of the rules that follow
//!
//! rule secondary Secondary road                  identity (kept for ever), then the name shown
//!   for line highway=secondary,trunk & lanes=* | route=road
//!                                                point, line or area; "," between values, "*" any value but "no",
//!                                                "&" and, "|" or; "*" alone: any shape that no other rule knows
//!   zooms 9-20
//!   hidden                                       draws nothing, and keeps other rules from drawing it
//!   line $road, width 9:0.8 12:2.2 18:22m, dash 6 2, caps flat
//!   outline #d3b76d, width 0.8
//!   label name, size 14:11 18:14, colour $ink, halo #ffffff 85%, bold, zooms 14-20
//! ```
//!
//! A rule has at most one line of each effect: `fill`, `hatch`, `pattern`, `line`, `outline`, `shadow`, `centre`, `ticks`,
//! `symbols`, `arrows`, `shore`, `label`, `shield`, `icon`. What comes first is its colour, symbol or tag; then settings, in any
//! order, separated by commas. The types of the same names in `style` list the settings and what they are when left out.
//!
//! Sizes are in pixels, or in metres on the ground with an `m`; `zoom:size` gives several, and the zooms between are
//! interpolated. Text holding one of `, | & = "` goes between double quotes, where `\"` and `\\` stand for `"` and `\`.
//!
//! Rules are drawn in the order of the file, `natural=land` and `natural=sea` under all others. In each group, the last rule
//! that knows a shape draws it: a river that is also a border has a look from Water and one from Boundaries.
//!
//! Reading loses nothing but blank lines: a comment goes with the colour or the
//! rule that follows it, or that it is in.
//!
//! A file that leaves its world also holds the drawings of the world's own icons that it uses, see `StyleFile`:
//!
//! ```text
//! drawing my/castle
//! <svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100">
//!   <path fill="#7a4b2a" d="M10 90L10 30L30 30L30 90Z"/>
//! </svg>
//! end drawing
//! ```

use crate::icon::OWN;
use crate::style::*;
use i18n::tr;
use std::collections::HashSet;
use store::Geometry;

/// A line of a style that could not be used.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct StyleError {
    /// From 1.
    pub line: usize,
    pub message: String,
}

impl std::fmt::Display for StyleError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&tr!("line {line}: {message}", line = self.line, message = self.message))
    }
}

/// A value of an effect, as text.
pub(crate) trait Setting: Sized {
    fn read(text: &str) -> Result<Self, String>;
    fn write(&self) -> String;
}

/// The parts of a text between separators that are not inside quotes, without the spaces around them.
pub(crate) fn split(text: &str, separator: char) -> Vec<&str> {
    let (mut parts, mut start, mut quoted, mut escaped) = (Vec::new(), 0, false, false);
    for (at, character) in text.char_indices() {
        match character {
            _ if escaped => escaped = false,
            '\\' if quoted => escaped = true,
            '"' => quoted = !quoted,
            _ if character == separator && !quoted => {
                parts.push(text[start..at].trim());
                start = at + character.len_utf8();
            }
            _ => {}
        }
    }
    parts.push(text[start..].trim());
    parts
}

fn unquote(text: &str) -> Result<String, String> {
    let Some(inside) = text.strip_prefix('"') else {
        return if text.is_empty() { Err(tr!("something is missing").to_string()) } else { Ok(text.to_string()) };
    };
    let (mut plain, mut characters) = (String::new(), inside.chars());
    loop {
        match characters.next() {
            Some('"') if characters.as_str().is_empty() => return Ok(plain),
            Some('\\') => match characters.next() {
                Some('n') => plain.push('\n'),
                Some(character) => plain.push(character),
                None => {}
            },
            Some('"') | None => return Err(tr!("a quote is not closed, or something follows it").to_string()),
            Some(character) => plain.push(character),
        }
    }
}

fn quote(text: &str) -> String {
    if text.is_empty() || text != text.trim() || text.contains([',', '|', '&', '=', '"', '\n', '\r']) {
        format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\"").replace(['\n', '\r'], "\\n"))
    } else {
        text.to_string()
    }
}

fn read_number(text: &str) -> Result<f64, String> {
    text.parse().ok().filter(|number| (0.0..=100_000.0).contains(number)).ok_or_else(|| tr!("\"{text}\" is not a size, such as 2 or 0.5", text = text))
}

impl Setting for f64 {
    fn read(text: &str) -> Result<f64, String> {
        read_number(text)
    }

    fn write(&self) -> String {
        self.to_string()
    }
}

impl Setting for u8 {
    fn read(text: &str) -> Result<u8, String> {
        text.parse().map_err(|_| tr!("\"{text}\" is not a whole number", text = text))
    }

    fn write(&self) -> String {
        self.to_string()
    }
}

impl Setting for bool {
    fn read(text: &str) -> Result<bool, String> {
        if text.is_empty() { Ok(true) } else { Err(tr!("this word stands alone").to_string()) }
    }

    fn write(&self) -> String {
        String::new()
    }
}

impl Setting for String {
    fn read(text: &str) -> Result<String, String> {
        unquote(text)
    }

    fn write(&self) -> String {
        quote(self)
    }
}

/// Fonts.
impl Setting for Vec<String> {
    fn read(text: &str) -> Result<Vec<String>, String> {
        split(text, '|').into_iter().map(unquote).collect()
    }

    fn write(&self) -> String {
        self.iter().map(|font| quote(font)).collect::<Vec<_>>().join(" | ")
    }
}

/// Dashes.
impl Setting for Vec<f64> {
    fn read(text: &str) -> Result<Vec<f64>, String> {
        let dashes: Vec<f64> = text.split_whitespace().map(read_number).collect::<Result<_, _>>()?;
        if dashes.iter().sum::<f64>() > 0.0 { Ok(dashes) } else { Err(tr!("dashes are lengths, such as 6 2").to_string()) }
    }

    fn write(&self) -> String {
        self.iter().map(f64::to_string).collect::<Vec<_>>().join(" ")
    }
}

pub fn read_rgb(text: &str) -> Option<[u8; 3]> {
    let digits = text.strip_prefix('#').filter(|digits| digits.bytes().all(|digit| digit.is_ascii_hexdigit()))?;
    let digits = if digits.len() == 3 { digits.chars().flat_map(|digit| [digit, digit]).collect() } else { digits.to_string() };
    let number = u32::from_str_radix(&digits, 16).ok().filter(|_| digits.len() == 6)?;
    Some([(number >> 16) as u8, (number >> 8) as u8, number as u8])
}

pub fn write_rgb([r, g, b]: [u8; 3]) -> String {
    format!("#{r:02x}{g:02x}{b:02x}")
}

impl Setting for Colour {
    fn read(text: &str) -> Result<Colour, String> {
        let wrong = || tr!("\"{text}\" is not a colour, such as #a9cfe0, $sea or $sea 40%", text = text);
        let mut words = text.split_whitespace();
        let paint = words.next().ok_or_else(wrong)?;
        let paint = match paint.strip_prefix('$') {
            Some(name) => Paint::Named(name.to_string()),
            None => Paint::Exact(read_rgb(paint).ok_or_else(wrong)?),
        };
        let opacity = match words.next() {
            Some(percent) => percent.strip_suffix('%').and_then(|percent| percent.parse().ok()).filter(|percent| *percent <= 100).ok_or_else(wrong)?,
            None => 100,
        };
        if words.next().is_some() { Err(wrong()) } else { Ok(Colour { paint, opacity }) }
    }

    fn write(&self) -> String {
        let paint = match &self.paint {
            Paint::Named(name) => format!("${name}"),
            Paint::Exact(rgb) => write_rgb(*rgb),
        };
        if self.opacity == 100 { paint } else { format!("{paint} {}%", self.opacity) }
    }
}

impl Setting for Option<Colour> {
    fn read(text: &str) -> Result<Option<Colour>, String> {
        Colour::read(text).map(Some)
    }

    fn write(&self) -> String {
        self.as_ref().map(Colour::write).unwrap_or_default()
    }
}

impl Setting for Size {
    fn read(text: &str) -> Result<Size, String> {
        let value = |text: &str| match text.strip_suffix('m') {
            Some(metres) => Ok((read_number(metres)?, Unit::Metres)),
            None => Ok::<_, String>((read_number(text)?, Unit::Pixels)),
        };
        if !text.contains(':') {
            let (value, unit) = value(text)?;
            return Ok(Size(vec![Stop { zoom: 0, value, unit }]));
        }
        let stops: Vec<Stop> = text
            .split_whitespace()
            .map(|stop| {
                let (zoom, size) = stop.split_once(':').ok_or_else(|| tr!("\"{text}\" is not zoom:size, such as 14:4.5", text = stop))?;
                let (value, unit) = value(size)?;
                Ok(Stop { zoom: read_zoom(zoom)?, value, unit })
            })
            .collect::<Result<_, String>>()?;
        if stops.is_sorted_by(|a, b| a.zoom < b.zoom) { Ok(Size(stops)) } else { Err(tr!("zooms must go up").to_string()) }
    }

    fn write(&self) -> String {
        let value = |stop: &Stop| format!("{}{}", stop.value, if stop.unit == Unit::Metres { "m" } else { "" });
        match self.0.as_slice() {
            [only] => value(only),
            stops => stops.iter().map(|stop| format!("{}:{}", stop.zoom, value(stop))).collect::<Vec<_>>().join(" "),
        }
    }
}

impl Setting for Option<Caps> {
    fn read(text: &str) -> Result<Option<Caps>, String> {
        match text {
            "round" => Ok(Some(Caps::Round)),
            "flat" => Ok(Some(Caps::Flat)),
            "square" => Ok(Some(Caps::Square)),
            _ => Err(tr!("only {words}", words = "round, flat, square")),
        }
    }

    fn write(&self) -> String {
        self.map_or("", |caps| ["round", "flat", "square"][caps as usize]).to_string()
    }
}

impl Setting for Place {
    fn read(text: &str) -> Result<Place, String> {
        match text {
            "along" => Ok(Place::Along),
            "middle" => Ok(Place::Middle),
            _ => Err(tr!("only {words}", words = "along, middle")),
        }
    }

    fn write(&self) -> String {
        ["along", "middle"][*self as usize].to_string()
    }
}

fn read_zoom(text: &str) -> Result<u8, String> {
    text.trim().parse().ok().filter(|zoom| *zoom <= LAST_ZOOM).ok_or_else(|| tr!("\"{text}\" is not a zoom, from 0 to {last}", text = text, last = LAST_ZOOM))
}

impl Setting for Zooms {
    fn read(text: &str) -> Result<Zooms, String> {
        let (first, last) = text.split_once('-').unwrap_or((text, text));
        let zooms = Zooms { first: read_zoom(first)?, last: read_zoom(last)? };
        if zooms.first <= zooms.last { Ok(zooms) } else { Err(tr!("zooms must go up").to_string()) }
    }

    fn write(&self) -> String {
        format!("{}-{}", self.first, self.last)
    }
}

const GEOMETRIES: [(&str, Geometry); 3] = [("point", Geometry::Point), ("line", Geometry::Line), ("area", Geometry::Area)];

/// `highway=primary,trunk & lanes=*`; `*` alone gives no condition: any shape no other rule knows.
pub fn read_conditions(text: &str) -> Result<Vec<Condition>, String> {
    let condition = |text: &str| match split(text, '=').as_slice() {
        [key, values] => Ok(Condition { key: unquote(key)?, values: split(values, ',').into_iter().map(unquote).collect::<Result<_, _>>()? }),
        _ => Err(tr!("\"{text}\" is not a tag, such as highway=primary or building=*", text = text)),
    };
    if text.trim() == "*" { Ok(Vec::new()) } else { split(text, '&').into_iter().map(condition).collect() }
}

pub fn write_conditions(conditions: &[Condition]) -> String {
    let condition = |condition: &Condition| format!("{}={}", quote(&condition.key), condition.values.iter().map(|value| quote(value)).collect::<Vec<_>>().join(","));
    if conditions.is_empty() { "*".to_string() } else { conditions.iter().map(condition).collect::<Vec<_>>().join(" & ") }
}

fn read_selector(text: &str) -> Result<(Geometry, Vec<Vec<Condition>>), String> {
    let (geometry, conditions) = text.split_once(char::is_whitespace).unwrap_or((text, ""));
    let geometry = GEOMETRIES.iter().find(|known| known.0 == geometry).ok_or_else(|| tr!("after \"for\", only {words}", words = "point, line, area"))?.1;
    Ok((geometry, split(conditions, '|').into_iter().map(read_conditions).collect::<Result<_, String>>()?))
}

pub(crate) fn write_selector(rule: &Rule) -> String {
    let geometry = GEOMETRIES.iter().find(|known| known.1 == rule.geometry).map_or("", |known| known.0);
    format!("{geometry} {}", rule.any_of.iter().map(|conditions| write_conditions(conditions)).collect::<Vec<_>>().join(" | "))
}

pub(crate) fn one_line(text: &str) -> String {
    text.replace(['\n', '\r'], " ").trim().to_string()
}

/// A name the text can hold as one word.
pub fn is_word(text: &str) -> bool {
    !text.is_empty() && text.chars().all(|character| character.is_alphanumeric() || "-_".contains(character))
}

/// The names of the palette used in a line, outside quotes.
fn colours_used(line: &str) -> impl Iterator<Item = &str> {
    split(line, ',').into_iter().filter(|part| !part.contains('"')).flat_map(|part| part.split_whitespace()).filter_map(|word| word.strip_prefix('$'))
}

impl Style {
    /// Lines that cannot be used are left out and listed; a rule whose name or `for` is wrong is left out whole.
    pub fn parse(text: &str) -> (Style, Vec<StyleError>) {
        let mut style = Style::default();
        let mut rules: Vec<Rule> = Vec::new();
        let (mut errors, mut used, mut comments) = (Vec::new(), Vec::new(), Vec::new());
        let mut group = Group::InventedTags;
        // the rule being read, the line where it starts, and whether its `for` was read
        let mut open: Option<(Rule, usize, bool)> = None;
        // the lines of a rule that was refused are not wrong by themselves
        let mut skipping = false;
        let mut ids = HashSet::new();
        fn close(open: &mut Option<(Rule, usize, bool)>, rules: &mut Vec<Rule>, errors: &mut Vec<StyleError>) {
            match open.take() {
                Some((rule, _, true)) => rules.push(rule),
                Some((rule, line, false)) => errors.push(StyleError { line, message: tr!("the rule {id} does not say what it is for", id = rule.id) }),
                None => {}
            }
        }
        for (number, line) in text.lines().enumerate() {
            let (number, line) = (number + 1, line.trim().trim_start_matches('\u{feff}'));
            if line.is_empty() {
                continue;
            }
            if let Some(comment) = line.strip_prefix("//") {
                comments.push(comment.trim().to_string());
                continue;
            }
            let (word, rest) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
            let rest = rest.trim();
            let mut read = || -> Result<(), String> {
                if ["style", "font", "background", "colour", "group", "rule"].contains(&word) {
                    // comments written after the last line of a rule belong to what follows
                    close(&mut open, &mut rules, &mut errors);
                    skipping = false;
                }
                match word {
                    "style" => {
                        style.name = rest.to_string();
                        style.comments.append(&mut comments);
                    }
                    "font" => style.fonts = Setting::read(rest)?,
                    "background" => match rest.split_once(char::is_whitespace) {
                        Some(("land", colour)) => style.land = Colour::read(colour.trim())?,
                        Some(("ocean", colour)) => style.ocean = Colour::read(colour.trim())?,
                        _ => return Err(tr!("after \"background\", only {words}", words = "land, ocean")),
                    },
                    "colour" => {
                        let (name, rgb) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
                        let rgb = read_rgb(rgb.trim()).filter(|_| is_word(name)).ok_or_else(|| tr!("a colour has a name in one word and a value, such as sea #a9cfe0"))?;
                        if style.palette.iter().any(|swatch| swatch.name == name) {
                            return Err(tr!("there is already a colour named {name}", name = name));
                        }
                        style.palette.push(Swatch { name: name.to_string(), rgb, comments: std::mem::take(&mut comments) });
                    }
                    "group" => {
                        group = *Group::ALL.iter().find(|group| group.name() == rest).ok_or_else(|| tr!("only {words}", words = Group::ALL.map(Group::name).join(", ")))?;
                    }
                    "rule" => {
                        skipping = true;
                        let (id, name) = rest.split_once(char::is_whitespace).unwrap_or((rest, rest));
                        if !is_word(id) {
                            return Err(tr!("a rule has an identity in one word, then a name").to_string());
                        }
                        if !ids.insert(id.to_string()) {
                            return Err(tr!("there is already a rule {id}", id = id));
                        }
                        skipping = false;
                        let mut rule = Rule::new(id, name.trim(), group, Geometry::Point, Vec::new());
                        rule.comments.append(&mut comments);
                        open = Some((rule, number, false));
                    }
                    _ if skipping => {}
                    _ => {
                        let Some((rule, _, has_selector)) = &mut open else { return Err(tr!("\"{word}\" is only known inside a rule", word = word)) };
                        rule.comments.append(&mut comments);
                        match word {
                            "for" if *has_selector => return Err(tr!("given twice").to_string()),
                            "for" => match read_selector(rest) {
                                Ok(selector) => ((rule.geometry, rule.any_of), *has_selector) = (selector, true),
                                Err(problem) => {
                                    (open, skipping) = (None, true);
                                    return Err(problem);
                                }
                            },
                            "zooms" => rule.zooms = Setting::read(rest)?,
                            "hidden" => rule.hidden = Setting::read(rest)?,
                            _ => rule.read_effect(word, rest).unwrap_or_else(|| Err(tr!("\"{word}\" is not known", word = word)))?,
                        }
                    }
                }
                used.extend(colours_used(rest).map(|name| (number, name)));
                Ok(())
            };
            if let Err(message) = read() {
                errors.push(StyleError { line: number, message });
            }
        }
        close(&mut open, &mut rules, &mut errors);
        *style.rules_mut() = rules;
        style.last_comments = comments;
        // a colour may be named after the rules that use it
        errors.extend(
            used.into_iter()
                .filter(|(_, name)| !style.palette.iter().any(|swatch| swatch.name == *name))
                .map(|(line, name)| StyleError { line, message: tr!("no colour is named {name}", name = name) }),
        );
        errors.sort_by_key(|error| error.line);
        (style, errors)
    }
}

const DRAWING: &str = "drawing";
const END_OF_DRAWING: &str = "end drawing";

/// A style with the drawings it needs: how it leaves a world and comes into another one. In a world, they are kept once for all its styles.
#[derive(Clone, PartialEq, Debug)]
pub struct StyleFile {
    pub style: Style,
    /// Icons of the world, by name, as SVG files.
    pub drawings: Vec<(String, String)>,
}

impl StyleFile {
    /// As `Style::parse`. What is in a drawing is not looked at.
    pub fn parse(text: &str) -> (StyleFile, Vec<StyleError>) {
        let (mut of_style, mut drawings, mut errors) = (String::new(), Vec::new(), Vec::new());
        // the drawing being read, and the line where it starts
        let mut open: Option<(String, usize, Vec<&str>)> = None;
        for (number, line) in text.lines().enumerate() {
            let number = number + 1;
            if let Some((name, start, svg)) = &mut open {
                if line.trim() != END_OF_DRAWING {
                    svg.push(line);
                } else if !name.strip_prefix(OWN).is_some_and(is_word) {
                    errors.push(StyleError { line: *start, message: tr!("a drawing has a name such as {name}", name = "my/castle") });
                    open = None;
                } else {
                    drawings.push((std::mem::take(name), svg.join("\n").trim().to_string()));
                    open = None;
                }
            } else if let Some(name) = line.trim().strip_prefix(DRAWING).filter(|name| name.starts_with(char::is_whitespace)) {
                open = Some((name.trim().to_string(), number, Vec::new()));
            } else {
                of_style += line;
            }
            // the others keep their numbers
            of_style.push('\n');
        }
        if let Some((_, line, _)) = open {
            errors.push(StyleError { line, message: tr!("a drawing ends with a line \"{words}\"", words = END_OF_DRAWING) });
        }
        let (style, of_lines) = Style::parse(&of_style);
        errors.extend(of_lines);
        errors.sort_by_key(|error| error.line);
        (StyleFile { style, drawings }, errors)
    }
}

impl std::fmt::Display for StyleFile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.style)?;
        self.drawings.iter().try_for_each(|(name, svg)| write!(f, "\n{DRAWING} {name}\n{svg}\n{END_OF_DRAWING}\n"))
    }
}

/// The text of the style, which `parse` reads back to the same style.
impl std::fmt::Display for Style {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        fn write_comments(f: &mut std::fmt::Formatter<'_>, comments: &[String]) -> std::fmt::Result {
            comments.iter().try_for_each(|comment| writeln!(f, "{}", format!("// {}", one_line(comment)).trim_end()))
        }
        write_comments(f, &self.comments)?;
        writeln!(f, "style {}", one_line(&self.name))?;
        if !self.fonts.is_empty() {
            writeln!(f, "font {}", self.fonts.write())?;
        }
        writeln!(f, "background land {}\nbackground ocean {}\n", self.land.write(), self.ocean.write())?;
        for swatch in &self.palette {
            write_comments(f, &swatch.comments)?;
            writeln!(f, "colour {} {}", swatch.name, write_rgb(swatch.rgb))?;
        }
        let mut group = None;
        for rule in self.rules() {
            if group != Some(rule.group) {
                writeln!(f, "\ngroup {}", rule.group.name())?;
                group = Some(rule.group);
            }
            writeln!(f)?;
            write_comments(f, &rule.comments)?;
            writeln!(f, "rule {} {}\n  for {}", rule.id, one_line(&rule.name), write_selector(rule))?;
            if rule.zooms != Zooms::ALL {
                writeln!(f, "  zooms {}", rule.zooms.write())?;
            }
            if rule.hidden {
                writeln!(f, "  hidden")?;
            }
            for (word, text) in rule.effects() {
                writeln!(f, "  {word} {text}")?;
            }
        }
        if !self.last_comments.is_empty() {
            writeln!(f)?;
        }
        write_comments(f, &self.last_comments)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn built_in_styles_are_read_and_written_back() {
        for text in [include_str!("../styles/atlas.style"), include_str!("../styles/chart.style"), include_str!("../styles/night.style"), include_str!("../styles/unknown.style")] {
            let (style, errors) = Style::parse(text);
            assert!(errors.is_empty(), "{}: {}", style.name, errors.iter().map(StyleError::to_string).collect::<Vec<_>>().join("\n"));
            assert!(!style.rules().is_empty() && !style.name.is_empty());
            let written = style.to_string();
            assert_eq!(Style::parse(&written), (style.clone(), vec![]), "{}", style.name);
            assert_eq!(Style::parse(&written).0.to_string(), written);
            // what a comment says is still there
            let comments = |text: &str| text.lines().filter_map(|line| line.trim().strip_prefix("//").map(|comment| comment.trim().to_string())).filter(|comment| !comment.is_empty()).collect::<Vec<_>>();
            assert_eq!(comments(&written), comments(text));
            for swatch in &style.palette {
                assert!(text.contains(&format!("${}", swatch.name)), "{} is never used", swatch.name);
            }
        }
    }

    #[test]
    fn everything_a_rule_can_hold_is_written_back() {
        let text = "// head
style My style
font Noto Sans | \"A, B\"
background land #ffffff
background ocean $sea

// of the sea
colour sea #a9cfe0

group Invented tags

// about it
rule canal_street Canal street, wide = new
  for line highway=canal_street,\"a|b\" & \"odd,key\"=* | *
  zooms 3-17
  hidden
  fill $sea 50%
  hatch #112233, spacing 4, width 10:1 14:2m, angle 30, crossed
  pattern shape/tree, colour $sea, size 12, spacing 40
  line $sea, width 9:0.8 12:2.2 18:22, dash 6 2, caps square
  outline $sea 7%, width 1.5, dash 1 1
  shadow #000000, offset 14:0.5 18:3
  centre $sea, width 2, dash 3 3
  ticks $sea, length 7, width 2, spacing 9
  symbols shape/wave, colour $sea, size 9, spacing 10:20 14:30
  arrows $sea, size 9, spacing 99
  shore $sea, lines 6, spacing 4, width 2
  label name:fr, size 14:11 18:14, colour $sea, halo #ffffff 85%, halo-width 2, font Georgia, bold, italic, capitals, spacing 1, place middle, wrap 60, every 300, zooms 14-20
  shield ref, size 10, colour $sea, fill #000000, outline #ffffff, every 200, zooms 11-15
  icon my/icon, colour $sea, size 12, halo #ffffff, zooms 16-16

// tail
";
        let (style, errors) = Style::parse(text);
        assert_eq!(errors, []);
        assert_eq!(style.to_string(), text);
        assert_eq!(style.rules()[0].any_of.len(), 2);
        assert_eq!(style.rules()[0].any_of[0][1].key, "odd,key");
    }

    #[test]
    fn a_file_takes_its_drawings_along() {
        let text = "style S\nbackground land #ffffff\nbackground ocean #ffffff\n\n\ngroup Water\n\nrule a A\n  for point x=y\n  icon my/castle, size 9\n\n// tail\n\ndrawing my/castle\n<svg>\n\n  // not a comment\n  rule b\n</svg>\nend drawing\n\ndrawing my/é_2\n<svg/>\nend drawing\n";
        let (file, errors) = StyleFile::parse(text);
        assert_eq!((errors, file.to_string().as_str()), (vec![], text));
        assert_eq!(file.drawings, [("my/castle", "<svg>\n\n  // not a comment\n  rule b\n</svg>"), ("my/é_2", "<svg/>")].map(|(name, svg)| (name.to_string(), svg.to_string())));
        assert_eq!(file.style.own_icons().collect::<Vec<_>>(), ["my/castle"]);
        // a style of a world, and one without any, are the same text as before
        let style = Style::atlas();
        assert_eq!(StyleFile { style: style.clone(), drawings: vec![] }.to_string(), style.to_string());
        let lines = |text: &str| StyleFile::parse(text).1.iter().map(|error| error.line).collect::<Vec<_>>();
        assert_eq!(lines("style S\ndrawing castle\n<svg/>\nend drawing\nglow\ndrawing my/a\n<svg/>\nrule b"), [2, 5, 6]);
    }

    #[test]
    fn a_wrong_line_is_told_and_loses_only_itself() {
        let text = "style S
colour sea #12345
group Roads
rule a A
  for line highway=a
  line $lost, width 14:3 12:2
  outline #fff, thickness 3
  glow #fff
rule b
  for circle x=y
  line #fff
rule a Again
  for line x=y
rule c C
  line #000
rule d D
  for area building
rule e E
  for area building=*
  fill $lost
  zooms 30-31
blue";
        let (style, errors) = Style::parse(text);
        assert_eq!(style.rules().iter().map(|rule| rule.id.as_str()).collect::<Vec<_>>(), ["a", "e"]);
        assert!(style.rules()[1].fill.is_some() && style.rules()[1].zooms == Zooms::ALL);
        let told: Vec<(usize, &str)> = errors.iter().map(|error| (error.line, error.message.as_str())).collect();
        assert_eq!(
            told,
            [
                (2, "a colour has a name in one word and a value, such as sea #a9cfe0"),
                (6, "width: zooms must go up"),
                (7, "thickness: not known here, only: width, dash"),
                (8, "\"glow\" is not known"),
                (10, "after \"for\", only point, line, area"),
                (12, "there is already a rule a"),
                (14, "the rule c does not say what it is for"),
                (17, "\"building\" is not a tag, such as highway=primary or building=*"),
                (20, "no colour is named lost"),
                (21, "\"30\" is not a zoom, from 0 to 20"),
                (22, "\"blue\" is not known"),
            ]
        );
        assert_eq!(errors[0].to_string(), "line 2: a colour has a name in one word and a value, such as sea #a9cfe0");
    }

    #[test]
    fn nothing_makes_the_reader_panic() {
        let text = include_str!("../styles/atlas.style");
        // cut anywhere, on lines that mean something else
        for start in (0..text.len()).step_by(97).filter(|at| text.is_char_boundary(*at)) {
            let end = text.floor_char_boundary((start + 300).min(text.len()));
            Style::parse(&text[start..end]);
        }
        for odd in ["rule", "for", "colour", "rule x\nfor", "rule x\nfor line \"", "rule x\nfor line a=b\nline", "rule x\nfor line a=b\nline #é", "label \"\\", "background", "\u{feff}style A"] {
            Style::parse(odd);
        }
    }
}
