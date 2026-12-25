//! Takes the values of the Password Store out of what agents get from the histories. This happens to the whole text of a message, before
//! anything looks for words in it, counts or cuts: what a value is made of can then not be asked for piece by piece.
use regex::Regex;
use std::hash::{BuildHasher, RandomState};
use std::sync::LazyLock;
use zeroize::Zeroizing;

/// Shorter values are in every text; `secret_refs::redact` has the same limit.
const SHORTEST: usize = 6;
/// So much of each form is enough to see that a text may hold it.
const HEAD: usize = 16;
/// The same for all: which entry it was, or that it was one at all and not only a text that looks like a key, is nobody's business.
const MASKED: &str = "[masked]";

/// Texts that are a secret by how they look: the only thing that can be masked while the store is locked.
const LOOKS: &str = concat!(
    r"-----BEGIN [A-Z0-9 ]*PRIVATE KEY(?: BLOCK)?-----[\s\S]*?(?:-----END [A-Z0-9 ]*PRIVATE KEY(?: BLOCK)?-----|\z)",
    r"|\beyJ[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]*",
    r"|\b(?:AKIA|ASIA)[A-Z0-9]{16}\b",
    r"|\b(?:gh[oprsu]_|github_pat_|glpat-|xox[a-z]-|AIza|hf_|npm_)[A-Za-z0-9_-]{16,}",
    r"|\b(?:sk|pk|rk)[-_][A-Za-z0-9_-]{16,}",
    r"|(?i:\bbearer|\bbasic)\s+[A-Za-z0-9+/=._~-]{16,}",
);
static KEYS: LazyLock<Regex> = LazyLock::new(|| Regex::new(LOOKS).expect("a fixed pattern"));
/// One that stands right behind a value, where no word begins.
static KEY_HERE: LazyLock<Regex> = LazyLock::new(|| Regex::new(&format!("^(?:{LOOKS})")).expect("a fixed pattern"));

/// What the Password Store could give to mask.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Store {
    /// Its own values are masked too.
    Open,
    /// It has values that nobody can mask now.
    Locked,
    /// This Mac has none.
    Absent,
}

pub struct Mask {
    /// Belongs in the key of everything that is kept of a masked text.
    pub(super) generation: u64,
    pub(super) store: Store,
    /// Every way a value can be written.
    forms: Vec<Zeroizing<String>>,
    any: Option<Regex>,
}

impl Mask {
    /// For a store that is locked.
    pub fn locked() -> Self {
        Self { generation: 1, store: Store::Locked, forms: vec![], any: None }
    }

    /// For a store that is locked while agents still use copies of some entries.
    pub fn locked_with(copies: &[(String, Zeroizing<String>)]) -> Result<Self, String> {
        if copies.is_empty() {
            return Ok(Self::locked());
        }
        let m = Self::of(copies)?;
        Ok(Self { generation: m.generation ^ (1 << 63), store: Store::Locked, ..m })
    }

    /// For a Mac without a store.
    pub fn absent() -> Self {
        Self { store: Store::Absent, ..Self::locked() }
    }

    /// `values`: name and value of every entry.
    pub fn of(values: &[(String, Zeroizing<String>)]) -> Result<Self, String> {
        // One keyed digest of the whole store, never one of a single value. It only has to differ after a change, in this process.
        static KEYED: LazyLock<RandomState> = LazyLock::new(RandomState::new);
        let all: Vec<(&str, &str)> = values.iter().map(|(n, v)| (n.as_str(), v.as_str())).collect();
        let long = values.iter().filter(|(_, v)| v.len() >= SHORTEST);
        let forms: Vec<Zeroizing<String>> = long.flat_map(|(_, v)| crate::secret_refs::variants(v)).map(Zeroizing::new).filter(|f| !f.is_empty()).collect();
        let heads: Vec<String> = forms.iter().map(|f| regex::escape(&f.chars().take(HEAD).collect::<String>())).collect();
        let any = (!heads.is_empty()).then(|| Regex::new(&heads.join("|"))).transpose().map_err(|_| "The values of the Password Store could not be masked.")?;
        Ok(Self { generation: KEYED.hash_one(&all) | 2, store: Store::Open, forms, any })
    }

