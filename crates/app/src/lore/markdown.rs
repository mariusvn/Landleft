//! Documents as they are read, and their Markdown as it is written.
//!
//! `egui_commonmark` draws them. A document is given to it in pieces, titles apart from what they are over: only the pieces that
//! show are drawn, and titles have their own letters. It lays words, links and bold letters beside each other as so many widgets, which
//! then do not stand on one line: so each paragraph, item or cell it is given is `$0$`, a formula, the only thing it lets others draw.
//! The words that are not understood here are left to it.

use egui::text::{LayoutJob, TextFormat};
use egui::text_selection::LabelSelectionState;
use egui::{pos2, vec2, Color32, FontId, Galley, OpenUrl, OutputCommand, Rect, Sense, Stroke, TextStyle, Ui};
use egui_commonmark::{CommonMarkCache, CommonMarkViewer};
use std::ops::Range;
use std::sync::Arc;
use ui::theme;

/// What the addresses of `[[links]]` start with.
pub const LORE_LINK: &str = "lore:";

/// Around what shows, drawn too: scrolling a little finds it there.
const AHEAD: f32 = 200.0;
const BEFORE_TITLE: f32 = 14.0;
const AFTER_TITLE: f32 = 4.0;
const AFTER_BLOCK: f32 = 8.0;
/// Bytes in which the end of a mark is looked for: with many signs that never end, looking further each time would freeze the window.
const LONGEST_MARK: usize = 1000;

/// A title, or what stands between two blank lines.
struct Block {
    /// 1 for the largest title; 0: not a title.
    level: usize,
    /// As it was written, without the signs of a title.
    source: String,
    /// For `egui_commonmark`.
    markdown: String,
    /// What the formulas of `markdown` stand for, by their numbers.
    runs: Arc<Vec<Run>>,
}

/// Words that follow each other on the same lines.
struct Run {
    pieces: Vec<Piece>,
    is_quoted: bool,
    /// Neither after the sign of an item, nor in a cell.
    has_own_line: bool,
}

struct Piece {
    text: String,
    look: Look,
    /// Its address.
    link: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Default)]
struct Look {
    is_strong: bool,
    is_slanted: bool,
    is_struck: bool,
    is_code: bool,
}

/// The marks of a fenced piece of code: its letter, and how many there are at least.
type Fence = (char, usize);

fn fence_of(line: &str) -> Option<Fence> {
    let line = line.trim_start();
    let mark = line.chars().next().filter(|c| matches!(c, '`' | '~'))?;
    let count = line.chars().take_while(|&c| c == mark).count();
    (count >= 3).then_some((mark, count))
}

/// Whether a line opens or closes the fence, or is inside.
fn follow_fence(fence: &mut Option<Fence>, line: &str) -> bool {
    match (*fence, fence_of(line)) {
        (Some((mark, count)), Some((other, others))) if mark == other && others >= count => *fence = None,
        (Some(_), _) => {}
        (None, None) => return false,
        (None, opened) => *fence = opened,
    }
    true
}

/// How many bytes the signs of a title take, with the space after them.
fn title_signs(line: &str) -> Option<usize> {
    let level = line.bytes().take_while(|&b| b == b'#').count();
    ((1..=6).contains(&level) && line[level..].starts_with(' ')).then_some(level + 1)
}

/// How many bytes the sign of an item of a list takes, with the space after it.
fn item_sign(line: &str) -> Option<usize> {
    if line.starts_with("- ") || line.starts_with("* ") || line.starts_with("+ ") {
        return Some(2);
    }
    let digits = line.bytes().take_while(u8::is_ascii_digit).count();
    let is_numbered = (1..=9).contains(&digits) && (line[digits..].starts_with(". ") || line[digits..].starts_with(") "));
    is_numbered.then_some(digits + 2)
}

/// `[name]: address`, which any piece may need.
fn is_definition(line: &str) -> bool {
    line.starts_with('[') && !line.starts_with("[^") && line.contains("]: ")
}

/// The words of a title, which must not be taken for the start of a list or of a quote.
fn title_words(line: &str) -> String {
    let words = line.trim();
    let words = Some(words.trim_end_matches('#')).filter(|words| words.ends_with(' ')).unwrap_or(words).trim_end();
    let digits = words.bytes().take_while(u8::is_ascii_digit).count();
    match item_sign(words) {
        Some(_) if digits > 0 => format!("{}\\{}", &words[..digits], &words[digits..]),
        None if !words.starts_with(['>', '#']) => words.into(),
        _ => format!("\\{words}"),
    }
}

