//! What somebody is looking for, in the language of [Everything](https://www.voidtools.com/support/everything/searching/).

/// Something a file or folder has to be.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Test {
    /// Has this in its name.
    Name(String),
    /// Has a name that is exactly this, with `*` for any text and `?` for any character.
    Pattern(String),
    /// Has this in its whole path.
    Path(String),
    /// Is a file that ends in one of these.
    Extension(Vec<String>),
    File,
    Folder,
}

/// One of the tests has to be true, or none of them if it is turned around.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Term {
    pub not: bool,
    pub any: Vec<Test>,
}

/// All terms have to be true. The text in them is in small letters.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Query {
    pub terms: Vec<Term>,
}

/// Returns `None` for something we don't understand. It is better to find nothing then.
pub fn parse(text: &str) -> Option<Query> {
    let mut terms: Vec<Term> = vec![];
    // Whether the next item is another possibility for the last term.
    let mut or = false;
    for item in items(text) {
        let Item::Text { not, letters } = item else {
            or = !terms.is_empty();
            continue;
        };
        let mut tests = tests(&letters)?;
        if or || not {
            // More than one test here would need more than one term.
            if tests.len() > 1 || (or && not) {
                return None;
            }
        }
        if or {
            let last = terms.last_mut()?;
            if last.not {
                return None;
            }
            last.any.append(&mut tests);
        } else {
            terms.extend(tests.into_iter().map(|test| Term {
                not,
                any: vec![test],
            }));
        }
        or = false;
    }
    Some(Query { terms })
}

enum Item {
    Or,
    /// Every letter, and whether it was between quotes and so has no special meaning.
    Text {
        not: bool,
        letters: Vec<(char, bool)>,
    },
}

fn items(text: &str) -> Vec<Item> {
    let mut items = vec![];
    let mut quoted = false;
    let mut not = false;
    let mut letters = vec![];
    // The space at the end finishes the last item.
    for letter in text.chars().chain([' ']) {
        match letter {
            '"' => quoted = !quoted,
            ' ' | '|' if !quoted => {
                if !letters.is_empty() {
                    let letters = std::mem::take(&mut letters);
                    items.push(Item::Text { not, letters });
                }
                not = false;
                if letter == '|' {
                    items.push(Item::Or);
                }
            }
            '!' if !quoted && letters.is_empty() => not = true,
            _ => letters.push((letter, quoted)),
        }
    }
    // The closing quote is missing, so the space above became part of the text.
    if quoted {
        letters.pop();
        if !letters.is_empty() {
            items.push(Item::Text { not, letters });
        }
    }
    items
}

fn tests(letters: &[(char, bool)]) -> Option<Vec<Test>> {
    let has = |special: char| letters.contains(&(special, false));
    if has('<') || has('>') {
        return None;
    }
    let text = |letters: &[(char, bool)]| {
        let text: String = letters.iter().map(|(letter, _)| letter).collect();
        small(&text)
    };
    let colon = letters.iter().position(|l| *l == (':', false));
    // A single letter is a drive.
    if let Some(colon) = colon.filter(|c| *c > 1) {
        let rest = &letters[colon + 1..];
        let kind = match text(&letters[..colon]).as_str() {
            "ext" => {
                let list = text(rest);
                let list = list.split(';').map(|e| e.trim_start_matches('.').into());
                return Some(vec![Test::Extension(list.collect())]);
            }
            "path" => {
                let is_plain = !rest.contains(&('*', false)) && !rest.contains(&('?', false));
                return is_plain.then(|| vec![Test::Path(text(rest))]);
            }
            "file" => Test::File,
            "folder" => Test::Folder,
            _ => return None,
        };
        let mut all = vec![kind];
        if !rest.is_empty() {
            all.extend(tests(rest)?);
        }
        return Some(all);
    }
    let has_wildcard = has('*') || has('?');
    let is_path = colon.is_some() || letters.iter().any(|(letter, _)| *letter == '\\');
    let text = text(letters);
    Some(vec![match (is_path, has_wildcard) {
        (true, true) => return None,
        (true, false) => Test::Path(text),
        (false, true) => Test::Pattern(text),
        (false, false) => Test::Name(text),
    }])
}

/// Makes capital and small letters the same.
pub fn small(text: &str) -> String {
    text.chars()
        .map(|letter| {
            let mut small = letter.to_lowercase();
            match (small.next(), small.next()) {
                (Some(one), None) => one,
                _ => letter,
            }
        })
        .collect()
}

/// Whether a name has some text in it. The text has to be in small letters, and the name too, except for
/// those from A to Z.
pub fn contains(name: &str, small: &str) -> bool {
    let (name, small) = (name.as_bytes(), small.as_bytes());
    let Some((first, rest)) = small.split_first() else {
        return true;
    };
    let mut places = name.windows(small.len());
    places.any(|p| p[0].to_ascii_lowercase() == *first && p[1..].eq_ignore_ascii_case(rest))
}

