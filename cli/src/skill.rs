//! Skill management: print SKILL.md.

/// Bundled skill file, embedded at build time.
const SKILL: &str = include_str!("../../skills/skanetrafik/SKILL.md");

/// Print the skill file to stdout.
pub fn print_skill() {
    print!("{SKILL}");
}