fn blocks(text: &str) -> Vec<Block> {
    let definitions = text.lines().filter(|line| is_definition(line)).collect::<Vec<_>>().join("\n");
    let new = |level: usize, source: &str| {
        let (mut markdown, runs) = with_runs(source, !definitions.is_empty());
        if !definitions.is_empty() {
            markdown.push_str(&format!("\n\n{definitions}"));
        }
        Block { level, source: source.into(), markdown, runs: Arc::new(runs) }
    };
    let mut blocks: Vec<Block> = Vec::new();
    let end = |lines: &mut Vec<&str>, blocks: &mut Vec<Block>| {
        let source = std::mem::take(lines).join("\n");
        if !source.trim().is_empty() {
            blocks.push(new(0, source.trim_end()));
        }
    };
    let mut lines: Vec<&str> = Vec::new();
    let mut fence = None;
    let mut is_after_blank = false;
    for line in text.lines() {
        let was_in_fence = fence.is_some();
        let is_fenced = follow_fence(&mut fence, line);
        if !is_fenced && line.trim().is_empty() {
            lines.push("");
            is_after_blank = true;
            continue;
        }
        if !is_fenced && let Some(signs) = title_signs(line) {
            end(&mut lines, &mut blocks);
            blocks.push(new(signs - 1, &title_words(&line[signs..])));
            is_after_blank = false;
            continue;
        }
        if !is_fenced && is_definition(line) {
            continue;
        }
        // what is further right goes on with what comes before, and so do the items of a list
        let goes_on = was_in_fence || line.starts_with([' ', '\t']) || item_sign(line).is_some() && lines.first().is_some_and(|first| item_sign(first).is_some());
        if is_after_blank && !goes_on {
            end(&mut lines, &mut blocks);
        }
        lines.push(line);
        is_after_blank = false;
    }
    end(&mut lines, &mut blocks);
    blocks
}

/// What comes before the words of a line, in bytes.
struct Signs {
    /// Where the words start.
    end: usize,
    /// How many `>`.
    quotes: usize,
    /// Where what is in the item starts, if there is one: before the box to tick.
    item: Option<usize>,
}

fn signs_before(line: &str) -> Signs {
    let mut signs = Signs { end: 0, quotes: 0, item: None };
    loop {
        signs.end = line.len() - line[signs.end..].trim_start_matches([' ', '\t']).len();
        let rest = &line[signs.end..];
        if rest.starts_with('>') {
            signs.end += 1;
            signs.quotes += 1;
        } else if let Some(sign) = item_sign(rest).filter(|_| signs.item.is_none() && !is_line(rest)) {
            signs.end += sign;
            signs.item = Some(signs.end);
            if ["[ ] ", "[x] ", "[X] "].iter().any(|tick| line[signs.end..].starts_with(tick)) {
                signs.end += 4;
            }
        } else {
            return signs;
        }
    }
}

/// Only signs: a line across, or the one under a title.
fn is_line(words: &str) -> bool {
    words.starts_with(['-', '*', '_', '=']) && words.chars().all(|c| c == ' ' || words.starts_with(c))
}

/// What is under the first row of a table: `|---|:--|`.
fn is_under_header(words: &str) -> bool {
    words.contains('|') && words.contains('-') && words.chars().all(|c| matches!(c, '|' | '-' | ':' | ' '))
}

fn is_table_header(words: &str, next: Option<&&str>) -> bool {
    words.contains('|') && next.is_some_and(|next| is_under_header(&next[signs_before(next).end..]))
}

fn cells(row: &str) -> Vec<&str> {
    let mut is_escaped = false;
    let is_end = |c: char| {
        let is_end = c == '|' && !is_escaped;
        is_escaped = c == '\\' && !is_escaped;
        is_end
    };
    row.split(is_end).collect()
}

