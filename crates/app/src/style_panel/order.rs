//! Moving and copying rules. Those of a group are not all neighbours in a style, where they are in the order they are drawn.

use map::Rule;

/// Draws a rule just over or under another one of its group. The places the group has among the others stay the same.
pub fn move_beside(rules: &mut [Rule], moved: &str, anchor: &str, is_above: bool) {
    let Some(group) = rules.iter().find(|rule| rule.id == moved).map(|rule| rule.group) else { return };
    let places: Vec<usize> = (0..rules.len()).filter(|&at| rules[at].group == group).collect();
    let mut in_group: Vec<Rule> = places.iter().map(|&at| rules[at].clone()).collect();
    let from = in_group.iter().position(|rule| rule.id == moved).expect("found above");
    let rule = in_group.remove(from);
    let Some(to) = in_group.iter().position(|rule| rule.id == anchor) else { return };
    in_group.insert(to + usize::from(is_above), rule);
    places.into_iter().zip(in_group).for_each(|(at, rule)| rules[at] = rule);
}

/// Copies rules, each over its original, and gives the identities of the copies.
pub fn duplicate(rules: &mut Vec<Rule>, ids: &[String], name_of_copy: impl Fn(&str) -> String) -> Vec<String> {
    let mut copies = Vec::new();
    for id in ids {
        let Some(at) = rules.iter().position(|rule| rule.id == *id) else { continue };
        let free = (2..).map(|number| format!("{id}-{number}")).find(|free| !rules.iter().any(|rule| rule.id == *free)).expect("numbers have no end");
        let copy = Rule { id: free.clone(), name: name_of_copy(&rules[at].name), ..rules[at].clone() };
        rules.insert(at + 1, copy);
        copies.push(free);
    }
    copies
}

#[cfg(test)]
mod tests {
    use super::*;
    use map::Group;
    use store::Geometry;

    fn rules(text: &str) -> Vec<Rule> {
        let rule = |id: &str| Rule::new(id, id, if id.starts_with('w') { Group::Water } else { Group::Roads }, Geometry::Line, vec![]);
        text.split(' ').map(rule).collect()
    }

    fn ids(rules: &[Rule]) -> String {
        rules.iter().map(|rule| rule.id.as_str()).collect::<Vec<_>>().join(" ")
    }

    #[test]
    fn a_rule_moves_among_its_group() {
        for (moved, anchor, is_above, after) in [
            ("a", "c", true, "b w1 c w2 a d"),
            ("a", "c", false, "b w1 a w2 c d"),
            ("d", "a", false, "d w1 a w2 b c"),
            ("b", "a", true, "a w1 b w2 c d"),
            ("w2", "w1", false, "a w2 b w1 c d"),
            // not of its group, or nothing at all
            ("a", "w1", true, "a w1 b w2 c d"),
            ("x", "a", true, "a w1 b w2 c d"),
        ] {
            let mut rules = rules("a w1 b w2 c d");
            move_beside(&mut rules, moved, anchor, is_above);
            assert_eq!(ids(&rules), after, "{moved} {anchor}");
        }
    }

    #[test]
    fn copies_have_their_own_identity() {
        let mut rules = rules("a a-2 b");
        assert_eq!(duplicate(&mut rules, &["a".into(), "x".into(), "b".into()], |name| format!("{name}, copy")), ["a-3", "b-2"]);
        assert_eq!((ids(&rules).as_str(), rules[1].name.as_str()), ("a a-3 a-2 b b-2", "a, copy"));
    }
}
