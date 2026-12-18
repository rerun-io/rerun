//! `non_additive_feature`: Cargo features should be purely additive.
//!
//! `not(feature = "…")` can make behavior differ between default features and `--all-features`.
//! `#[cfg_attr(not(feature = "…"), allow(…))]` and `expect(…)` are exempt because lint attributes
//! do not change runtime behavior.

use ra_ap_syntax::{
    AstNode as _, NodeOrToken, SyntaxKind, SyntaxNode, SyntaxToken, T, TextSize, ast,
};

use super::{Rule, macro_invocations};
use crate::{diagnostic::Diagnostic, source::SourceFile};

const NAME: &str = "non_additive_feature";

const MESSAGE: &str = "Cargo features should be purely additive: avoid `not(feature = …)` so \
                       behavior does not change under `--all-features`.";

pub const RULE: Rule = Rule {
    name: NAME,
    check,
    check_markdown: false,
    check_tests: true,
};

fn check(file: &SourceFile, diagnostics: &mut Vec<Diagnostic>) {
    for attr in file.syntax().descendants().filter_map(ast::Attr::cast) {
        let tokens = non_trivia_tokens(attr.syntax());
        // Strip leading `#`, optional `!`, `[`, and trailing `]`.
        let mut start = 0;
        if tokens.get(start).is_some_and(|tok| tok.kind() == T![#]) {
            start += 1;
        }
        if tokens.get(start).is_some_and(|tok| tok.kind() == T![!]) {
            start += 1;
        }
        if tokens.get(start).is_some_and(|tok| tok.kind() == T!['[']) {
            start += 1;
        }
        let end = if tokens.last().is_some_and(|tok| tok.kind() == T![']']) {
            tokens.len() - 1
        } else {
            tokens.len()
        };
        if start >= end {
            continue;
        }
        let inner = &tokens[start..end];
        let Some(first) = inner.first() else {
            continue;
        };
        if first.text() == "cfg" {
            if let Some(args) = strip_outer_parens(&inner[1..])
                && let Some(offset) = find_not_feature(args, false)
            {
                diagnostics.push(Diagnostic::new(NAME, offset, MESSAGE));
            }
        } else if first.text() == "cfg_attr"
            && let Some(args) = strip_outer_parens(&inner[1..])
        {
            check_cfg_attr(args, diagnostics);
        }
    }

    for inv in macro_invocations(file) {
        if inv.qualified_name == "cfg" || inv.qualified_name.ends_with("::cfg") {
            let tokens = non_trivia_tokens(inv.token_tree.syntax());
            if let Some(args) = strip_outer_delims(&tokens)
                && let Some(offset) = find_not_feature(args, false)
            {
                diagnostics.push(Diagnostic::new(NAME, offset, MESSAGE));
            }
        } else if inv.qualified_name == "cfg_select" || inv.qualified_name.ends_with("::cfg_select")
        {
            let tokens = non_trivia_tokens(inv.token_tree.syntax());
            if let Some(args) = strip_outer_delims(&tokens) {
                check_cfg_select(args, diagnostics);
            }
        }
    }
}

/// Check `#[cfg_attr(pred, attr1, …)]`, skipping when every applied attribute is a lint attribute.
fn check_cfg_attr(args: &[SyntaxToken], diagnostics: &mut Vec<Diagnostic>) {
    let parts = split_top_level_commas(args);
    let Some((pred, applied)) = parts.split_first() else {
        return;
    };
    if !applied.is_empty() && applied.iter().all(|part| is_lint_attr(part)) {
        return;
    }
    if let Some(offset) = find_not_feature(pred, false) {
        diagnostics.push(Diagnostic::new(NAME, offset, MESSAGE));
    }
}

/// Check each predicate before `=>` in `cfg_select! { pred => expr, … }`.
fn check_cfg_select(tokens: &[SyntaxToken], diagnostics: &mut Vec<Diagnostic>) {
    let mut i = 0;
    while i < tokens.len() {
        let start = i;
        let mut depth: usize = 0;
        while i + 1 < tokens.len() {
            if depth == 0 && tokens[i].kind() == T![=] && tokens[i + 1].kind() == T![>] {
                break;
            }
            depth = update_depth(depth, tokens[i].kind());
            i += 1;
        }
        if i + 1 >= tokens.len() {
            break;
        }
        if let Some(offset) = find_not_feature(&tokens[start..i], false) {
            diagnostics.push(Diagnostic::new(NAME, offset, MESSAGE));
        }
        // Advance past `=>` and the arm body.
        i += 2;
        if i < tokens.len() && tokens[i].kind() == T!['{'] {
            i = matching_close(tokens, i) + 1;
            if i < tokens.len() && tokens[i].kind() == T![,] {
                i += 1;
            }
        } else {
            let mut body_depth: usize = 0;
            while i < tokens.len() {
                if body_depth == 0 && tokens[i].kind() == T![,] {
                    i += 1;
                    break;
                }
                body_depth = update_depth(body_depth, tokens[i].kind());
                i += 1;
            }
        }
    }
}

fn is_lint_attr(tokens: &[SyntaxToken]) -> bool {
    tokens
        .first()
        .is_some_and(|tok| matches!(tok.text(), "allow" | "expect" | "warn" | "deny" | "forbid"))
}

fn non_trivia_tokens(node: &SyntaxNode) -> Vec<SyntaxToken> {
    node.descendants_with_tokens()
        .filter_map(NodeOrToken::into_token)
        .filter(|tok| !tok.kind().is_trivia())
        .collect()
}

fn strip_outer_parens(tokens: &[SyntaxToken]) -> Option<&[SyntaxToken]> {
    if tokens.len() >= 2
        && tokens.first().is_some_and(|tok| tok.kind() == T!['('])
        && tokens.last().is_some_and(|tok| tok.kind() == T![')'])
    {
        Some(&tokens[1..tokens.len() - 1])
    } else {
        None
    }
}

fn strip_outer_delims(tokens: &[SyntaxToken]) -> Option<&[SyntaxToken]> {
    if tokens.len() >= 2
        && tokens
            .first()
            .is_some_and(|tok| matches!(tok.kind(), T!['('] | T!['['] | T!['{']))
        && tokens
            .last()
            .is_some_and(|tok| matches!(tok.kind(), T![')'] | T![']'] | T!['}']))
    {
        Some(&tokens[1..tokens.len() - 1])
    } else {
        None
    }
}

fn update_depth(depth: usize, kind: SyntaxKind) -> usize {
    match kind {
        T!['('] | T!['['] | T!['{'] => depth + 1,
        T![')'] | T![']'] | T!['}'] => depth.saturating_sub(1),
        _ => depth,
    }
}

fn matching_close(tokens: &[SyntaxToken], open_index: usize) -> usize {
    let mut depth: usize = 0;
    for (i, tok) in tokens.iter().enumerate().skip(open_index) {
        depth = update_depth(depth, tok.kind());
        if depth == 0 {
            return i;
        }
    }
    tokens.len().saturating_sub(1)
}

fn split_top_level_commas(tokens: &[SyntaxToken]) -> Vec<&[SyntaxToken]> {
    let mut parts = Vec::new();
    let mut start = 0;
    let mut depth: usize = 0;
    for (i, tok) in tokens.iter().enumerate() {
        if depth == 0 && tok.kind() == T![,] {
            if start < i {
                parts.push(&tokens[start..i]);
            }
            start = i + 1;
        } else {
            depth = update_depth(depth, tok.kind());
        }
    }
    if start < tokens.len() {
        parts.push(&tokens[start..]);
    }
    parts
}

fn find_not_feature(tokens: &[SyntaxToken], in_not: bool) -> Option<TextSize> {
    let mut i = 0;
    while i < tokens.len() {
        let tok = &tokens[i];
        if in_not
            && tok.text() == "feature"
            && tokens.get(i + 1).is_some_and(|next| next.kind() == T![=])
        {
            return Some(tok.text_range().start());
        }
        if tok.text() == "not" && tokens.get(i + 1).is_some_and(|next| next.kind() == T!['(']) {
            let close = matching_close(tokens, i + 1);
            if find_not_feature(&tokens[i + 2..close], true).is_some() {
                return Some(tok.text_range().start());
            }
            i = close + 1;
            continue;
        }
        i += 1;
    }
    None
}

#[cfg(test)]
mod tests {
    use crate::rules::tests::lint_rule;

    fn lint(src: &str) -> Vec<String> {
        lint_rule(super::NAME, src)
    }

    #[test]
    fn cfg_not_feature() {
        assert_eq!(
            lint("#[cfg(not(feature = \"foo\"))]\nfn f() {}"),
            vec!["1: non_additive_feature"]
        );
        assert_eq!(
            lint("#[cfg(all(not(target_arch = \"wasm32\"), not(feature = \"foo\")))]\nfn f() {}"),
            vec!["1: non_additive_feature"]
        );
        assert_eq!(
            lint("#[cfg(not(any(feature = \"a\", feature = \"b\")))]\nfn f() {}"),
            vec!["1: non_additive_feature"]
        );
        assert_eq!(
            lint("#[cfg(all(not(target_arch = \"wasm32\"), feature = \"foo\"))]\nfn f() {}"),
            Vec::<String>::new(),
            "`feature` outside `not(…)` is fine"
        );
        assert_eq!(
            lint("#[cfg(feature = \"foo\")]\nfn f() {}"),
            Vec::<String>::new()
        );
    }

    #[test]
    fn cfg_attr_lint_exempt() {
        assert_eq!(
            lint("#[cfg_attr(not(feature = \"foo\"), expect(dead_code))]\nfn f() {}"),
            Vec::<String>::new()
        );
        assert_eq!(
            lint("#[cfg_attr(not(feature = \"foo\"), allow(unused_variables))]\nfn f() {}"),
            Vec::<String>::new()
        );
        assert_eq!(
            lint("#[cfg_attr(not(feature = \"foo\"), clap(long))]\nstruct S;"),
            vec!["1: non_additive_feature"]
        );
    }

    #[test]
    fn cfg_macro_and_cfg_select() {
        assert_eq!(
            lint("fn f() {\n    let _ = cfg!(not(feature = \"foo\"));\n}"),
            vec!["2: non_additive_feature"]
        );
        assert_eq!(
            lint(
                "fn f() {\n    cfg_select! {\n        not(feature = \"a\") => {},\n        _ => {},\n    }\n}"
            ),
            vec!["3: non_additive_feature"]
        );
        assert_eq!(
            lint(
                "fn f() {\n    cfg_select! {\n        feature = \"a\" => {},\n        _ => {},\n    }\n}"
            ),
            Vec::<String>::new()
        );
    }
}