/// The Markdown for `egui_commonmark`, and the runs that its formulas stand for. Whatever is not words stays as it was written.
fn with_runs(source: &str, has_definitions: bool) -> (String, Vec<Run>) {
    let left_to_it = || (prepared(source), Vec::new());
    let lines: Vec<&str> = source.lines().collect();
    let mut out = String::with_capacity(source.len() + 16);
    let mut runs: Vec<Run> = Vec::new();
    // `written`: the same words, with their ends of lines
    let mut put = |out: &mut String, words: &str, written: &str, is_quoted: bool, has_own_line: bool| {
        let mut pieces = Vec::new();
        // between brackets, it may be the name of an address given elsewhere
        let is_understood = !(has_definitions && words.contains('[')) && read(words, Look::default(), None, &mut pieces);
        if is_understood && !pieces.is_empty() {
            out.push_str(&format!("${}$", runs.len()));
            runs.push(Run { pieces, is_quoted, has_own_line });
        } else {
            out.push_str(&prepared(written));
        }
    };
    let mut fence = None;
    let mut is_in_table = false;
    let mut is_after_blank = true;
    // where what is in the last item starts
    let mut item_start = 0;
    let mut at = 0;
    while at < lines.len() {
        let (first, line) = (at, lines[at]);
        at += 1;
        let is_fenced = follow_fence(&mut fence, line);
        let signs = signs_before(line);
        let words = &line[signs.end..];
        let indent: usize = line.chars().map_while(|c| if c == ' ' { Some(1_usize) } else { (c == '\t').then_some(4) }).sum();
        // a formula would be read as it is written there
        let is_code = is_after_blank && indent >= item_start + 4;
        if is_fenced || is_code || words.trim().is_empty() || is_line(words) || is_under_header(words) {
            out.push_str(line);
            out.push('\n');
            is_after_blank = !is_fenced && (is_code || words.trim().is_empty());
            is_in_table &= !is_after_blank;
            continue;
        }
        let is_code_inside = fence_of(words).is_some() || (signs.quotes > 0 || signs.item.is_some()) && line[..signs.end].ends_with("     ");
        let is_alert = signs.quotes > 0 && words.starts_with("[!");
        if is_code_inside || is_alert || words.starts_with(['<', ':']) {
            return left_to_it();
        }
        is_after_blank = false;
        is_in_table = is_in_table && signs.item.is_none() || is_table_header(words, lines.get(at));
        out.push_str(&line[..signs.end]);
        if is_in_table {
            for (number, cell) in cells(words).into_iter().enumerate() {
                if number > 0 {
                    out.push('|');
                }
                if cell.trim().is_empty() {
                    out.push_str(cell);
                    continue;
                }
                out.push(' ');
                put(&mut out, &cell.trim().replace("\\|", "|"), cell.trim(), signs.quotes > 0, false);
                out.push(' ');
            }
            out.push('\n');
            continue;
        }
        item_start = signs.item.unwrap_or(item_start);
        let mut joined = String::from(words);
        while let Some(&next) = lines.get(at) {
            let next_signs = signs_before(next);
            let next_words = &next[next_signs.end..];
            let is_other = next_signs.item.is_some() || next_signs.quotes > signs.quotes || is_line(next_words) || next_words.starts_with(':') || fence_of(next_words).is_some();
            if next_words.trim().is_empty() || is_other || is_table_header(next_words, lines.get(at + 1)) {
                break;
            }
            // two spaces or a `\` at the end of a line start a new one
            let is_cut = joined.ends_with("  ") || joined.ends_with('\\');
            joined.truncate(joined.trim_end_matches([' ', '\\']).len());
            joined.push(if is_cut { '\n' } else { ' ' });
            joined.push_str(next_words);
            at += 1;
        }
        let mut written = String::from(words);
        for next in &lines[first + 1..at] {
            written.push('\n');
            written.push_str(next);
        }
        put(&mut out, joined.trim_end(), &written, signs.quotes > 0, signs.item.is_none());
        out.push('\n');
    }
    out.truncate(out.trim_end_matches('\n').len());
    (out, runs)
}

fn near(text: &str) -> &str {
    &text[..text.floor_char_boundary(LONGEST_MARK)]
}

/// The words between two signs, as in `*slanted*`, `_slanted_` and `~~struck~~`, when they can mean nothing else. `before`: the letter
/// before them.
fn between<'t>(text: &'t str, sign: &str, before: Option<char>) -> Option<&'t str> {
    let inside = text.strip_prefix(sign)?;
    let inside = &inside[..near(inside).find(sign)?];
    let after = text[inside.len() + 2 * sign.len()..].chars().next();
    let is_apart = |letter: Option<char>| letter.is_none_or(|letter| !letter.is_alphanumeric() && !sign.starts_with(letter));
    let holds = !inside.is_empty() && !inside.starts_with(char::is_whitespace) && !inside.ends_with(char::is_whitespace);
    (holds && is_apart(before) && is_apart(after)).then_some(inside)
}

fn add_piece(pieces: &mut Vec<Piece>, text: &str, look: Look, link: Option<&str>) {
    match pieces.last_mut() {
        _ if text.is_empty() => {}
        Some(last) if last.look == look && last.link.as_deref() == link => last.text.push_str(text),
        _ => pieces.push(Piece { text: text.into(), look, link: link.map(str::to_string) }),
    }
}

