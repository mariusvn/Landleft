//! Reads what editors send: a changeset, an object, or a whole osmChange. The refusals are cgimap's.

use crate::request::Refusal;
use quick_xml::events::{BytesStart, Event};
use quick_xml::{Reader, XmlVersion};
use store::{Action, Change, Data, Kind, Member, Tags, DEGREE, MAX_TEXT};

fn refuse<T>(text: impl Into<String>) -> Result<T, Refusal> {
    Err(Refusal::bad_request(text))
}

/// "Node", as refusals name them.
pub fn title(kind: Kind) -> &'static str {
    ["Node", "Way", "Relation"][kind as usize]
}

/// The attributes of an element.
struct Attributes<'a>(Vec<(&'a str, String)>);

impl<'a> Attributes<'a> {
    fn read(element: &'a BytesStart) -> Result<Attributes<'a>, Refusal> {
        let mut found = Vec::with_capacity(4);
        for attribute in element.attributes() {
            let attribute = attribute.map_err(|e| Refusal::bad_request(format!("Malformed XML: {e}")))?;
            let value = attribute.normalized_value(XmlVersion::Implicit1_0).map_err(|e| Refusal::bad_request(format!("Malformed XML: {e}")))?;
            // forbidden in XML even as numbers: kept, they would make the world unreadable
            if value.contains(|c: char| c < ' ' && !matches!(c, '\t' | '\n' | '\r') || matches!(c, '\u{fffe}' | '\u{ffff}')) {
                return refuse("Malformed XML: a character that XML does not allow");
            }
            found.push((attribute.key.0, value.into_owned()));
        }
        Ok(Attributes(found))
    }

    fn get(&self, name: &str) -> Option<&str> {
        self.0.iter().find(|attribute| attribute.0 == name).map(|attribute| attribute.1.as_str())
    }

    /// A whole number, None when the attribute is not there. `what` starts the refusal: "Id is not numeric".
    fn number(&self, name: &str, what: &str) -> Result<Option<i64>, Refusal> {
        let Some(text) = self.get(name) else { return Ok(None) };
        match text.trim().parse() {
            Ok(number) => Ok(Some(number)),
            Err(e) if matches!(e.kind(), std::num::IntErrorKind::PosOverflow | std::num::IntErrorKind::NegOverflow) => refuse(format!("{what} is too large")),
            Err(_) => refuse(format!("{what} is not numeric")),
        }
    }

    /// Degrees as the world file holds them.
    fn degrees(&self, name: &str, what: &str, limit: f64) -> Result<Option<i32>, Refusal> {
        let Some(text) = self.get(name) else { return Ok(None) };
        let Ok(degrees) = text.trim().parse::<f64>() else { return refuse(format!("{what} is not numeric")) };
        // also refuses "NaN", which is no number of degrees
        if !(-limit..=limit).contains(&degrees) {
            return refuse(format!("{what} outside of valid range"));
        }
        Ok(Some((degrees * DEGREE).round() as i32))
    }
}

/// Start or end of an element; `depth` is 0 for the outermost one.
enum Step<'a> {
    Start(usize, &'a str, Attributes<'a>),
    End(usize),
}

/// Goes through a document. It must be complete: half an upload can be well-formed so far.
fn walk(text: &str, mut visit: impl FnMut(Step) -> Result<(), Refusal>) -> Result<(), Refusal> {
    let mut reader = Reader::from_str(text.trim_start_matches('\u{feff}'));
    reader.config_mut().expand_empty_elements = true;
    let (mut depth, mut is_complete) = (0, false);
    loop {
        match reader.read_event().map_err(|e| Refusal::bad_request(format!("Malformed XML: {e}")))? {
            Event::Start(element) => {
                if is_complete {
                    return refuse("Malformed XML: something follows the document");
                }
                let name = element.name();
                visit(Step::Start(depth, name.0, Attributes::read(&element)?))?;
                depth += 1;
            }
            Event::End(_) => {
                depth -= 1;
                visit(Step::End(depth))?;
                is_complete = depth == 0;
            }
            Event::Eof if is_complete => return Ok(()),
            Event::Eof => return refuse("Malformed XML: the document is empty or cut short"),
            _ => {}
        }
    }
}

