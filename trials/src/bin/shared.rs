//! Several people on one world, before building it: `cargo run --release --bin shared text`, then `style` and `editor`.
//! The results are in PLAN.md, 3.9.

use map::Style;
use std::collections::BTreeMap;
use std::time::Instant;
use yrs::updates::decoder::Decode;
use yrs::{Doc, GetString, Map, Out, ReadTxn, StateVector, Text, Transact, UndoManager, Update};

fn main() {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    match arguments.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["text"] => text(),
        ["style"] => style(),
        ["editor"] => editor(),
        _ => eprintln!("text | style | editor"),
    }
}

/// The same numbers at each run.
struct Dice(u64);

impl Dice {
    fn roll(&mut self, sides: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % sides as u64) as usize
    }
}

// ---------------- a text written by several people ----------------

struct Person {
    doc: Doc,
    text: yrs::TextRef,
    undo: UndoManager,
    /// Updates on their way to this person, in the order of the server.
    coming: std::collections::VecDeque<Vec<u8>>,
}

impl Person {
    fn new(number: u64) -> Person {
        let doc = Doc::with_client_id(number);
        let text = doc.get_or_insert_text("page");
        let mut undo = UndoManager::with_options(&doc, yrs::undo::Options { capture_timeout_millis: 0, ..Default::default() });
        undo.expand_scope(&text);
        undo.include_origin(number);
        Person { doc, text, undo, coming: Default::default() }
    }

    fn change(&self, change: impl FnOnce(&yrs::TextRef, &mut yrs::TransactionMut)) -> Vec<u8> {
        let mut transaction = self.doc.transact_mut_with(self.doc.client_id().get());
        change(&self.text, &mut transaction);
        transaction.encode_update_v1()
    }

    fn written(&self) -> String {
        self.text.get_string(&self.doc.transact())
    }

    fn receive(&mut self) {
        if let Some(update) = self.coming.pop_front() {
            self.doc.transact_mut().apply_update(Update::decode_v1(&update).unwrap()).unwrap();
        }
    }
}

fn state(doc: &Doc) -> Vec<u8> {
    doc.transact().encode_state_as_update_v1(&StateVector::default())
}

/// Where a character starts, in the bytes that `yrs` counts in.
fn byte_at(text: &str, rank: usize) -> u32 {
    text.char_indices().nth(rank).map_or(text.len(), |(at, _)| at) as u32
}

fn text() {
    let mut dice = Dice(20_261_223);
    let pieces = ["é", "ville ", "🏰", "\n", "Église Saint-Rémi", "a", "— ", "œuvre"];
    let since = Instant::now();
    for round in 0..200 {
        let server = Person::new(1);
        let mut people: Vec<Person> = (2..5).map(Person::new).collect();
        for _ in 0..300 {
            let who = dice.roll(people.len());
            if dice.roll(3) > 0 {
                people[who].receive();
                continue;
            }
            let written = people[who].written();
            let length = written.chars().count();
            let update = if dice.roll(4) == 0 && length > 0 {
                let first = dice.roll(length);
                let last = (first + 1 + dice.roll(5)).min(length);
                let (from, to) = (byte_at(&written, first), byte_at(&written, last));
                people[who].change(|text, transaction| text.remove_range(transaction, from, to - from))
            } else {
                let (at, piece) = (byte_at(&written, dice.roll(length + 1)), pieces[dice.roll(pieces.len())]);
                people[who].change(|text, transaction| text.insert(transaction, at, piece))
            };
            server.doc.transact_mut().apply_update(Update::decode_v1(&update).unwrap()).unwrap();
            people.iter_mut().enumerate().filter(|(other, _)| *other != who).for_each(|(_, person)| person.coming.push_back(update.clone()));
        }
        for person in &mut people {
            while !person.coming.is_empty() {
                person.receive();
            }
            assert_eq!(person.written(), server.written(), "round {round}");
        }
    }
    println!("200 rounds of 3 people and 300 steps, received late: all ended with the text of the server ({:.1} s)", since.elapsed().as_secs_f64());

    // each undoes what they wrote, not what the other wrote since
    let (mut alice, mut bob) = (Person::new(2), Person::new(3));
    bob.coming.push_back(alice.change(|text, transaction| text.insert(transaction, 0, "The port. ")));
    bob.receive();
    let end = bob.written().len() as u32;
    alice.coming.push_back(bob.change(|text, transaction| text.insert(transaction, end, "The mill.")));
    alice.receive();
    alice.undo.undo_blocking();
    assert_eq!(alice.written(), "The mill.");
    println!("undo takes back one's own words only");

    // a long evening on one page
    let writer = Person::new(2);
    let (mut updates, since) = (0, Instant::now());
    for at in 0..50_000u32 {
        updates += writer.change(|text, transaction| text.insert(transaction, at, "e")).len();
    }
    println!("50,000 letters typed one by one: {:.1} µs and {} bytes each, {} KB to keep", since.elapsed().as_secs_f64() * 1e6 / 50_000.0, updates / 50_000, state(&writer.doc).len() / 1024);
}