/// Cuts words where their look changes. False: there is something in them that only `egui_commonmark` knows.
fn read(text: &str, look: Look, link: Option<&str>, pieces: &mut Vec<Piece>) -> bool {
    let mut at = 0;
    while at < text.len() {
        let rest = &text[at..];
        if let Some(mark) = mark(rest) {
            let is_understood = match mark {
                Mark::Escaped(all) => {
                    let letter = &all[1..];
                    add_piece(pieces, if letter.starts_with(|c: char| c.is_ascii_punctuation()) { letter } else { all }, look, link);
                    true
                }
                Mark::Code(all) => {
                    let inside = all.trim_matches('`');
                    let bare = inside.strip_prefix(' ').and_then(|inside| inside.strip_suffix(' ')).filter(|bare| !bare.trim().is_empty());
                    add_piece(pieces, bare.unwrap_or(inside), Look { is_code: true, ..look }, link);
                    true
                }
                Mark::Lore(name) => {
                    add_piece(pieces, name.trim(), look, Some(&format!("{LORE_LINK}{}", name.trim())));
                    link.is_none()
                }
                Mark::Bold(words) => read(words, Look { is_strong: true, ..look }, link, pieces),
                Mark::Link(all) => {
                    let words = &all[1..all.find("](").unwrap_or(1)];
                    let address = &all[words.len() + 3..all.len() - 1];
                    let is_plain = !address.is_empty() && !address.contains(|c: char| c.is_whitespace() || matches!(c, '\\' | '(' | '<' | '&'));
                    is_plain && link.is_none() && read(words, look, Some(address), pieces)
                }
            };
            if !is_understood {
                return false;
            }
            at += mark.length();
            continue;
        }
        let before = text[..at].chars().next_back();
        let slanted = between(rest, "*", before).or_else(|| between(rest, "_", before));
        let changed = slanted.map(|words| (words, 1, Look { is_slanted: true, ..look }));
        if let Some((words, sign, changed)) = changed.or_else(|| Some((between(rest, "~~", before)?, 2, Look { is_struck: true, ..look }))) {
            if !read(words, changed, link, pieces) {
                return false;
            }
            at += words.len() + 2 * sign;
            continue;
        }
        let letter = rest.chars().next().unwrap_or_default();
        let after = rest[letter.len_utf8()..].chars().next();
        let is_alone = before.is_none_or(char::is_whitespace) && after.is_none_or(char::is_whitespace);
        let is_ordinary = match letter {
            '*' => is_alone,
            '_' => is_alone || [before, after].into_iter().all(|other| other.is_some_and(char::is_alphanumeric)),
            '~' => !near(&rest[1..]).contains('~'),
            '<' => !after.is_some_and(|after| after.is_ascii_alphabetic() || matches!(after, '/' | '!' | '?')),
            '&' => !after.is_some_and(|after| after.is_ascii_alphanumeric() || after == '#') || !near(rest).contains(';'),
            '[' => after != Some('^') && !near(rest).contains("]("),
            _ => true,
        };
        if !is_ordinary {
            return false;
        }
        // a picture is a link to it
        if letter != '!' || after != Some('[') {
            add_piece(pieces, &rest[..letter.len_utf8()], look, link);
        }
        at += letter.len_utf8();
    }
    true
}

/// What `egui_commonmark` draws by itself: `[[Old Bridge]]` becomes a link, a picture a link to it, and a `$` is only a `$`.
fn prepared(markdown: &str) -> String {
    let mut out = String::with_capacity(markdown.len() + 16);
    let mut fence = None;
    let mut plain = String::new();
    for line in markdown.split_inclusive('\n') {
        if follow_fence(&mut fence, line) {
            prepare(&std::mem::take(&mut plain), &mut out);
            out.push_str(line);
        } else {
            plain.push_str(line);
        }
    }
    prepare(&plain, &mut out);
    out
}