/// Adds a `<tag>`; `owner` is what the refusal names, such as "Node -1".
fn read_tag(tags: &mut Tags, attributes: &Attributes, owner: impl Fn() -> String) -> Result<(), Refusal> {
    let Some(key) = attributes.get("k") else { return refuse(format!("Mandatory field k missing in tag element for {}", owner())) };
    let Some(value) = attributes.get("v") else { return refuse(format!("Mandatory field v missing in tag element for {}", owner())) };
    if key.is_empty() {
        return refuse(format!("Key may not be empty in {}", owner()));
    }
    for (what, text) in [("Key", key), ("Value", value)] {
        if text.chars().count() > MAX_TEXT {
            return refuse(format!("{what} has more than {MAX_TEXT} unicode characters in {}", owner()));
        }
    }
    tags.push((key.into(), value.into()));
    Ok(())
}

/// The tags of `<osm><changeset>`; every other attribute is the server's business.
pub fn changeset(text: &str) -> Result<Tags, Refusal> {
    let (mut tags, mut is_found) = (Tags::new(), false);
    walk(text, |step| match step {
        Step::Start(0, "osm", _) => Ok(()),
        Step::Start(0, ..) => refuse("Unknown top-level element, expecting osm"),
        Step::Start(1, "changeset", _) => {
            is_found = true;
            Ok(())
        }
        Step::Start(1, ..) => refuse("Unknown element, expecting changeset"),
        Step::Start(2, "tag", attributes) => {
            read_tag(&mut tags, &attributes, || "changeset".into())?;
            let key = &tags[tags.len() - 1].0;
            if tags[..tags.len() - 1].iter().any(|tag| tag.0 == *key) {
                return refuse(format!("Element changeset/ has duplicate tags with key {key}"));
            }
            Ok(())
        }
        // JOSM may send back the discussion it downloaded
        _ => Ok(()),
    })?;
    if !is_found {
        return refuse("Cannot parse valid changeset from xml string. XML doesn't contain an osm/changeset element");
    }
    Ok(tags)
}

/// An object being read.
struct Object {
    kind: Kind,
    id: i64,
    changeset: i64,
    version: u32,
    place: Option<(i32, i32)>,
    tags: Tags,
    nodes: Vec<i64>,
    members: Vec<Member>,
}

impl Object {
    fn start(kind: Kind, action: Action, id: Option<i64>, attributes: &Attributes) -> Result<Object, Refusal> {
        let id = match id {
            Some(id) => id,
            None => match attributes.number("id", "Id")? {
                None => return refuse("Mandatory field id missing in object"),
                Some(0) => return refuse("Id must be different from 0"),
                Some(id) => id,
            },
        };
        let name = || format!("{} {id}", title(kind));
        let changeset = match attributes.number("changeset", "Changeset")? {
            None => return refuse(format!("Changeset id is missing for {}", name())),
            Some(changeset) if changeset <= 0 => return refuse("Changeset must be a positive number"),
            Some(changeset) => changeset,
        };
        // a version means nothing before the object exists, and some programs send one
        let version = match action {
            Action::Create => 0,
            _ => match attributes.number("version", "Version")? {
                None => return refuse(format!("Version is required when updating {}", name())),
                Some(version) if version < 1 => return refuse(format!("Invalid version number {version} in {}", name())),
                Some(version) => u32::try_from(version).map_err(|_| Refusal::bad_request("Version value is too large"))?,
            },
        };
        let is_placed = kind == Kind::Node && !matches!(action, Action::Delete { .. });
        let place = if is_placed { attributes.degrees("lat", "Latitude", 90.0)?.zip(attributes.degrees("lon", "Longitude", 180.0)?) } else { None };
        if is_placed && place.is_none() {
            return refuse(format!("{} does not include all mandatory fields", name()));
        }
        Ok(Object { kind, id, changeset, version, place, tags: Tags::new(), nodes: Vec::new(), members: Vec::new() })
    }

    fn name(&self) -> String {
        format!("{} {}", title(self.kind), self.id)
    }

    /// What an element inside it adds; unknown ones are ignored, as everywhere in OSM.
    fn read(&mut self, element: &str, attributes: &Attributes) -> Result<(), Refusal> {
        match (element, self.kind) {
            ("tag", kind) => {
                let id = self.id;
                read_tag(&mut self.tags, attributes, || format!("{} {id}", title(kind)))?;
            }
            ("nd", Kind::Way) => match attributes.number("ref", "Way node")? {
                None => return refuse(format!("Missing mandatory ref field on way node {}", self.name())),
                Some(0) => return refuse("Way node value may not be 0"),
                Some(node) => self.nodes.push(node),
            },
            ("member", Kind::Relation) => {
                let Some(kind) = attributes.get("type") else { return refuse("Missing 'type' attribute in Relation member") };
                let Some(kind) = Kind::from_name(&kind.to_ascii_lowercase()) else { return refuse(format!("Invalid type {kind} in member relation")) };
                let id = match attributes.number("ref", "Relation member 'ref' attribute")? {
                    None => return refuse("Missing 'ref' attribute in Relation member"),
                    Some(0) => return refuse("Relation member 'ref' attribute may not be 0"),
                    Some(id) => id,
                };
                let role = attributes.get("role").unwrap_or_default();
                if role.chars().count() > MAX_TEXT {
                    return refuse(format!("Relation Role has more than {MAX_TEXT} unicode characters"));
                }
                self.members.push(Member { kind, id, role: role.into() });
            }
            _ => {}
        }
        Ok(())
    }

