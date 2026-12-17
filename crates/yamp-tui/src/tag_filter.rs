//! Tag terms in the Library filter row (spec 014 D2–D4).
//!
//! The query splits into tokens on spaces outside double quotes. `#a|b` is a tag term
//! (song has a OR b), `-#a|b` a negated one; every other token is fuzzy text. Tag terms AND
//! together. Tags compare exactly after the library's normalization (trim + lowercase).
//! Incomplete terms (`#`, `-#`, an empty alternative, an unclosed quote) are dropped.

/// One tag term: the song has any of `alts` (or, negated, none of them).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Term {
    pub negated: bool,
    pub alts: Vec<String>,
}

/// A parsed filter query.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Parsed {
    /// The text tokens, joined by single spaces (for the fuzzy matcher).
    pub text: String,
    pub terms: Vec<Term>,
}

impl Parsed {
    /// Whether a song with these tags passes every tag term.
    pub fn matches<S: AsRef<str>>(&self, tags: &[S]) -> bool {
        self.terms.iter().all(|t| {
            let hit = t
                .alts
                .iter()
                .any(|a| tags.iter().any(|tag| normalize(tag.as_ref()) == *a));
            hit != t.negated
        })
    }
}

/// The library's tag normalization.
fn normalize(tag: &str) -> String {
    tag.trim().to_lowercase()
}

/// A raw token: its text and whether a quote was left open.
struct Token<'a> {
    raw: &'a str,
    open_quote: bool,
}

/// Splits on spaces outside double quotes; empty tokens are skipped.
fn tokens(query: &str) -> Vec<Token<'_>> {
    let mut out = Vec::new();
    let mut start = None;
    let mut quoted = false;
    for (i, c) in query.char_indices() {
        match c {
            '"' => {
                quoted = !quoted;
                start.get_or_insert(i);
            }
            c if c.is_whitespace() && !quoted => {
                if let Some(s) = start.take() {
                    out.push(Token {
                        raw: &query[s..i],
                        open_quote: false,
                    });
                }
            }
            _ => {
                start.get_or_insert(i);
            }
        }
    }
    if let Some(s) = start {
        out.push(Token {
            raw: &query[s..],
            open_quote: quoted,
        });
    }
    out
}

/// `(negated, body)` for a tag token (`#…` / `-#…`), else `None`.
fn tag_body(raw: &str) -> Option<(bool, &str)> {
    if let Some(b) = raw.strip_prefix("-#") {
        Some((true, b))
    } else {
        raw.strip_prefix('#').map(|b| (false, b))
    }
}

/// Splits a term body on `|` outside quotes, quotes removed.
fn alternatives(body: &str) -> Vec<String> {
    let mut alts = vec![String::new()];
    let mut quoted = false;
    for c in body.chars() {
        match c {
            '"' => quoted = !quoted,
            '|' if !quoted => alts.push(String::new()),
            c => alts.last_mut().unwrap().push(c),
        }
    }
    alts
}

pub fn parse(query: &str) -> Parsed {
    let mut text = Vec::new();
    let mut terms = Vec::new();
    for tok in tokens(query) {
        let Some((negated, body)) = tag_body(tok.raw) else {
            text.push(tok.raw);
            continue;
        };
        if tok.open_quote {
            continue;
        }
        let alts: Vec<String> = alternatives(body).iter().map(|a| normalize(a)).collect();
        if alts.iter().any(String::is_empty) {
            continue;
        }
        terms.push(Term { negated, alts });
    }
    Parsed {
        text: text.join(" "),
        terms,
    }
}