/// A piece of a line that means something, found at the start of a text.
enum Mark<'t> {
    /// A letter that a `\` makes ordinary, both.
    Escaped(&'t str),
    /// With its signs.
    Code(&'t str),
    /// The name, without its brackets.
    Lore(&'t str),
    /// The words, without their stars.
    Bold(&'t str),
    /// `[words](address)`, all of it.
    Link(&'t str),
}

impl Mark<'_> {
    /// In bytes, with its signs.
    fn length(&self) -> usize {
        match self {
            Mark::Escaped(all) | Mark::Code(all) | Mark::Link(all) => all.len(),
            Mark::Lore(inside) | Mark::Bold(inside) => inside.len() + 4,
        }
    }
}

fn mark(text: &str) -> Option<Mark<'_>> {
    let text = near(text);
    match text.as_bytes().first()? {
        b'\\' => text.chars().nth(1).map(|next| Mark::Escaped(&text[..1 + next.len_utf8()])),
        b'`' => {
            let signs = text.bytes().take_while(|&b| b == b'`').count();
            let mut at = signs;
            while let Some(found) = text[at..].find('`') {
                let start = at + found;
                let count = text[start..].bytes().take_while(|&b| b == b'`').count();
                if count == signs {
                    return Some(Mark::Code(&text[..start + count]));
                }
                at = start + count;
            }
            None
        }
        b'[' if text.starts_with("[[") => {
            let name = &text[2..2 + text[2..].find("]]")?];
            (!name.trim().is_empty() && !name.contains(['\n', '[', ']', '<', '>'])).then_some(Mark::Lore(name))
        }
        b'[' => {
            let words = text.find("](").filter(|&end| !text[1..end].contains(['[', ']', '\n']))?;
            let end = words + text[words..].find([')', '\n'])?;
            text[end..].starts_with(')').then_some(Mark::Link(&text[..=end]))
        }
        b'*' if text.starts_with("**") => {
            let words = &text[2..2 + text[2..].find("**")?];
            (!words.is_empty() && !words.starts_with(char::is_whitespace) && !words.ends_with(char::is_whitespace) && !words.contains("\n\n")).then_some(Mark::Bold(words))
        }
        _ => None,
    }
}

fn prepare(text: &str, out: &mut String) {
    let mut at = 0;
    while at < text.len() {
        let rest = &text[at..];
        if let Some(mark) = mark(rest) {
            match mark {
                Mark::Lore(name) => {
                    out.push('[');
                    for letter in name.trim().chars() {
                        if "\\`*_[]$<>&|".contains(letter) {
                            out.push('\\');
                        }
                        out.push(letter);
                    }
                    out.push_str(&format!("](<{LORE_LINK}{}>)", name.trim()));
                }
                Mark::Bold(words) => {
                    out.push_str("**");
                    prepare(words, out);
                    out.push_str("**");
                }
                Mark::Link(link) => out.push_str(&link.replace('$', "\\$")),
                Mark::Escaped(all) | Mark::Code(all) => out.push_str(all),
            }
            at += mark.length();
            continue;
        }
        let letter = rest.chars().next().unwrap_or_default();
        match letter {
            '$' => out.push_str("\\$"),
            '!' if rest[1..].starts_with('[') => {}
            _ => out.push(letter),
        }
        at += letter.len_utf8();
    }
}

/// A document that is read. It is only looked at again when its text changes.
#[derive(Default)]
pub struct Reader {
    text: String,
    blocks: Vec<Block>,
    /// Those that were drawn.
    heights: Vec<Option<f32>>,
    /// The width and the size of the letters these heights are for.
    drawn_for: (f32, f32),
    cache: CommonMarkCache,
}

impl Reader {
    fn follow(&mut self, text: &str) {
        if self.text == text {
            return;
        }
        self.text = text.into();
        let (before, heights) = (std::mem::replace(&mut self.blocks, blocks(text)), std::mem::take(&mut self.heights));
        // while somebody writes in the middle, what is before and after stays as it is
        let is_same = |(a, b): &(&Block, &Block)| a.level == b.level && a.source == b.source;
        let same = before.iter().zip(&self.blocks).take_while(is_same).count();
        let same_end = before[same..].iter().rev().zip(self.blocks[same..].iter().rev()).take_while(is_same).count();
        self.heights = heights[..same].to_vec();
        self.heights.resize(self.blocks.len() - same_end, None);
        self.heights.extend_from_slice(&heights[heights.len() - same_end..]);
    }

    /// `size`: of the letters. Returns the address of a link that was clicked.
    pub fn show(&mut self, ui: &mut Ui, text: &str, size: f32) -> Option<String> {
        self.follow(text);
        let width = ui.available_width();
        if self.drawn_for != (width, size) {
            self.drawn_for = (width, size);
            self.heights.fill(None);
        }
        let shown = ui.clip_rect().y_range().expand(AHEAD);
        ui.scope(|ui| {
            // the second one is the height of the rows of a table
            (ui.spacing_mut().item_spacing, ui.spacing_mut().interact_size.y) = (vec2(0.0, 0.0), line_height(size));
            let style = ui.style_mut();
            style.text_styles.insert(TextStyle::Body, FontId::proportional(size));
            style.text_styles.insert(TextStyle::Heading, theme::semibold(title_size(1, size)));
            style.text_styles.insert(TextStyle::Monospace, FontId::monospace(size - 0.5));
            style.visuals.weak_text_color = Some(theme::WEAK);
            // the marks of lists, and what is bold in the words left to `egui_commonmark`
            style.visuals.widgets.active.fg_stroke.color = theme::SEL_TEXT;
            for (at, block) in self.blocks.iter().enumerate() {
                if at > 0 {
                    ui.add_space(if block.level > 0 { BEFORE_TITLE } else if self.blocks[at - 1].level > 0 { AFTER_TITLE } else { AFTER_BLOCK });
                }
                let top = ui.cursor().top();
                let height = self.heights[at].unwrap_or_else(|| guessed_height(block, width, size));
                if top + height < shown.min || top > shown.max {
                    ui.add_space(height);
                    continue;
                }
                let drawn = ui.push_id(at, |ui| draw(ui, &mut self.cache, block, size)).response.rect.height();
                self.heights[at] = Some(drawn);
            }
        });
        let mut link = None;
        ui.ctx().output_mut(|output| {
            output.commands.retain(|command| {
                let OutputCommand::OpenUrl(open) = command else { return true };
                link = Some(open.url.clone());
                false
            });
        });
        link
    }
}

fn title_size(level: usize, size: f32) -> f32 {
    let for_twelve = if level == 1 { 17.0 } else if level == 2 { 14.0 } else { 12.5 };
    (size * for_twelve / 12.0).round()
}

fn line_height(size: f32) -> f32 {
    (size * 1.5).round()
}

/// Close enough for the scroll bar, until it is drawn.
fn guessed_height(block: &Block, width: f32, size: f32) -> f32 {
    let letters_in_a_line = (width / (size * 0.5)).max(1.0);
    block.source.lines().map(|line| (line.len() as f32 / letters_in_a_line).ceil().max(1.0)).sum::<f32>() * line_height(size)
}

fn draw(ui: &mut Ui, cache: &mut CommonMarkCache, block: &Block, size: f32) {
    ui.spacing_mut().item_spacing.y = 2.0;
    let is_title = block.level > 0;
    let size = if is_title { title_size(block.level, size) } else { size };
    if is_title {
        let style = ui.style_mut();
        style.text_styles.insert(TextStyle::Body, theme::semibold(size));
        style.visuals.widgets.noninteractive.fg_stroke.color = theme::SEL_TEXT;
    }
    let runs = block.runs.clone();
    let draw_formula = move |ui: &mut Ui, number: &str, _is_inline: bool| {
        if let Some(run) = number.parse::<usize>().ok().and_then(|number| runs.get(number)) {
            draw_run(ui, run, size, is_title);
        }
    };
    CommonMarkViewer::new().render_math_fn(Some(&draw_formula)).show(ui, cache, &block.markdown);
}

/// All in one text. What makes its links is found by where their letters are.
fn draw_run(ui: &mut Ui, run: &Run, size: f32, is_title: bool) {
    // a cell is as wide as its words
    let is_in_cell = !ui.layout().main_wrap();
    if run.has_own_line && ui.cursor().left() > ui.max_rect().left() + 1.0 {
        ui.end_row();
    }
    let mut job = LayoutJob::default();
    job.wrap.max_width = if is_in_cell { f32::INFINITY } else { ui.available_size_before_wrap().x };
    let mut links: Vec<(Range<usize>, &str)> = Vec::new();
    let mut letters = 0;
    for piece in &run.pieces {
        let look = piece.look;
        let color = if piece.link.is_some() {
            theme::LINK
        } else if is_title || look.is_strong {
            theme::SEL_TEXT
        } else if run.is_quoted {
            theme::WEAK
        } else {
            theme::TEXT
        };
        let format = TextFormat {
            font_id: if look.is_code { FontId::monospace(size - 0.5) } else if is_title || look.is_strong { theme::semibold(size) } else { FontId::proportional(size) },
            color,
            background: if look.is_code { ui.visuals().code_bg_color } else { Color32::TRANSPARENT },
            italics: look.is_slanted,
            strikethrough: if look.is_struck { Stroke::new(1.0_f32, color) } else { Stroke::NONE },
            line_height: (!is_title && !is_in_cell).then(|| line_height(size)),
            ..Default::default()
        };
        job.append(&piece.text, 0.0, format);
        let first = letters;
        letters += piece.text.chars().count();
        if let Some(address) = &piece.link {
            links.push((first..letters, address.as_str()));
        }
    }
    let galley = ui.fonts_mut(|fonts| fonts.layout_job(job));
    // it can be selected like a label, and like one does not take the keyboard
    let sense = Sense::CLICK | Sense::DRAG;
    let (rect, response) = if is_in_cell {
        ui.allocate_exact_size(galley.size(), sense)
    } else {
        // from the top of the line, where the mark of an item is
        let rect = Rect::from_min_size(ui.cursor().min, galley.size());
        (rect, ui.allocate_rect(rect, sense))
    };
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, galley.text()));
    LabelSelectionState::label_text_selection(ui, &response, rect.min, galley.clone(), theme::TEXT, Stroke::NONE);
    for (at, (letters, address)) in links.into_iter().enumerate() {
        let places: Vec<Rect> = places_of(&galley, letters).into_iter().map(|place| place.translate(rect.min.to_vec2())).collect();
        let parts: Vec<egui::Response> = places.iter().enumerate().map(|(part, &place)| ui.interact(place, response.id.with((at, part)), Sense::click())).collect();
        if parts.iter().any(|part| part.hovered() || part.has_focus()) {
            for place in &places {
                ui.painter().hline(place.x_range(), place.top() + (size * 1.25).round() - 0.5, Stroke::new(1.0_f32, theme::LINK));
            }
        }
        for part in &parts {
            part.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Link, true, address.strip_prefix(LORE_LINK).unwrap_or(address)));
            if part.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            if part.clicked() {
                ui.ctx().open_url(OpenUrl::same_tab(address));
            }
        }
    }
}

