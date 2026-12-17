//! Tag expressions (spec D6): `,` = AND, `|` = OR, OR binds tighter.
//! `rock|metal,live` = (rock OR metal) AND live. The parsed form is CNF.

use std::fmt;
use std::str::FromStr;

use rusqlite::params_from_iter;

use crate::{Error, Library, Result, SongId, normalize_tag};

/// A parsed tag expression: an AND of clauses, each an OR of tags.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TagExpr {
    clauses: Vec<Vec<String>>,
}

impl TagExpr {
    /// Parses an expression. Tags are normalized like stored tags; empty terms are rejected.
    pub fn parse(s: &str) -> Result<Self> {
        let mut clauses: Vec<Vec<String>> = Vec::new();
        for clause in s.split(',') {
            let mut ors = clause
                .split('|')
                .map(normalize_tag)
                .collect::<Result<Vec<_>>>()
                .map_err(|_| Error::InvalidTag(s.into(), "empty term in tag expression"))?;
            ors.sort();
            ors.dedup();
            if !clauses.contains(&ors) {
                clauses.push(ors);
            }
        }
        Ok(Self { clauses })
    }

    /// AND of ORs.
    pub fn clauses(&self) -> &[Vec<String>] {
        &self.clauses
    }
}

impl FromStr for TagExpr {
    type Err = Error;
    fn from_str(s: &str) -> Result<Self> {
        Self::parse(s)
    }
}

impl fmt::Display for TagExpr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let parts: Vec<String> = self.clauses.iter().map(|c| c.join("|")).collect();
        f.write_str(&parts.join(","))
    }
}

impl TagExpr {
    /// Appends one `AND EXISTS (...)` per clause to a `WHERE` on `songs`.
    pub(crate) fn push_sql<'a>(&'a self, sql: &mut String, args: &mut Vec<&'a str>) {
        for clause in &self.clauses {
            let marks = vec!["?"; clause.len()].join(", ");
            sql.push_str(&format!(
                " AND EXISTS (SELECT 1 FROM song_tags WHERE song_id = songs.id AND tag IN ({marks}))"
            ));
            args.extend(clause.iter().map(String::as_str));
        }
    }
}

impl Library {
    /// Ids of non-missing songs matching `expr`, ordered by id.
    pub fn matching_ids(&self, expr: &TagExpr) -> Result<Vec<SongId>> {
        let mut sql = String::from("SELECT id FROM songs WHERE missing = 0");
        let mut args: Vec<&str> = Vec::new();
        expr.push_sql(&mut sql, &mut args);
        sql.push_str(" ORDER BY id");
        let mut st = self.conn.prepare(&sql)?;
        let rows = st.query_map(params_from_iter(args), |r| r.get(0).map(SongId))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Ids of every non-missing song, ordered by id.
    pub fn all_playable_ids(&self) -> Result<Vec<SongId>> {
        let mut st = self
            .conn
            .prepare_cached("SELECT id FROM songs WHERE missing = 0 ORDER BY id")?;
        let rows = st.query_map([], |r| r.get(0).map(SongId))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::tests::new_song;

    fn cnf(s: &str) -> Vec<Vec<String>> {
        TagExpr::parse(s).unwrap().clauses
    }

    fn v(c: &[&[&str]]) -> Vec<Vec<String>> {
        c.iter()
            .map(|o| o.iter().map(|t| t.to_string()).collect())
            .collect()
    }

    #[test]
    fn parse_precedence_and_normalization() {
        assert_eq!(cnf("rock"), v(&[&["rock"]]));
        assert_eq!(cnf("rock,live"), v(&[&["rock"], &["live"]]));
        assert_eq!(
            cnf("Rock | metal , LIVE"),
            v(&[&["metal", "rock"], &["live"]])
        );
        assert_eq!(cnf("a|a,a|a"), v(&[&["a"]]));
        assert_eq!(cnf("hip hop|jazz"), v(&[&["hip hop", "jazz"]]));
    }

    #[test]
    fn parse_rejects_empty_terms() {
        for bad in [
            "",
            " ",
            "rock,",
            ",rock",
            "rock,,live",
            "rock|",
            "|rock",
            "a| ,b",
        ] {
            assert!(TagExpr::parse(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn display_roundtrip() {
        let e: TagExpr = "Rock|metal, live".parse().unwrap();
        assert_eq!(e.to_string(), "metal|rock,live");
        assert_eq!(TagExpr::parse(&e.to_string()).unwrap(), e);
    }

    #[test]
    fn query() {
        let mut lib = Library::open_in_memory().unwrap();
        let mut add = |p: &str, tags: &[&str]| {
            let id = lib.insert_song(&new_song(p)).unwrap();
            lib.set_tags(id, tags).unwrap();
            id
        };
        let rock_live = add("1", &["rock", "live"]);
        let metal_live = add("2", &["metal", "live"]);
        let rock = add("3", &["rock"]);
        let jazz_live = add("4", &["jazz", "live"]);
        let gone = add("5", &["rock", "live"]);
        lib.set_missing(gone, true).unwrap();

        let m = |s: &str| lib.matching_ids(&TagExpr::parse(s).unwrap()).unwrap();
        assert_eq!(m("rock"), vec![rock_live, rock]);
        assert_eq!(m("rock,live"), vec![rock_live]);
        assert_eq!(m("rock|metal"), vec![rock_live, metal_live, rock]);
        assert_eq!(m("rock|metal,live"), vec![rock_live, metal_live]);
        assert_eq!(m("live,jazz|metal"), vec![metal_live, jazz_live]);
        assert_eq!(m("LIVE"), vec![rock_live, metal_live, jazz_live]);
        assert!(m("pop").is_empty());

        assert_eq!(
            lib.all_playable_ids().unwrap(),
            vec![rock_live, metal_live, rock, jazz_live]
        );
    }
}
