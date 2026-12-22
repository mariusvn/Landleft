//! The words of a command. Each command takes the options it knows; `places` refuses the others.

use std::ops::RangeBounds;
use std::str::FromStr;

pub struct Words {
    command: String,
    left: Vec<String>,
}

impl Words {
    pub fn new(command: &str, words: &[String]) -> Words {
        Words { command: command.into(), left: words.to_vec() }
    }

    /// Whether this option is there.
    pub fn flag(&mut self, option: &str) -> bool {
        let at = self.left.iter().position(|word| word == option);
        at.map(|at| self.left.remove(at)).is_some()
    }

    /// The word after this option.
    pub fn value(&mut self, option: &str) -> Result<Option<String>, String> {
        let Some(at) = self.left.iter().position(|word| word == option) else { return Ok(None) };
        self.left.remove(at);
        if self.left.get(at).is_none_or(|value| value.starts_with("--")) {
            return Err(format!("{option}: value expected"));
        }
        Ok(Some(self.left.remove(at)))
    }

    pub fn number<T: FromStr + PartialOrd>(&mut self, option: &str, accepted: impl RangeBounds<T>, expected: &str) -> Result<Option<T>, String> {
        let read = |value: String| value.parse().ok().filter(|number| accepted.contains(number)).ok_or(format!("{option}: {expected} expected"));
        self.value(option)?.map(read).transpose()
    }

    /// What is left once every option was taken.
    pub fn places(self) -> Result<Vec<String>, String> {
        match self.left.iter().find(|word| word.starts_with("--")) {
            Some(option) => Err(format!("{}: unknown option {option}", self.command)),
            None => Ok(self.left),
        }
    }

    pub fn exactly<const N: usize>(self) -> Result<[String; N], String> {
        let wrong = format!("{}: wrong number of arguments", self.command);
        self.places()?.try_into().map_err(|_| wrong)
    }
}