/// Where some letters of a text are, on each of its lines.
fn places_of(galley: &Galley, letters: Range<usize>) -> Vec<Rect> {
    let mut places = Vec::new();
    let mut first = 0;
    for row in &galley.rows {
        let end = first + row.glyphs.len();
        let (from, to) = (letters.start.clamp(first, end) - first, letters.end.clamp(first, end) - first);
        if from < to {
            let (start, last) = (row.glyphs[from].pos.x, &row.glyphs[to - 1]);
            places.push(Rect::from_min_max(pos2(row.pos.x + start, row.rect().top()), pos2(row.pos.x + last.pos.x + last.advance_width, row.rect().bottom())));
        }
        first += row.char_count_including_newline();
    }
    places
}

// ---------------- as it is written ----------------

/// The colours of a text that is being written. They are only looked for again when it changes.
#[derive(Default)]
pub struct Writer {
    job: LayoutJob,
    size: f32,
}

impl Writer {
    pub fn layout(&mut self, ui: &Ui, text: &str, width: f32, size: f32) -> Arc<Galley> {
        if self.job.text != text || self.size != size {
            self.job = coloured(text, size);
            self.size = size;
        }
        self.job.wrap.max_width = width;
        // epaint keeps it while it is the same
        ui.fonts_mut(|fonts| fonts.layout_job(self.job.clone()))
    }
}

