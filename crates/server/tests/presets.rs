//! `/presets.xml`, read as rosm's `presets` crate does: elements and attributes, whatever their order.

mod common;

use common::*;
use quick_xml::events::Event;
use store::{DictionaryEntry, Field, Geometry};

/// Name and attributes of each element.
fn elements(text: &str) -> Vec<(String, Vec<(String, String)>)> {
    let mut reader = quick_xml::Reader::from_str(text);
    let mut found = Vec::new();
    loop {
        match reader.read_event().unwrap() {
            Event::Start(element) | Event::Empty(element) => {
                let attribute = |a: Result<quick_xml::events::attributes::Attribute, _>| a.map(|a| (a.key.as_ref().to_string(), a.normalized_value(quick_xml::XmlVersion::Implicit1_0).unwrap().into_owned())).unwrap();
                found.push((element.name().as_ref().to_string(), element.attributes().map(attribute).collect()));
            }
            Event::Eof => return found,
            _ => {}
        }
    }
}

#[test]
fn editors_learn_the_tags() {
    let test = start();
    assert!(test.send("GET", "/presets.xml", &[], "").text().contains("<separator/>"), "JOSM refuses an empty group");
    let canal = DictionaryEntry {
        names: vec![("en".into(), "Canal \"street\"".into()), ("fr".into(), "Rue-canal".into())],
        fields: vec![Field { key: "boats".into(), kind: "yes/no".into() }, Field { key: "width".into(), kind: "metres".into() }, Field { key: "quay".into(), kind: "left;right".into() }],
        similar_to: Some(("highway".into(), "residential".into())),
        ..DictionaryEntry::new(("highway".into(), "canal_street".into()), Geometry::Line)
    };
    let hidden = DictionaryEntry { is_hidden: true, ..DictionaryEntry::new(("a".into(), "b".into()), Geometry::Point) };
    let mut edit = test.world.write().unwrap();
    edit.set_dictionary(1, &[canal, hidden], &mut |_| true).unwrap();
    edit.commit().unwrap();

    let reply = test.send("GET", "/presets.xml?lang=fr", &[], "");
    assert_eq!(reply.status, 200);
    let found = elements(reply.text());
    let of = |name: &str| found.iter().filter(|element| element.0 == name).map(|element| element.1.iter().map(|(key, value)| format!("{key}={value}")).collect::<Vec<_>>().join("|")).collect::<Vec<_>>();
    assert_eq!(of("item"), ["name=Rue-canal|type=way,closedway|en.name=Canal \"street\"|fr.name=Rue-canal"]);
    assert_eq!(of("key"), ["key=highway|value=canal_street"]);
    // its own fields, then those of a street, each once
    assert_eq!(of("check"), ["key=boats|text=boats", "key=oneway|text=oneway", "key=lit|text=lit"]);
    assert_eq!(of("text"), ["width", "name", "ref", "maxspeed", "lanes"].map(|key| format!("key={key}|text={key}")));
    assert_eq!(of("combo")[0], "key=quay|text=quay|values=left;right|delimiter=;|editable=true");
    assert!(test.send("GET", "/presets.xml", &[("Accept-Language", "de,en;q=0.5")], "").text().contains("<item name=\"Canal &quot;street&quot;\""));
    test.close();
}
