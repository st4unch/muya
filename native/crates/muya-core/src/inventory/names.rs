//! Name and URL reduction (PRD D3, D12, D20): the only code that turns a command line or a
//! URL into something a row may carry. Keep only bounded display text, never arguments or credentials.

use std::path::{Path, PathBuf};

const INTERPRETERS: [&str; 10] = [
    "sh", "bash", "zsh", "node", "python", "python3", "bun", "deno", "uv", "npx",
];
const INLINE_FLAGS: [&str; 6] = ["-c", "-e", "-p", "-m", "--eval", "--print"];

/// Split on whitespace honoring single quotes, double quotes and backslash escapes.
pub fn split_words(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut open = false;
    let mut quote: Option<char> = None;
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        match quote {
            Some(q) if c == q => quote = None,
            Some('"') if c == '\\' => {
                if let Some(n) = chars.next() {
                    cur.push(n);
                }
            }
            Some(_) => cur.push(c),
            None => match c {
                '\'' | '"' => {
                    quote = Some(c);
                    open = true;
                }
                '\\' => {
                    open = true;
                    if let Some(n) = chars.next() {
                        cur.push(n);
                    }
                }
                c if c.is_whitespace() => {
                    if open || !cur.is_empty() {
                        out.push(std::mem::take(&mut cur));
                        open = false;
                    }
                }
                c => {
                    cur.push(c);
                    open = true;
                }
            },
        }
    }
    if open || !cur.is_empty() {
        out.push(cur);
    }
    out
}

fn is_assignment(token: &str) -> bool {
    let Some((name, _)) = token.split_once('=') else {
        return false;
    };
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Index of the first token left after `NAME=value` words and one `env` word.
fn skip_prefix(tokens: &[String]) -> usize {
    let mut i = 0;
    while tokens.get(i).is_some_and(|t| is_assignment(t)) {
        i += 1;
    }
    if tokens.get(i).is_some_and(|t| t == "env") {
        i += 1;
        while tokens.get(i).is_some_and(|t| is_assignment(t)) {
            i += 1;
        }
    }
    i
}

/// Program position (rule 1): the one token where the program must stand, kept whole.
pub fn program_token(s: &str) -> String {
    let tokens = split_words(s);
    let i = skip_prefix(&tokens);
    tokens.get(i).cloned().unwrap_or_default()
}

/// The output check (rule 3): last path segment, 1 to 128 characters of a fixed alphabet.
pub fn safe_basename(token: &str) -> String {
    let seg = token.rsplit('/').next().unwrap_or("");
    let ok = !seg.is_empty()
        && seg.chars().count() <= 128
        && seg
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '@' | '+' | '-'));
    if ok {
        seg.to_string()
    } else {
        String::new()
    }
}

/// Name of the program of an MCP `command` string or an exec-form hook.
pub fn program_name(s: &str) -> String {
    safe_basename(&program_token(s))
}

/// Scheme + host (+ port) of a URL; empty when it does not parse (PRD §2.3).
pub fn url_host(s: &str) -> String {
    let Ok(url) = reqwest::Url::parse(s.trim()) else {
        return String::new();
    };
    let Some(host) = url.host_str() else {
        return String::new();
    };
    match url.port() {
        Some(port) => format!("{}://{host}:{port}", url.scheme()),
        None => format!("{}://{host}", url.scheme()),
    }
}

/// Where relative paths and the `${...}` variables of a hook command resolve.
#[derive(Clone, Debug, Default)]
pub struct HookBase {
    pub home: PathBuf,
    /// Root of project and local settings.
    pub project: Option<PathBuf>,
    /// installPath of a plugin hook.
    pub plugin: Option<PathBuf>,
}

/// Display only the executable or script, never its arguments or environment.
pub(super) fn show_hook(path: &Path, home: &Path) -> String {
    let shown = match path.strip_prefix(home) {
        Ok(rest) if !home.as_os_str().is_empty() => Path::new("~").join(rest),
        _ => path.to_path_buf(),
    };
    hook_text(&shown.to_string_lossy(), 512)
}