struct Painter {
    job: LayoutJob,
    size: f32,
}

impl Painter {
    fn add(&mut self, text: &str, font: FontId, color: Color32) {
        if !text.is_empty() {
            let line_height = Some(line_height(self.size));
            self.job.append(text, 0.0, TextFormat { font_id: font, color, line_height, ..Default::default() });
        }
    }

    fn plain(&mut self, text: &str) {
        self.add(text, FontId::proportional(self.size), theme::TEXT);
    }

    fn sign(&mut self, text: &str) {
        self.add(text, FontId::proportional(self.size), theme::WEAK);
    }

    fn strong(&mut self, text: &str) {
        self.add(text, theme::semibold(self.size), theme::SEL_TEXT);
    }

    fn words(&mut self, text: &str, is_row: bool) {
        let mut plain: Range<usize> = 0..0;
        while plain.end < text.len() {
            let rest = &text[plain.end..];
            let found = mark(rest);
            let is_sign = is_row && rest.starts_with('|');
            if found.is_none() && !is_sign || matches!(found, Some(Mark::Escaped(_))) {
                plain.end += found.map_or_else(|| rest.chars().next().map_or(1, char::len_utf8), |mark| mark.length());
                continue;
            }
            self.plain(&text[plain.clone()]);
            let length = found.as_ref().map_or(1, Mark::length);
            match found {
                Some(Mark::Bold(words)) => {
                    self.sign("**");
                    self.strong(words);
                    self.sign("**");
                }
                Some(Mark::Lore(name)) => {
                    self.sign("[[");
                    self.add(name, FontId::proportional(self.size), theme::LINK);
                    self.sign("]]");
                }
                Some(Mark::Link(link)) => {
                    let words = link.find("](").unwrap_or(link.len());
                    self.sign("[");
                    self.add(&link[1..words], FontId::proportional(self.size), theme::LINK);
                    self.sign(&link[words..]);
                }
                Some(Mark::Code(code)) => self.add(code, FontId::monospace(self.size - 0.5), theme::MENU_TEXT),
                _ => self.sign("|"),
            }
            plain = plain.end + length..plain.end + length;
        }
        self.plain(&text[plain]);
    }
}