// ---------------- a style changed by several people ----------------

/// A style as names and texts, so that two changes only meet when they are about the same thing. A rule keeps a rank between
/// its neighbours: moving one touches no other.
fn entries(style: &Style, known: &BTreeMap<String, String>) -> BTreeMap<String, String> {
    let text = style.to_string();
    let (mut entries, mut head, mut group) = (BTreeMap::new(), String::new(), "");
    let mut blocks: Vec<(String, Vec<String>)> = Vec::new();
    let mut comments = String::new();
    for line in text.lines() {
        let (word, rest) = line.trim().split_once(' ').unwrap_or((line.trim(), ""));
        match word {
            "" => {}
            "//" => comments += &format!("{line}\n"),
            "group" => group = rest,
            "rule" => {
                let (id, name) = rest.split_once(' ').unwrap_or((rest, rest));
                let mut lines = vec![format!("name {name}"), format!("group {group}")];
                if !comments.is_empty() {
                    lines.push(format!("comments {}", std::mem::take(&mut comments)));
                }
                blocks.push((id.to_string(), lines));
            }
            _ => match blocks.last_mut() {
                Some(block) => block.1.push(line.trim().to_string()),
                None => {
                    head += &format!("{}{line}\n", std::mem::take(&mut comments));
                    let name = if word == "colour" || word == "background" { format!("{word}/{}", rest.split(' ').next().unwrap()) } else { word.to_string() };
                    entries.insert(name, line.to_string());
                }
            },
        }
    }
    // ranks that still go up stay
    let mut last = 0.0f64;
    for (place, (id, lines)) in blocks.iter().enumerate() {
        let rank_of = |id: &str| known.get(&format!("rule/{id}/rank")).map(|rank| rank.parse::<f64>().unwrap());
        let next = blocks[place + 1..].iter().filter_map(|block| rank_of(&block.0)).find(|&rank| rank > last);
        let rank = rank_of(id).filter(|&rank| rank > last && next.is_none_or(|next| rank < next)).unwrap_or_else(|| next.map_or(last + 1.0, |next| (last + next) / 2.0));
        entries.insert(format!("rule/{id}/rank"), rank.to_string());
        last = rank;
        for line in lines {
            let (word, rest) = line.split_once(' ').unwrap_or((line, ""));
            entries.insert(format!("rule/{id}/{word}"), rest.to_string());
        }
    }
    entries
}

fn to_style(entries: &BTreeMap<String, String>) -> (Style, usize) {
    let mut text = String::new();
    for word in ["style", "font", "background/", "colour/"] {
        entries.iter().filter(|(name, _)| if word.ends_with('/') { name.starts_with(word) } else { *name == word }).for_each(|(_, line)| text += &format!("{line}\n"));
    }
    let mut rules: BTreeMap<&str, BTreeMap<&str, &str>> = BTreeMap::new();
    for (name, value) in entries {
        if let Some((id, word)) = name.strip_prefix("rule/").and_then(|name| name.split_once('/')) {
            rules.entry(id).or_default().insert(word, value);
        }
    }
    // a rule removed by one person while another changed it: what is left has no name and does not come back
    let mut rules: Vec<_> = rules.into_iter().filter(|(_, lines)| ["name", "group", "for", "rank"].iter().all(|word| lines.contains_key(word))).collect();
    rules.sort_by(|a, b| a.1["rank"].parse::<f64>().unwrap().total_cmp(&b.1["rank"].parse().unwrap()).then(a.0.cmp(b.0)));
    for (id, lines) in rules {
        text += &format!("group {}\n{}rule {id} {}\nfor {}\n", lines["group"], lines.get("comments").unwrap_or(&""), lines["name"], lines["for"]);
        lines.iter().filter(|(word, _)| !["name", "group", "for", "rank", "comments"].contains(word)).for_each(|(word, value)| text += &format!("{word} {value}\n"));
    }
    let (style, errors) = Style::parse(&text);
    (style, errors.len())
}