pub(super) fn hook_text(text: &str, max: usize) -> String {
    crate::history_search::Mask::absent().hide(text.to_string()).chars()
        .map(|c| if c.is_control() { ' ' } else { c }).take(max).collect()
}

fn expand(token: &str, base: &HookBase) -> String {
    let rest = |prefix: &str| token.strip_prefix(prefix).map(str::to_string);
    let join = |dir: &Path, tail: String| format!("{}{}", dir.display(), tail);
    if token == "~" || token.starts_with("~/") {
        return join(&base.home, token[1..].to_string());
    }
    for var in ["$HOME", "${HOME}"] {
        if let Some(tail) = rest(var).filter(|t| t.is_empty() || t.starts_with('/')) {
            return join(&base.home, tail);
        }
    }
    if let (Some(dir), Some(tail)) = (&base.project, rest("${CLAUDE_PROJECT_DIR}")) {
        return join(dir, tail);
    }
    if let (Some(dir), Some(tail)) = (&base.plugin, rest("${CLAUDE_PLUGIN_ROOT}")) {
        return join(dir, tail);
    }
    token.to_string()
}

#[derive(Debug, Default, PartialEq)]
pub struct Script {
    pub name: String,
    pub path: Option<PathBuf>,
    pub missing: bool,
    /// `path` is what the hook runs, not a file that one of its arguments names.
    pub runs: bool,
}

/// Shell-form hook (rule 2): the first of 8 tokens that names an existing file, or an
/// absolute path in the script's place. Every path tested is pushed to `touched`.
pub fn hook_script(command: &str, base: &HookBase, touched: &mut Vec<PathBuf>) -> Script {
    let tokens = split_words(command);
    let mut i = skip_prefix(&tokens);
    let interpreter = tokens.get(i).is_some_and(|t| INTERPRETERS.contains(&t.rsplit('/').next().unwrap_or("")));
    if interpreter {
        i += 1;
    }
    let candidates: Vec<String> = tokens
        .iter()
        .skip(i)
        .take(8)
        .map(|t| expand(t, base))
        .collect();
    let relative_base = base.project.as_ref().or(base.plugin.as_ref());
    // `node --no-warnings x.js` runs x.js; `curl --netrc-file x` does not run x.
    let before_are_flags = |at: usize| at == 0 || interpreter && candidates[..at].iter().all(|t| t.starts_with('-'));
    for (at, token) in candidates.iter().enumerate() {
        if INLINE_FLAGS.contains(&token.as_str()) {
            return Script::default();
        }
        let path = if token.starts_with('/') {
            PathBuf::from(token)
        } else if let Some(dir) = relative_base {
            dir.join(token)
        } else {
            continue;
        };
        if std::fs::metadata(&path).is_ok_and(|m| m.is_file()) {
            // Only existing paths enter the fingerprint: a probed flag value must not reach the cache.
            touched.push(path.clone());
            return Script {
                name: safe_basename(&path.to_string_lossy()),
                path: Some(path),
                missing: false,
                runs: before_are_flags(at),
            };
        }
    }
    if let Some(first) = candidates.first().filter(|t| t.starts_with('/')) {
        let parent = Path::new(first).parent();
        if parent.is_some_and(|p| p.is_dir()) {
            touched.push(PathBuf::from(first));
            return Script {
                name: safe_basename(first),
                path: Some(PathBuf::from(first)),
                missing: true,
                runs: true,
            };
        }
    }
    Script::default()
}

/// Exec-form hook (`args` present): the program token only, `args` is never read.
pub fn hook_exec(command: &str, base: &HookBase) -> Script {
    let token = expand(&program_token(command), base);
    Script {
        name: safe_basename(&token),
        path: token.starts_with('/').then(|| PathBuf::from(&token)),
        missing: false,
        runs: true,
    }
}