/// Known tags completing the tag being typed: the last token is an unquoted `#prefix` /
/// `-#prefix` (its last `|` alternative), non-empty and not itself a known tag. Sorted,
/// without duplicates.
pub fn hint<S: AsRef<str>>(query: &str, known: &[S]) -> Vec<String> {
    if query.ends_with(char::is_whitespace) {
        return Vec::new();
    }
    let Some(last) = tokens(query).pop() else {
        return Vec::new();
    };
    let Some((_, body)) = tag_body(last.raw) else {
        return Vec::new();
    };
    let prefix = body.rsplit('|').next().unwrap_or_default();
    if prefix.is_empty() || prefix.contains('"') || body.contains('"') {
        return Vec::new();
    }
    let prefix = prefix.to_lowercase();
    let mut out: Vec<String> = known.iter().map(|t| normalize(t.as_ref())).collect();
    if out.contains(&prefix) {
        return Vec::new();
    }
    out.retain(|t| t.starts_with(&prefix));
    out.sort();
    out.dedup();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn term(negated: bool, alts: &[&str]) -> Term {
        Term {
            negated,
            alts: alts.iter().map(|s| s.to_string()).collect(),
        }
    }

    #[test]
    fn splits_text_and_tag_terms() {
        let p = parse("  love  #Rock -#live song ");
        assert_eq!(p.text, "love song");
        assert_eq!(p.terms, vec![term(false, &["rock"]), term(true, &["live"])]);
        assert_eq!(parse("").terms, vec![]);
        assert_eq!(parse("a-#b").text, "a-#b", "only a leading # makes a term");
    }

    #[test]
    fn alternatives_and_quotes() {
        assert_eq!(
            parse("#rock|metal").terms,
            vec![term(false, &["rock", "metal"])]
        );
        assert_eq!(parse("#\"hip hop\"").terms, vec![term(false, &["hip hop"])]);
        assert_eq!(
            parse("#\"hip hop\"|jazz x").terms,
            vec![term(false, &["hip hop", "jazz"])]
        );
        assert_eq!(
            parse("-#\"a|b\"|c").terms,
            vec![term(true, &["a|b", "c"])],
            "| inside quotes is part of the tag"
        );
        assert_eq!(parse("\"two words\" #x").text, "\"two words\"");
    }

    #[test]
    fn incomplete_terms_are_dropped() {
        for q in [
            "#",
            "-#",
            "#rock|",
            "#|rock",
            "#\"hip hop",
            "#\"\"",
            "#\"hip hop\"|",
        ] {
            let p = parse(q);
            assert_eq!(p, Parsed::default(), "{q}");
        }
        // The rest of the query still applies.
        let p = parse("x #rock #");
        assert_eq!((p.text.as_str(), p.terms.len()), ("x", 1));
    }

    #[test]
    fn matching() {
        let tags = ["rock", "Live", "hip hop"];
        let m = |q: &str| parse(q).matches(&tags);
        assert!(m("#rock"));
        assert!(m("#ROCK"), "normalized");
        assert!(!m("#roc"), "exact, no prefix");
        assert!(m("#jazz|rock"));
        assert!(!m("#jazz"), "unknown tag matches nothing");
        assert!(m("#rock #live"));
        assert!(!m("#rock -#live"));
        assert!(!m("-#jazz|live"));
        assert!(m("-#jazz"));
        assert!(m("#\"hip hop\"|jazz"));
        assert!(m("text only"), "no terms: every song");
        assert!(!parse("#rock").matches::<&str>(&[]));
    }

    #[test]
    fn hints() {
        let known = ["rock", "rockabilly", "Live", "jazz", "rock"];
        let h = |q: &str| hint(q, &known);
        assert_eq!(h("#ro"), ["rock", "rockabilly"]);
        assert_eq!(h("x -#L"), ["live"]);
        assert_eq!(h("#jazz|ro"), ["rock", "rockabilly"]);
        assert!(h("#rock").is_empty(), "already a known tag");
        assert!(h("#").is_empty());
        assert!(h("#jazz|").is_empty());
        assert!(h("#ro ").is_empty(), "not the last token any more");
        assert!(h("#\"ro").is_empty(), "quoted");
        assert!(h("ro").is_empty(), "text");
        assert!(h("#zz").is_empty());
    }
}