struct Stylist {
    doc: Doc,
    map: yrs::MapRef,
    undo: UndoManager,
}

impl Stylist {
    fn new(number: u64) -> Stylist {
        let doc = Doc::with_client_id(number);
        let map = doc.get_or_insert_map("style");
        let mut undo = UndoManager::with_options(&doc, yrs::undo::Options { capture_timeout_millis: 0, ..Default::default() });
        undo.expand_scope(&map);
        undo.include_origin(number);
        Stylist { doc, map, undo }
    }

    fn entries(&self) -> BTreeMap<String, String> {
        let transaction = self.doc.transact();
        self.map.iter(&transaction).filter_map(|(name, value)| if let Out::Any(yrs::Any::String(text)) = value { Some((name.to_string(), text.to_string())) } else { None }).collect()
    }

    /// What `WorldStyles::edit` is given today: a function that changes the whole style.
    fn edit(&self, change: impl FnOnce(&mut Style)) -> Vec<u8> {
        let before = self.entries();
        let mut style = to_style(&before).0;
        change(&mut style);
        self.set(&before, &entries(&style, &before))
    }

    fn set(&self, before: &BTreeMap<String, String>, after: &BTreeMap<String, String>) -> Vec<u8> {
        let mut transaction = self.doc.transact_mut_with(self.doc.client_id().get());
        for (name, value) in after.iter().filter(|(name, value)| before.get(*name) != Some(value)) {
            self.map.insert(&mut transaction, name.as_str(), value.as_str());
        }
        for name in before.keys().filter(|name| !after.contains_key(*name)) {
            self.map.remove(&mut transaction, name);
        }
        transaction.encode_update_v1()
    }

    fn receive(&self, update: &[u8]) {
        self.doc.transact_mut().apply_update(Update::decode_v1(update).unwrap()).unwrap();
    }

    fn style(&self) -> Style {
        to_style(&self.entries()).0
    }
}

fn style() {
    for style in [Style::atlas(), Style::chart(), Style::night()] {
        let (back, errors) = to_style(&entries(&style, &BTreeMap::new()));
        // the palette is a list for the eye only: its order is not kept here
        let is_same = back.rules() == style.rules() && back.name == style.name && back.palette.len() == style.palette.len() && errors == 0;
        println!("{}: {} rules, {} entries, comes back the same: {is_same}", style.name, style.rules().len(), entries(&style, &BTreeMap::new()).len());
        assert!(is_same);
    }
    let (mut alice, bob) = (Stylist::new(2), Stylist::new(3));
    let first = alice.set(&BTreeMap::new(), &entries(&Style::atlas(), &BTreeMap::new()));
    bob.receive(&first);
    // a new page of undo starts here
    alice.undo.clear();

    // at the same moment: one colours a rule, the other moves it, renames another and removes a third
    let ids: Vec<String> = alice.style().rules().iter().map(|rule| rule.id.clone()).collect();
    let since = Instant::now();
    let coloured = alice.edit(|style| style.rules_mut()[10].name = "Named by Alice".into());
    let one_edit = since.elapsed();
    let moved = bob.edit(|style| {
        let rule = style.rules_mut().remove(10);
        style.rules_mut().insert(4, rule);
        style.rules_mut()[20].hidden = true;
        style.rules_mut().remove(30);
    });
    alice.receive(&moved);
    bob.receive(&coloured);
    assert!(alice.style() == bob.style(), "the two styles differ");
    let place = alice.style().rules().iter().position(|rule| rule.id == ids[10]).unwrap();
    assert_eq!((place, alice.style().rules()[place].name.as_str(), alice.style().rules().len()), (4, "Named by Alice", ids.len() - 1));
    println!("a rule renamed by one and moved by the other keeps both; {} and {} bytes sent, {:.1} ms for one edit", coloured.len(), moved.len(), one_edit.as_secs_f64() * 1e3);

    alice.undo.undo_blocking();
    let style = alice.style();
    assert!(style.rules()[place].name != "Named by Alice" && style.rules()[place].id == ids[10] && style.rules().iter().any(|rule| rule.hidden));
    println!("undo takes back one's own change only");

    // a slider held for a minute, sixty times a second
    let before = state(&bob.doc).len();
    for step in 0..3600 {
        bob.edit(|style| style.land.opacity = (step % 100) as u8);
    }
    println!("a slider moved 3,600 times: the draft goes from {} KB to {} KB; the style alone is {} KB", before / 1024, state(&bob.doc).len() / 1024, bob.style().to_string().len() / 1024);
}