    /// Values can overlap, with each other and with what looks like a key: everything that any of them covers goes, and what stands there
    /// instead is always the same.
    pub(super) fn hide(&self, text: String) -> String {
        let mut found: Vec<(usize, usize)> = KEYS.find_iter(&text).filter(|m| like_a_key(m.as_str())).map(|m| (m.start(), m.end())).collect();
        if self.any.as_ref().is_some_and(|a| a.is_match(&text)) {
            for form in &self.forms {
                let mut from = 0;
                while let Some(i) = text.get(from..).and_then(|t| t.find(form.as_str())) {
                    let at = from + i;
                    let end = at + form.len();
                    found.push((at, end));
                    found.extend(KEY_HERE.find(&text[end..]).filter(|m| like_a_key(m.as_str())).map(|m| (end, end + m.end())));
                    from = at + text[at..].chars().next().map_or(1, char::len_utf8);
                }
            }
        }
        if found.is_empty() {
            return text;
        }
        found.sort_unstable();
        let (mut out, mut end) = (String::with_capacity(text.len()), 0);
        for (i, (from, to)) in found.into_iter().enumerate() {
            if i == 0 || from > end {
                out.push_str(&text[end..from]);
                out.push_str(MASKED);
            }
            end = end.max(to);
        }
        out.push_str(&text[end..]);
        out
    }
}

/// Words with dashes begin like some keys (`sk-learn-...`), and "basic" is a word.
fn like_a_key(s: &str) -> bool {
    s.starts_with("-----BEGIN") || (s.bytes().any(|b| b.is_ascii_digit()) && s.bytes().any(|b| b.is_ascii_alphabetic()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mask(v: &[(&str, &str)]) -> Mask {
        Mask::of(&v.iter().map(|(n, v)| (n.to_string(), Zeroizing::new(v.to_string()))).collect::<Vec<_>>()).unwrap()
    }

    #[test]
    fn a_value_goes_as_a_whole_however_it_is_written() {
        let m = mask(&[("router", "wombat-Q7\"x"), ("start", "wombat"), ("tail", "x-and-more"), ("no", "abc")]);
        for t in ["is wombat-Q7\"x.", "is wombat-Q7\\\"x.", "is d29tYmF0LVE3Ing=.", "is wombat-Q7%22x."] {
            assert_eq!(m.hide(t.into()), "is [masked].", "{t}");
        }
        assert_eq!(m.hide("wombat-Q7\"x-and-more abc".into()), "[masked] abc", "those that overlap leave no rest");
        assert_eq!(m.hide("ğ wombat ğ wombat".into()), "ğ [masked] ğ [masked]");
    }

    #[test]
    fn what_looks_like_a_key_goes_without_the_store() {
        let m = Mask::locked();
        let body = "Q7W8e9r0T1y2U3i4O5p6";
        for t in [["ghp", "_", body].concat(), ["sk", "-proj-", body].concat(), ["AKIA", "Q7W8E9R0T1Y2U3I4"].concat(), ["eyJ", body, ".", body, ".", body].concat(), format!("Bearer {body}"),
            ["-----BEGIN RSA PRIVATE", " KEY-----\nabc\n-----END RSA PRIVATE", " KEY-----"].concat(), ["-----BEGIN PRIVATE", " KEY-----\ncut"].concat()] {
            assert_eq!(m.hide(format!("a {t}")), "a [masked]", "{t}");
        }
        for t in ["sk-learn-has-a-long-name-here", "basic understanding-of-it", "task-1234567890123456789", "eyJ is how they start"] {
            assert_eq!(m.hide(t.into()), t);
        }
    }

    #[test]
    fn a_copy_that_is_in_use_goes_while_the_store_is_locked() {
        let copy = [("router".to_string(), Zeroizing::new("wombat-Q7x9".to_string()))];
        let m = Mask::locked_with(&copy).unwrap();
        assert_eq!(m.hide("is wombat-Q7x9.".into()), "is [masked].");
        assert!(m.store == Store::Locked && m.generation != Mask::of(&copy).unwrap().generation);
        assert_eq!(Mask::locked_with(&[]).unwrap().generation, Mask::locked().generation);
    }

    /// A guess in a conversation gets the same answer whichever entry it hits, or none that is stored.
    #[test]
    fn what_stands_there_instead_says_nothing_about_the_entry() {
        let key = ["gh", "p_Q7W8e9r0T1y2U3i4O5p6"].concat();
        let m = mask(&[("router", "wombat-Q7x9"), ("printer", "numbat-5520"), ("part", &key[8..20])]);
        for t in ["wombat-Q7x9", "numbat-5520", &key, &format!("wombat-Q7x9{key}")] {
            assert_eq!(m.hide(format!("a {t} b")), "a [masked] b");
        }
    }

    #[test]
    fn the_generation_says_when_the_store_changed() {
        let of = |v: &[(&str, &str)]| mask(v).generation;
        let one = of(&[("a", "first-value")]);
        assert_eq!(one, of(&[("a", "first-value")]));
        for other in [of(&[("a", "other-value")]), of(&[("b", "first-value")]), of(&[("a", "first-value"), ("b", "x")]), of(&[]), Mask::locked().generation] {
            assert_ne!(one, other);
        }
        assert_ne!(of(&[]), Mask::locked().generation);
    }
}