/// Whether the whole text fits a pattern with `*` and `?`. Both have to be in small letters, the text
/// except for those from A to Z.
pub fn fits(pattern: &str, text: &str) -> bool {
    let mut pattern = pattern.chars();
    let mut text = text.chars();
    // What to go back to: behind the last star, with the star taking one more letter each time.
    let mut last_star = None;
    loop {
        let (mut rest, mut left) = (pattern.clone(), text.clone());
        match (rest.next(), left.next()) {
            (Some('*'), _) => {
                pattern = rest;
                last_star = Some((pattern.clone(), text.clone()));
            }
            (Some(wanted), Some(letter))
                if wanted == '?' || wanted == letter.to_ascii_lowercase() =>
            {
                (pattern, text) = (rest, left);
            }
            (None, None) => return true,
            _ => {
                let Some((behind, taken)) = &mut last_star else {
                    return false;
                };
                if taken.next().is_none() {
                    return false;
                }
                (pattern, text) = (behind.clone(), taken.clone());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(test: Test) -> Term {
        Term {
            not: false,
            any: vec![test],
        }
    }
    fn not(test: Test) -> Term {
        Term {
            not: true,
            any: vec![test],
        }
    }
    fn name(text: &str) -> Test {
        Test::Name(text.into())
    }
    fn extension(list: &[&str]) -> Test {
        Test::Extension(list.iter().map(|e| e.to_string()).collect())
    }
    fn terms(text: &str) -> Vec<Term> {
        parse(text).expect(text).terms
    }

    #[test]
    fn every_word_counts() {
        assert_eq!(terms("Tax  2026 "), [one(name("tax")), one(name("2026"))]);
        assert_eq!(terms("ÜBER"), [one(name("über"))]);
        assert_eq!(terms("a.b-c_d"), [one(name("a.b-c_d"))]);
        assert_eq!(terms("  "), []);
    }

    #[test]
    fn quotes_keep_words_together() {
        assert_eq!(
            terms(r#""Tax return" x"#),
            [one(name("tax return")), one(name("x"))]
        );
        assert_eq!(terms(r#""a|b *!""#), [one(name("a|b *!"))]);
        // Somebody is still typing.
        assert_eq!(terms(r#""tax ret"#), [one(name("tax ret"))]);
        assert_eq!(terms(r#""""#), []);
    }

    #[test]
    fn not_and_or() {
        assert_eq!(terms("a !b"), [one(name("a")), not(name("b"))]);
        let either = Term {
            not: false,
            any: vec![name("a"), name("b")],
        };
        assert_eq!(terms("a|b c"), [either.clone(), one(name("c"))]);
        assert_eq!(terms("a | b"), [either]);
        // Unfinished.
        assert_eq!(terms("a !"), [one(name("a"))]);
        assert_eq!(terms("a |"), [one(name("a"))]);
        // Not a or b, which one term can't say.
        assert_eq!(parse("!a|b"), None);
        assert_eq!(parse("a|!b"), None);
    }

    #[test]
    fn stars_and_question_marks_are_about_the_whole_name() {
        assert_eq!(terms("*.TXT"), [one(Test::Pattern("*.txt".into()))]);
        assert_eq!(terms("a?c"), [one(Test::Pattern("a?c".into()))]);
    }

    #[test]
    fn a_backslash_searches_the_path() {
        assert_eq!(terms(r"Docs\tax"), [one(Test::Path(r"docs\tax".into()))]);
        assert_eq!(terms(r"C:\Users"), [one(Test::Path(r"c:\users".into()))]);
        assert_eq!(terms("path:docs"), [one(Test::Path("docs".into()))]);
        assert_eq!(
            terms(r#""C:\My files""#),
            [one(Test::Path(r"c:\my files".into()))]
        );
        assert_eq!(terms("c:"), [one(Test::Path("c:".into()))]);
    }

    /// Vicinae sends these for its categories.
    #[test]
    fn kinds_and_extensions() {
        assert_eq!(terms("folder: src"), [one(Test::Folder), one(name("src"))]);
        assert_eq!(terms("folder:src"), [one(Test::Folder), one(name("src"))]);
        assert_eq!(
            terms("ext:JPG;png cat"),
            [one(extension(&["jpg", "png"])), one(name("cat"))]
        );
        assert_eq!(
            terms("file: !ext:jpg;png"),
            [one(Test::File), not(extension(&["jpg", "png"]))]
        );
        assert_eq!(terms("ext:.jpg"), [one(extension(&["jpg"]))]);
    }

    #[test]
    fn what_we_do_not_know_finds_nothing() {
        for text in [
            "size:>1mb",
            "dm:today",
            "regex:a.b",
            "<a b>",
            "a <b|c>",
            "!folder:x",
            "path:*.txt",
            r"a\*",
        ] {
            assert_eq!(parse(text), None, "{text}");
        }
    }

    #[test]
    fn patterns() {
        for (pattern, text) in [
            ("*.txt", "a.txt"),
            ("*", ""),
            ("a*b*c", "a__b_b__c"),
            ("a?c", "abc"),
            ("?", "图"),
            ("**a", "a"),
            ("*ab", "aab"),
            ("abc", "abc"),
        ] {
            assert!(fits(pattern, text), "{pattern} {text}");
        }
        for (pattern, text) in [
            ("*.txt", "a.txt.bak"),
            ("?", ""),
            ("a*b", "a__c"),
            ("abc", "abcd"),
            ("", "a"),
            ("a?", "a"),
        ] {
            assert!(!fits(pattern, text), "{pattern} {text}");
        }
    }

    /// A slow way to do this would take longer than anybody has.
    #[test]
    fn a_nasty_pattern_is_still_fast() {
        let pattern = "*a".repeat(100) + "b";
        assert!(!fits(&pattern, &"a".repeat(250)));
    }

    #[test]
    fn small_letters() {
        assert_eq!(small("ÀÉ Straße ΑΒΓ Ж"), "àé straße αβγ ж");
        // Windows sees every letter by itself, so nothing becomes two letters.
        assert_eq!(small("İ").chars().count(), 1);
    }

    #[test]
    fn capital_letters_in_names_dont_matter() {
        assert!(contains("Return 2026.PDF", "2026.pdf"));
        assert!(contains("RETURN", "return"));
        assert!(contains("übung.TXT", "g.txt"));
        assert!(contains("anything", ""));
        assert!(!contains("return", "returns"));
        assert!(!contains("return 2025", "2026"));
        assert!(!contains("", "a"));
        assert!(fits("*.pdf", "Return 2026.PDF"));
    }
}
