//! The icons of a world, made from SVG files: all its styles use them, and all its members see them. What a name draws never changes, so
//! whoever has one never asks for it again.

use crate::host::{Change, Host, Question};
use crate::live::{News, Shared};
use crate::right::Refusal;
use i18n::tr;
use map::{Icons, Style};
use std::collections::{BTreeMap, HashSet};
use store::{Edit, Right, User};

/// Offered at once.
const MOST_ICONS: usize = 500;
/// With those that were removed, which stay in the file.
const MOST_EVER: usize = 2_000;
/// Bytes of the answer to `ReadIcons`, but for the last one.
const ONE_ANSWER: usize = 512 << 10;

/// Puts a drawing in the world, under this name or, if it is taken by another drawing, one with a number. Gives the name it has.
/// `svg`: from `map::simplified`.
fn put(edit: &mut Edit, name: &str, svg: &str) -> Result<String, Refusal> {
    if let Some(known) = edit.icon_with(svg)? {
        edit.set_icon_removed(&known, false)?;
        return Ok(known);
    }
    if edit.icons()?.len() >= MOST_ICONS {
        return Err(Refusal::Failed(tr!("a world has {count} icons of its own at most: remove some first", count = MOST_ICONS)));
    }
    let (taken, name): (HashSet<String>, String) = (edit.icon_names()?.into_iter().collect(), map::icon_name(name));
    if taken.len() >= MOST_EVER {
        return Err(Refusal::Failed(tr!("this world has already had {count} icons of its own, removed ones included: no other can be added", count = MOST_EVER)));
    }
    let name = std::iter::once(name.clone()).chain((2..).map(|number| format!("{name}-{number}"))).find(|name| !taken.contains(name)).expect("numbers have no end");
    edit.add_icon(&name, svg)?;
    Ok(name)
}

/// Of those that a style brings with it, the ones it uses, as a world keeps them.
pub(crate) fn prepare_all(style: &Style, drawings: Vec<(String, String)>, is_wanted: &(dyn Fn() -> bool + Sync)) -> Result<Vec<(String, String)>, Refusal> {
    let used: HashSet<&str> = style.own_icons().collect();
    let prepare = |(name, svg): (String, String)| {
        if !is_wanted() {
            return Err(Refusal::Cancelled);
        }
        let svg = map::simplified(svg.as_bytes()).map_err(|problem| Refusal::Failed(format!("{name}: {problem}")))?;
        Ok((name, svg))
    };
    drawings.into_iter().filter(|drawing| used.contains(drawing.0.as_str())).map(prepare).collect()
}

/// Puts those of `prepare_all`, and gives the style the names they have here.
pub(crate) fn put_all(edit: &mut Edit, style: &mut Style, drawings: &[(String, String)]) -> Result<(), Refusal> {
    let mut names = BTreeMap::new();
    for (name, svg) in drawings {
        let here = put(edit, name, svg).map_err(|refusal| Refusal::Failed(format!("{name}: {refusal}")))?;
        names.insert(name.clone(), here);
    }
    style.rename_icons(&names);
    Ok(())
}

/// Gives its name. The same drawing again gives the same icon.
#[derive(Clone, PartialEq, Debug)]
pub struct AddIcon {
    /// It is named after it.
    pub file_name: String,
    pub svg: Vec<u8>,
}

impl Change for AddIcon {
    type Done = String;
    const RIGHT: Right = Right::Styles;

    fn prepare(self, _is_wanted: &(dyn Fn() -> bool + Sync)) -> Result<AddIcon, Refusal> {
        let svg = map::simplified(&self.svg).map_err(Refusal::Failed)?.into_bytes();
        Ok(AddIcon { svg, ..self })
    }

    fn make(self, edit: &mut Edit, _by: &User) -> Result<String, Refusal> {
        put(edit, &self.file_name, &String::from_utf8_lossy(&self.svg))
    }

    fn committed(host: &Host, _: &String) {
        // before anybody can name it
        host.map_changed();
        host.tell(News::ReadAgain(Shared::Styles));
    }
}

/// It is no longer offered. Refused as long as a draft or a publication uses it, also an old one that could come back.
#[derive(Clone, PartialEq, Debug)]
pub struct RemoveIcon {
    pub name: String,
}

impl Change for RemoveIcon {
    type Done = ();
    const RIGHT: Right = Right::Styles;