    fn change(self, action: Action) -> Change {
        let data = match self.kind {
            Kind::Node => {
                let (lat, lon) = self.place.unwrap_or_default();
                Data::Node { lat, lon }
            }
            Kind::Way => Data::Way(self.nodes),
            Kind::Relation => Data::Relation(self.members),
        };
        Change { action, id: self.id, version: self.version, tags: self.tags, data }
    }
}

/// The only object of `<osm>`, of this kind, and its changeset. `id`: from the address; None when creating.
pub fn object(text: &str, kind: Kind, action: Action, id: Option<i64>) -> Result<(i64, Change), Refusal> {
    let mut found: Option<Object> = None;
    walk(text, |step| match step {
        Step::Start(0, "osm", _) => Ok(()),
        Step::Start(0, ..) => refuse("Unknown top-level element, expecting osm"),
        Step::Start(1, element, attributes) if element == kind.name() && found.is_none() => {
            // the number a program gives to a new object stays its own affair
            let object = Object::start(kind, action, id.is_none().then_some(-1), &attributes)?;
            if let Some(id) = id
                && object.id != id
            {
                return refuse(format!("The id in the url ({id}) is not the same as provided in the xml ({})", object.id));
            }
            found = Some(object);
            Ok(())
        }
        Step::Start(1, ..) => refuse(format!("Unknown element, expecting one {}", kind.name())),
        Step::Start(2, element, attributes) => found.as_mut().map_or(Ok(()), |object| object.read(element, &attributes)),
        _ => Ok(()),
    })?;
    match found {
        Some(object) => Ok((object.changeset, object.change(action))),
        None => refuse(format!("Cannot parse valid {0} from xml string. XML doesn't contain an osm/{0} element.", kind.name())),
    }
}

