//! A command's arguments: words, `--name value` options and bare `--name` flags.

use std::collections::{HashMap, VecDeque};

use serde_json::{Value, json};

/// Options without a value.
const FLAGS: &[&str] = &["schematic", "archive", "new", "board"];
/// Options with one.
const OPTIONS: &[&str] = &["out", "rotate", "side", "sheet", "layer", "width", "value"];

/// What followed the command's name.
#[derive(Default)]
pub struct Args {
    words: VecDeque<String>,
    options: HashMap<String, String>,
    /// `-h` or `--help` was among them.
    pub help: bool,
}

impl Args {
    /// Split `argv` into words and options. After `--` everything is a word. An unknown option,
    /// or one missing its value, is an error.
    pub fn parse(mut argv: impl Iterator<Item = String>) -> Result<Self, String> {
        let mut args = Self::default();
        while let Some(arg) = argv.next() {
            if arg == "--" {
                args.words.extend(argv);
                break;
            }
            if matches!(arg.as_str(), "-h" | "--help") {
                args.help = true;
                continue;
            }
            let Some(option) = arg.strip_prefix("--") else {
                args.words.push_back(arg);
                continue;
            };
            let (name, value) = match option.split_once('=') {
                Some((name, value)) => (name, Some(value.to_owned())),
                None => (option, None),
            };
            let value = if FLAGS.contains(&name) {
                String::new()
            } else if OPTIONS.contains(&name) {
                value.or_else(|| argv.next()).ok_or_else(|| format!("--{name} needs a value"))?
            } else {
                return Err(format!("unknown option --{name} (put `--` before text that starts with --)"));
            };
            args.options.insert(name.to_owned(), value);
        }
        Ok(args)
    }

    /// The next word, which has to be there: `what` it is.
    pub fn next(&mut self, what: &str) -> Result<String, String> {
        self.next_if_any().ok_or_else(|| format!("missing {what}"))
    }

    /// The next word, if there is one.
    pub fn next_if_any(&mut self) -> Option<String> {
        self.words.pop_front()
    }

    /// The value of `--name`, if given.
    pub fn option(&mut self, name: &str) -> Option<String> {
        self.options.remove(name)
    }

    /// Whether `--name` was given.
    pub fn flag(&mut self, name: &str) -> bool {
        self.options.remove(name).is_some()
    }

    /// Nothing may be left over: an argument that does nothing is a mistake to hear about.
    pub fn finish(&self) -> Result<(), String> {
        if let Some(word) = self.words.front() {
            return Err(format!("{word:?} is one argument too many (put text with spaces in quotes)"));
        }
        match self.options.keys().next() {
            Some(name) => Err(format!("--{name} has no meaning here")),
            None => Ok(()),
        }
    }
}

/// `value` as the schema `property` wants it: text where text is meant, else JSON when it is that.
pub fn typed(property: &Value, value: &str) -> Value {
    if property["type"] == "string" {
        return json!(value);
    }
    serde_json::from_str(value).unwrap_or_else(|_| json!(value))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Parse borrowed words as the shell would pass them.
    fn parse(args: &[&str]) -> Result<Args, String> {
        Args::parse(args.iter().map(ToString::to_string))
    }

    #[test]
    fn options_may_stand_anywhere_and_leftovers_are_refused() {
        let mut args = parse(&["R1", "--schematic", "10", "--rotate", "90"]).unwrap_or_default();
        assert_eq!(args.next("part"), Ok("R1".into()));
        assert_eq!(args.next("x"), Ok("10".into()));
        assert!(args.finish().is_err(), "nobody asked for the rotation yet");
        assert!(args.flag("schematic"));
        assert_eq!(args.option("rotate"), Some("90".into()));
        assert!(args.finish().is_ok());
        assert!(parse(&["--colour", "red"]).is_err());
        assert!(parse(&["--rotate"]).is_err());
    }

    #[test]
    fn a_negative_number_is_a_word_and_text_stays_text() {
        let mut args = parse(&["-5.08"]).unwrap_or_default();
        assert_eq!(args.next("x"), Ok("-5.08".into()));
        assert_eq!(typed(&json!({"type": "string"}), "007"), json!("007"));
        assert_eq!(typed(&json!({"type": "integer"}), "7"), json!(7));
    }
}