fn coloured(text: &str, size: f32) -> LayoutJob {
    let mut painter = Painter { job: LayoutJob::default(), size };
    let mut fence = None;
    for line in text.split_inclusive('\n') {
        let was_in_fence = fence.is_some();
        if follow_fence(&mut fence, line) {
            if was_in_fence && fence.is_some() {
                painter.add(line, FontId::monospace(size - 0.5), theme::MENU_TEXT);
            } else {
                painter.sign(line);
            }
            continue;
        }
        if let Some(signs) = title_signs(line) {
            painter.sign(&line[..signs]);
            painter.strong(&line[signs..]);
            continue;
        }
        let mut start = line.len() - line.trim_start_matches([' ', '\t']).len();
        while line[start..].starts_with('>') {
            start += 1 + usize::from(line[start + 1..].starts_with(' '));
        }
        start += item_sign(&line[start..]).unwrap_or(0);
        painter.sign(&line[..start]);
        let rest = &line[start..];
        let is_row = rest.starts_with('|');
        if is_row && rest.trim_end().chars().all(|c| matches!(c, '|' | '-' | ':' | ' ')) && rest.contains('-') {
            painter.sign(rest);
        } else {
            painter.words(rest, is_row);
        }
    }
    painter.job
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_document_is_read_in_pieces() {
        let text = "# Salvenac\nA town.\n\n## 1. Before\n- salt\n\n- coal\n  and wood\n\nThen:\n\n```\n# not a title\n\n[[x]]\n```\n> a law";
        let read: Vec<(usize, String, usize)> = blocks(text).into_iter().map(|block| (block.level, block.markdown, block.runs.len())).collect();
        let expected = [(1, "$0$", 1), (0, "$0$", 1), (2, "$0$", 1), (0, "- $0$\n\n- $1$", 2), (0, "$0$", 1), (0, "```\n# not a title\n\n[[x]]\n```\n> $0$", 1)];
        assert_eq!(read, expected.map(|(level, markdown, runs)| (level, markdown.to_string(), runs)));
        // an address given apart is known in all of them
        assert_eq!(blocks("See [it][1].\n\n[1]: https://a.b")[0].markdown, "See [it][1].\n\n[1]: https://a.b");
        assert!(blocks(" \n\n").is_empty());
    }

    /// The Markdown that is left, and each run: `**` around what is strong, `/` around what is slanted, `[words](address)`.
    fn told(markdown: &str) -> (String, Vec<String>) {
        let (left, runs) = with_runs(markdown, false);
        let piece = |piece: &Piece| {
            let look = piece.look;
            let sign = if look.is_strong { "**" } else if look.is_slanted { "/" } else if look.is_struck { "~~" } else if look.is_code { "`" } else { "" };
            let text = format!("{sign}{}{sign}", piece.text);
            match &piece.link {
                Some(link) => format!("[{text}]({link})"),
                None => text,
            }
        };
        (left, runs.iter().map(|run| run.pieces.iter().map(piece).collect()).collect())
    }

    #[test]
    fn words_are_cut_where_their_look_changes() {
        for (written, read) in [
            ("by [[Old Bridge]], built", "by [Old Bridge](lore:Old Bridge), built"),
            ("**free use** for 5 $ & 2 * 3, snake_case", "**free use** for 5 $ & 2 * 3, snake_case"),
            ("**see [[Fire]]** and *all* of _it_ ~~now~~", "**see **[**Fire**](lore:Fire) and /all/ of /it/ ~~now~~"),
            ("`[[code]] $` \\[[x]] 1\\. ~1280 < 3", "`[[code]] $` [[x]] 1. ~1280 < 3"),
            ("![Port](https://a.b/$.png) [x] [", "[Port](https://a.b/$.png) [x] ["),
            ("one\ntwo  \nthree\\\nfour", "one two\nthree\nfour"),
        ] {
            assert_eq!(told(written), ("$0$".to_string(), vec![read.to_string()]), "{written}");
        }
        for written in ["a <b>x</b>", "caf&eacute; [[Fire", "*a **b** c*", "[it](https://a.b \"title\")", "[^1] here"] {
            assert_eq!(told(written), (prepared(written), Vec::new()), "{written}");
        }
        assert_eq!(prepared("**[[a_b]]** for 5 $"), "**[a\\_b](<lore:a_b>)** for 5 \\$");
    }

    #[test]
    fn signs_stay_around_the_words() {
        let left = |markdown: &str| told(markdown).0;
        assert_eq!(left("- [ ] a\n  b\n  1. c\n\n     d\n- e"), "- [ ] $0$\n  1. $1$\n\n     $2$\n- $3$");
        assert_eq!(left("> a\n> b\nc\n>\n> - d"), "> $0$\n>\n> - $1$");
        let table = told("| Year | Why |\n|---|:-:|\n| 1214 | the \\| [[Charter]] |\n| | x |");
        assert_eq!(table.0, "| $0$ | $1$ |\n|---|:-:|\n| $2$ | $3$ |\n| | $4$ |");
        assert_eq!(table.1, ["Year", "Why", "1214", "the | [Charter](lore:Charter)", "x"]);
        // code, a line across and the line under a title are not words
        assert_eq!(left("a\n===\n***\n- b\n\n      code $x"), "$0$\n===\n***\n- $1$\n\n      code $x");
        assert!(told("- ```\n  x\n  ```").1.is_empty() && told("> [!NOTE]\n> x").1.is_empty());
    }

    #[test]
    fn signs_that_never_end_do_not_freeze_the_window() {
        for sign in ["[", "`", "* ", "**a", "[a", "~", "&a"] {
            let text = format!("x {}", sign.repeat(100_000));
            let start = std::time::Instant::now();
            blocks(&text);
            coloured(&text, 12.0);
            assert!(start.elapsed().as_secs() < 10, "{sign}: {:?}", start.elapsed());
        }
    }

    #[test]
    fn colours_change_no_letter() {
        let text = "# **É**glise\n> - [ ] [[Fire]] **x**, `y` \\*\n| a | [b](c) |\n|---|---|\n```\n**code**\n```\n1) end **";
        let job = coloured(text, 12.0);
        assert_eq!(job.text, text);
        let of = |color: Color32| job.sections.iter().filter(|section| section.format.color == color).map(|section| &text[section.byte_range.clone()]).collect::<Vec<_>>();
        assert_eq!(of(theme::LINK), ["Fire", "b"]);
        assert_eq!(of(theme::SEL_TEXT), ["**É**glise\n", "x"]);
    }

    #[test]
    fn heights_stay_around_what_changes() {
        let mut reader = Reader::default();
        reader.follow("a\n\nb\n\nc");
        reader.heights = vec![Some(1.0), Some(2.0), Some(3.0)];
        reader.follow("a\n\nb!\n\nnew\n\nc");
        assert_eq!(reader.heights, [Some(1.0), None, None, Some(3.0)]);
        reader.follow("a");
        assert_eq!(reader.heights, [Some(1.0)]);
        reader.follow("");
        assert!(reader.heights.is_empty());
    }
}
