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
const KEY: &str = "[masked key]";

/// Texts that are a secret by how they look: the only thing that can be masked while the store is locked.
static KEYS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"-----BEGIN [A-Z0-9 ]*PRIVATE KEY(?: BLOCK)?-----[\s\S]*?(?:-----END [A-Z0-9 ]*PRIVATE KEY(?: BLOCK)?-----|\z)",
        r"|\beyJ[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]*",
        r"|\b(?:AKIA|ASIA)[A-Z0-9]{16}\b",
        r"|\b(?:gh[oprsu]_|github_pat_|glpat-|xox[a-z]-|AIza|hf_|npm_)[A-Za-z0-9_-]{16,}",
        r"|\b(?:sk|pk|rk)[-_][A-Za-z0-9_-]{16,}",
        r"|(?i:\bbearer|\bbasic)\s+[A-Za-z0-9+/=._~-]{16,}",
    ))
    .expect("a fixed pattern")
});

pub struct Mask {
    /// Belongs in the key of everything that is kept of a masked text.
    pub(super) generation: u64,
    /// The store was open, so its own values are masked too.
    pub(super) store: bool,
    /// Every way a value can be written, and whose it is.
    forms: Vec<(Zeroizing<String>, usize)>,
    names: Vec<String>,
    any: Option<Regex>,
}

impl Mask {
    /// For a store that is locked.
    pub fn patterns() -> Self {
        Self { generation: 1, store: false, forms: vec![], names: vec![], any: None }
    }

    /// `values`: name and value of every entry.
    pub fn of(values: &[(String, Zeroizing<String>)]) -> Result<Self, String> {
        // One keyed digest of the whole store, never one of a single value. It only has to differ after a change, in this process.
        static KEYED: LazyLock<RandomState> = LazyLock::new(RandomState::new);
        let all: Vec<(&str, &str)> = values.iter().map(|(n, v)| (n.as_str(), v.as_str())).collect();
        let long = || values.iter().enumerate().filter(|(_, (_, v))| v.len() >= SHORTEST);
        let forms: Vec<(Zeroizing<String>, usize)> = long().flat_map(|(i, (_, v))| crate::secret_refs::variants(v).into_iter().map(move |f| (Zeroizing::new(f), i))).filter(|(f, _)| !f.is_empty()).collect();
        let heads: Vec<String> = forms.iter().map(|(f, _)| regex::escape(&f.chars().take(HEAD).collect::<String>())).collect();
        let any = (!heads.is_empty()).then(|| Regex::new(&heads.join("|"))).transpose().map_err(|_| "The values of the Password Store could not be masked.")?;
        Ok(Self { generation: KEYED.hash_one(&all) | 2, store: true, names: values.iter().map(|(n, _)| n.clone()).collect(), forms, any })
    }

    pub(super) fn hide(&self, text: String) -> String {
        let text = if self.any.as_ref().is_some_and(|a| a.is_match(&text)) { self.values(&text) } else { text };
        match KEYS.replace_all(&text, |c: &regex::Captures| if like_a_key(&c[0]) { KEY.to_owned() } else { c[0].to_owned() }) {
            std::borrow::Cow::Borrowed(_) => text,
            std::borrow::Cow::Owned(t) => t,
        }
    }

    /// Values can overlap, as when one is the start of another: everything that any of them covers goes.
    fn values(&self, text: &str) -> String {
        let mut found: Vec<(usize, usize, usize)> = Vec::new();
        for (form, whose) in &self.forms {
            let mut from = 0;
            while let Some(i) = text.get(from..).and_then(|t| t.find(form.as_str())) {
                let at = from + i;
                found.push((at, at + form.len(), *whose));
                from = at + text[at..].chars().next().map_or(1, char::len_utf8);
            }
        }
        found.sort_unstable_by_key(|(from, to, _)| (*from, std::cmp::Reverse(*to)));
        let (mut out, mut end) = (String::with_capacity(text.len()), 0);
        for (from, to, whose) in found {
            if from >= end {
                out.push_str(&text[end..from]);
                out.push_str(&crate::secret_refs::placeholder(&self.names[whose]));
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
            assert_eq!(m.hide(t.into()), "is {{muya-secret:router}}.", "{t}");
        }
        assert_eq!(m.hide("wombat-Q7\"x-and-more abc".into()), "{{muya-secret:router}} abc", "those that overlap leave no rest");
        assert_eq!(m.hide("ğ wombat ğ wombat".into()), "ğ {{muya-secret:start}} ğ {{muya-secret:start}}");
    }

    #[test]
    fn what_looks_like_a_key_goes_without_the_store() {
        let m = Mask::patterns();
        let body = "Q7W8e9r0T1y2U3i4O5p6";
        for t in [["ghp", "_", body].concat(), ["sk", "-proj-", body].concat(), ["AKIA", "Q7W8E9R0T1Y2U3I4"].concat(), ["eyJ", body, ".", body, ".", body].concat(), format!("Bearer {body}"),
            ["-----BEGIN RSA PRIVATE", " KEY-----\nabc\n-----END RSA PRIVATE", " KEY-----"].concat(), ["-----BEGIN PRIVATE", " KEY-----\ncut"].concat()] {
            assert_eq!(m.hide(format!("a {t}")), "a [masked key]", "{t}");
        }
        for t in ["sk-learn-has-a-long-name-here", "basic understanding-of-it", "task-1234567890123456789", "eyJ is how they start"] {
            assert_eq!(m.hide(t.into()), t);
        }
    }

    #[test]
    fn the_generation_says_when_the_store_changed() {
        let of = |v: &[(&str, &str)]| mask(v).generation;
        let one = of(&[("a", "first-value")]);
        assert_eq!(one, of(&[("a", "first-value")]));
        for other in [of(&[("a", "other-value")]), of(&[("b", "first-value")]), of(&[("a", "first-value"), ("b", "x")]), of(&[]), Mask::patterns().generation] {
            assert_ne!(one, other);
        }
        assert_ne!(of(&[]), Mask::patterns().generation);
    }
}