/// Every change of an osmChange, in order; all of them must name this changeset.
pub fn changes(text: &str, changeset: i64) -> Result<Vec<Change>, Refusal> {
    let mut changes = Vec::new();
    let mut action = Action::Create;
    let mut current: Option<Object> = None;
    walk(text, |step| {
        match step {
            Step::Start(0, "osmChange", _) => {}
            Step::Start(0, element, _) => return refuse(format!("Unknown top-level element {element}, expecting osmChange")),
            Step::Start(1, element, attributes) => {
                action = match element {
                    "create" => Action::Create,
                    "modify" => Action::Modify,
                    // iD writes if-unused="true"; its presence is what counts
                    "delete" => Action::Delete { if_unused: attributes.get("if-unused").is_some() },
                    _ => return refuse(format!("Unknown action {element}, choices are create, modify, delete")),
                }
            }
            Step::Start(2, element, attributes) => {
                let Some(kind) = Kind::from_name(element) else { return refuse(format!("Unknown element {element}, expecting node, way or relation")) };
                let object = Object::start(kind, action, None, &attributes)?;
                if object.changeset != changeset {
                    return Err(Refusal::conflict(format!("Changeset mismatch: Provided {} but only {changeset} is allowed", object.changeset)));
                }
                current = Some(object);
            }
            Step::Start(3, element, attributes) => {
                if let Some(object) = &mut current {
                    object.read(element, &attributes)?;
                }
            }
            Step::Start(..) => return refuse("xml file nested too deep"),
            Step::End(2) => changes.extend(current.take().map(|object| object.change(action))),
            Step::End(_) => {}
        }
        Ok(())
    })?;
    Ok(changes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_document_must_be_whole() {
        let whole = "<?xml version='1.0'?><osmChange><create><node id='-1' changeset='7' lat='1.23456789' lon='-180'><tag k='a' v='1 &lt; 2&#10;'/></node></create></osmChange>\n";
        let read = changes(whole, 7).unwrap();
        assert_eq!((read.len(), &read[0].data, read[0].tags[0].1.as_str()), (1, &Data::Node { lat: 12_345_679, lon: -1_800_000_000 }, "1 < 2\n"));
        for end in (1..whole.trim_end().len()).filter(|&end| whole.is_char_boundary(end)) {
            assert!(changes(&whole[..end], 7).is_err(), "cut at {end}: {}", &whole[..end]);
        }
        assert!(changes(&format!("{whole}<osmChange/>"), 7).is_err());
        assert!(changes("", 7).is_err() && changes("<osmChange/>", 7).unwrap().is_empty());
    }

    #[test]
    fn mistakes_are_named() {
        let refused = |inside: &str| changes(&format!("<osmChange>{inside}</osmChange>"), 7).unwrap_err().text;
        for (inside, text) in [
            ("<upsert/>", "Unknown action upsert, choices are create, modify, delete"),
            ("<create><area/></create>", "Unknown element area, expecting node, way or relation"),
            ("<create><node changeset='7' lat='1' lon='1'/></create>", "Mandatory field id missing in object"),
            ("<create><node id='0' changeset='7' lat='1' lon='1'/></create>", "Id must be different from 0"),
            ("<create><node id='x' changeset='7' lat='1' lon='1'/></create>", "Id is not numeric"),
            ("<create><node id='99999999999999999999' changeset='7' lat='1' lon='1'/></create>", "Id is too large"),
            ("<create><node id='-1' lat='1' lon='1'/></create>", "Changeset id is missing for Node -1"),
            ("<create><node id='-1' changeset='8' lat='1' lon='1'/></create>", "Changeset mismatch: Provided 8 but only 7 is allowed"),
            ("<create><node id='-1' changeset='7' lat='1'/></create>", "Node -1 does not include all mandatory fields"),
            ("<create><node id='-1' changeset='7' lat='90.1' lon='1'/></create>", "Latitude outside of valid range"),
            ("<create><node id='-1' changeset='7' lat='1' lon='NaN'/></create>", "Longitude outside of valid range"),
            ("<modify><way id='5' changeset='7'/></modify>", "Version is required when updating Way 5"),
            ("<delete><way id='5' version='0' changeset='7'/></delete>", "Invalid version number 0 in Way 5"),
            ("<delete><way id='5' version='4294967296' changeset='7'/></delete>", "Version value is too large"),
            ("<create><way id='-5' changeset='7'><nd/></way></create>", "Missing mandatory ref field on way node Way -5"),
            ("<create><relation id='-5' changeset='7'><member type='area' ref='1'/></relation></create>", "Invalid type area in member relation"),
            ("<create><way id='-5' changeset='7'><tag k='' v='x'/></way></create>", "Key may not be empty in Way -5"),
            ("<create><way id='-5' changeset='7'><tag k='x'/></way></create>", "Mandatory field v missing in tag element for Way -5"),
            ("<create><way id='-5' changeset='7'><tag k='x' v='a&#1;b'/></way></create>", "Malformed XML: a character that XML does not allow"),
            ("<create><way id='-5' changeset='7'><tag k='x' v='y'><b/></tag></way></create>", "xml file nested too deep"),
        ] {
            assert_eq!(refused(inside), text, "{inside}");
        }
        let long = "é".repeat(MAX_TEXT + 1);
        assert_eq!(refused(&format!("<create><way id='-5' changeset='7'><tag k='x' v='{long}'/></way></create>")), "Value has more than 255 unicode characters in Way -5");
        assert!(refused("<create><way id='-5' changeset='7'><tag k='x' v='&bomb;'/></way></create>").starts_with("Malformed XML"));
        // a deletion needs no place, and says only what the server asks
        assert!(changes("<osmChange><delete if-unused='true'><node id='5' version='2' changeset='7' lat='x'/></delete></osmChange>", 7).is_ok());
    }

    #[test]
    fn one_object_or_a_changeset() {
        let node = "<osm version='0.6'><node id='5' version='2' changeset='7' lat='1' lon='2'/></osm>";
        assert_eq!(object(node, Kind::Node, Action::Modify, Some(5)).unwrap().0, 7);
        assert_eq!(object(node, Kind::Node, Action::Modify, Some(6)).unwrap_err().text, "The id in the url (6) is not the same as provided in the xml (5)");
        assert_eq!(object(node, Kind::Node, Action::Create, None).unwrap().1.id, -1);
        assert!(object(node, Kind::Way, Action::Create, None).is_err() && object("<osm/>", Kind::Way, Action::Create, None).is_err());
        assert_eq!(changeset("<osm><changeset id='0' open='true'><tag k='comment' v=''/></changeset></osm>").unwrap(), [("comment".to_string(), String::new())]);
        assert!(changeset("<osm/>").is_err() && changeset("").is_err() && changeset("<osm><changeset><tag k='a' v='1'/><tag k='a' v='2'/></changeset></osm>").is_err());
    }
}