    fn make(self, edit: &mut Edit, _by: &User) -> Result<(), Refusal> {
        for text in edit.styles_with(&self.name)? {
            // it can also be the beginning of another name
            let style = Style::parse(&text).0;
            if style.own_icons().any(|name| name == self.name) {
                return Err(Refusal::Failed(tr!("the style {style} uses {icon}, now or in one of its publications", style = style.name, icon = self.name)));
            }
        }
        Ok(edit.set_icon_removed(&self.name, true)?)
    }

    fn committed(host: &Host, _: &()) {
        host.tell(News::ReadAgain(Shared::Styles));
    }
}

/// Their SVG files, in the same order; None: there is no such icon. Those that would make the answer too long are left out: they are to be
/// asked for again.
#[derive(Clone, PartialEq, Debug)]
pub struct ReadIcons {
    pub names: Vec<String>,
}

impl Question for ReadIcons {
    type Answer = Vec<(String, Option<String>)>;

    fn answer(self, host: &Host) -> Result<Vec<(String, Option<String>)>, Refusal> {
        let snapshot = host.world.read()?;
        let (mut icons, mut size) = (Vec::new(), 0);
        for name in self.names {
            if size >= ONE_ANSWER {
                break;
            }
            let svg = snapshot.icon(&name)?;
            size += name.len() + svg.as_ref().map_or(0, String::len);
            icons.push((name, svg));
        }
        Ok(icons)
    }
}

impl Host {
    /// Those of the program and of the world.
    pub(crate) fn icons(&self) -> store::Result<Icons> {
        match self.tiles.get().and_then(std::sync::Weak::upgrade) {
            Some(tiles) => Ok(tiles.icons().clone()),
            None => Icons::of(&*self.world.read()?),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::live_tests::Test;
    use crate::{AddStyle, Identity, ReadStyles};

    fn svg(path: &str) -> String {
        format!("<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 9 9'><path d='{path}'/></svg>")
    }

    #[test]
    fn a_name_always_draws_the_same() {
        let (test, host) = Test::new();
        let here = host.join(Identity::Here, || ());
        let add = |file_name: &str, svg: &str| here.change(AddIcon { file_name: file_name.into(), svg: svg.into() }).wait();
        let offered = || here.ask(ReadStyles).wait().unwrap().icons;
        let (castle, tower) = (svg("M0 0h9v9z"), svg("M0 0h4v9z"));
        assert!(offered().is_empty());
        assert_eq!(["Castle.svg", "castle.svg", "other.svg"].map(|name| add(name, &castle).unwrap()), ["my/castle"; 3]);
        assert_eq!(add("castle.svg", &tower).unwrap(), "my/castle-2");
        assert!(matches!(add("castle.svg", &svg("")), Err(Refusal::Failed(_))));
        assert_eq!(offered(), ["my/castle", "my/castle-2"]);

        // a style that comes from another world, where the names were given the other way round
        let text = "style Far\ngroup Water\nrule a A\n  for point x=y\n  icon my/castle\nrule b B\n  for point x=z\n  icon my/castle-2\n";
        let drawings = vec![("my/castle".to_string(), tower.clone()), ("my/castle-2".into(), castle.clone()), ("my/unused".into(), svg("M1 1h1v1z"))];
        let word = here.change(AddStyle { style: Style::parse(text).0, drawings }).wait().unwrap();
        let styles = here.ask(ReadStyles).wait().unwrap();
        let style = styles.all.iter().find(|style| style.word == word).unwrap().draft.as_ref().unwrap();
        assert_eq!((style.own_icons().collect::<Vec<_>>(), styles.icons.len()), (vec!["my/castle-2", "my/castle"], 2));

        // only what nothing uses can go, and its name stays taken
        let remove = |name: &str| here.change(RemoveIcon { name: name.into() }).wait();
        assert!(matches!(remove("my/castle"), Err(Refusal::Failed(why)) if why.contains("Far")));
        let mill = svg("M0 0h2v9z");
        assert_eq!((add("mill.svg", &mill).unwrap().as_str(), remove("my/mill"), offered().len()), ("my/mill", Ok(()), 2));
        assert_eq!((add("mill.svg", &svg("M0 0h3v9z")).unwrap().as_str(), add("mill.svg", &mill).unwrap().as_str()), ("my/mill-2", "my/mill"));
        // as anything of the styles
        let alice = host.join(Identity::Account(test.accounts[0]), || ());
        assert!(matches!(alice.change(AddIcon { file_name: "a".into(), svg: mill.into() }).wait(), Err(Refusal::NotAllowed { .. })));
    }
}
