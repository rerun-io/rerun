//! `non_exhaustive`: don't mark our types `#[non_exhaustive]`.
//!
//! It forces a catch-all arm on every `match` outside the defining crate,
//! so the compiler can no longer flag those `match`es when a variant is added.

use ra_ap_syntax::{AstNode as _, SyntaxKind, ast};

use super::Rule;
use crate::{diagnostic::Diagnostic, source::SourceFile};

const NAME: &str = "non_exhaustive";

pub const RULE: Rule = Rule {
    name: NAME,
    check,
    check_markdown: true,
    check_tests: true,
};

fn check(file: &SourceFile, diagnostics: &mut Vec<Diagnostic>) {
    for attr in file.syntax().descendants().filter_map(ast::Attr::cast) {
        // Also catches `#[cfg_attr(…, non_exhaustive)]`.
        let is_non_exhaustive = attr
            .syntax()
            .descendants_with_tokens()
            .any(|element| element.kind() == SyntaxKind::IDENT && element.to_string() == NAME);
        if is_non_exhaustive {
            diagnostics.push(Diagnostic::new(
                NAME,
                attr.syntax().text_range().start(),
                "Don't use `#[non_exhaustive]`: it defeats exhaustive `match`, and blocks struct literals. \
                 See `rerun/CODE_STYLE.md`.",
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::rules::tests::lint_rule;

    fn lint(src: &str) -> Vec<String> {
        lint_rule(super::NAME, src)
    }

    #[test]
    fn attributes() {
        assert_eq!(
            lint("#[non_exhaustive]\nenum E { A }"),
            vec!["1: non_exhaustive"]
        );
        assert_eq!(
            lint("struct S {\n    #[non_exhaustive]\n    a: u8,\n}"),
            vec!["2: non_exhaustive"],
            "anywhere"
        );
        assert_eq!(
            lint("#[cfg_attr(feature = \"x\", non_exhaustive)]\nstruct S;"),
            vec!["1: non_exhaustive"]
        );
        assert_eq!(
            lint("#[allow(clippy::manual_non_exhaustive)]\nenum E { A }"),
            Vec::<String>::new()
        );
        assert_eq!(
            lint("#[doc = \"non_exhaustive\"]\nenum E { A }"),
            Vec::<String>::new()
        );
        assert_eq!(
            lint("fn f() { f.debug_struct(\"S\").finish_non_exhaustive(); }"),
            Vec::<String>::new()
        );
    }
}
