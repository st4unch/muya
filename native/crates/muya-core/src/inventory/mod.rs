//! Read-only inventory of Claude, Codex and opencode resources (PRD: resources-inventory).
//! The scanner never writes a file; items carry names, hosts and fixed codes, never values.

pub mod claude;
pub mod codex_src;
pub mod lenient;
pub mod model;
pub mod discovery;
pub mod load;
pub mod skills;
pub mod names;
pub mod own;
pub mod opencode_src;
pub mod plugins;
pub mod read;
pub mod resolve;
pub mod scanner;
pub mod source;
pub mod tol;
pub mod tools;
pub mod walk;

#[cfg(test)]
mod testkit;
#[cfg(test)]
mod tests_claude;
#[cfg(test)]
mod tests_codex;
#[cfg(test)]
mod tests_files;
#[cfg(test)]
mod tests_parent;
#[cfg(test)]
mod tests_plugins;
#[cfg(test)]
mod tests_resolver;
#[cfg(test)]
mod tests_scan;
#[cfg(test)]
mod tests_secrets;
#[cfg(test)]
mod tests_synced;