// ---------------- the text field of egui, while someone else writes ----------------

/// What changed between two texts, as one piece: place and length of what left, then what came. In characters. What was typed
/// ends at the cursor: without it, a space typed before another one could be either.
fn difference(before: &str, after: &str, cursor: usize) -> (usize, usize, String) {
    let (old, new): (Vec<char>, Vec<char>) = (before.chars().collect(), after.chars().collect());
    let end = old.iter().rev().zip(new[cursor..].iter().rev()).take_while(|(a, b)| a == b).count();
    let start = old[..old.len() - end].iter().zip(&new[..new.len() - end]).take_while(|(a, b)| a == b).count();
    (start, old.len() - start - end, new[start..new.len() - end].iter().collect())
}

fn editor() {
    use egui::text::{CCursor, CCursorRange};
    use egui::{Event, Id, Key, Modifiers, RawInput, TextEdit};
    let (ctx, id) = (egui::Context::default(), Id::new("page"));
    let mut text = "Église au bord de l'eau".to_string();
    let frame = |text: &mut String, events: Vec<Event>| {
        let _ = ctx.run_ui(RawInput { events, ..Default::default() }, |ui| ui.add(TextEdit::multiline(text).id(id)).request_focus());
    };
    let cursor = |at: Option<usize>| {
        let mut state = TextEdit::load_state(&ctx, id).unwrap();
        if let Some(at) = at {
            state.cursor.set_char_range(Some(CCursorRange::one(CCursor::new(at))));
            state.clone().store(&ctx, id);
        }
        state.cursor.char_range().unwrap().primary.index
    };
    frame(&mut text, vec![]);
    frame(&mut text, vec![]);
    cursor(Some(6));
    let before = text.clone();
    frame(&mut text, vec![Event::Text(" bâtie".into())]);
    assert_eq!((difference(&before, &text, cursor(None)), cursor(None)), ((6, 0, " bâtie".into()), 12));
    println!("typing gives one piece to send, and accents are counted right");

    // someone else writes before the cursor: it must stay after the same word
    let (at, came) = (0, "La 🏰 ");
    text.insert_str(byte_at(&text, at) as usize, came);
    let own = cursor(None);
    cursor(Some(own + if at <= own { came.chars().count() } else { 0 }));
    let before = text.clone();
    frame(&mut text, vec![Event::Text("!".into())]);
    assert_eq!(text, "La 🏰 Église bâtie! au bord de l'eau");
    println!("words that come before the cursor do not move it: {:?}", difference(&before, &text, cursor(None)));

    // egui has an undo of its own, which knows nothing of the others
    let undo = Event::Key { key: Key::Z, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::COMMAND };
    frame(&mut text, vec![undo.clone()]);
    println!("its own Ctrl+Z would give {text:?}");
    let before = text.clone();
    let mut is_taken = false;
    let _ = ctx.run_ui(RawInput { events: vec![undo], modifiers: Modifiers::COMMAND, ..Default::default() }, |ui| {
        is_taken |= ui.input_mut(|input| input.consume_key(Modifiers::COMMAND, Key::Z));
        ui.add(TextEdit::multiline(&mut text).id(id));
    });
    assert!(is_taken && text == before);
    println!("Ctrl+Z can be taken before the field sees it");
}
