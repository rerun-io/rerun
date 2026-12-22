use ra_ap_syntax::{
    AstNode as _, Edition, SyntaxNode, TextRange,
    ast::{self, HasAttrs as _, HasName as _, HasVisibility as _},
};

use super::{Rule, macro_invocations, path_text, test_ranges};
use crate::{diagnostic::Diagnostic, format_args::macro_args, source::SourceFile};

pub const RULE: Rule = Rule {
    name: "unread_error_enum",
    check,
    check_markdown: false,
    check_tests: false,
};

fn check(file: &SourceFile, diagnostics: &mut Vec<Diagnostic>) {
    let mut candidates = file
        .syntax()
        .descendants()
        .filter_map(ast::Enum::cast)
        .filter(|item| item.visibility().is_none() && derives_error(item))
        .peekable();
    if candidates.peek().is_none() {
        return;
    }

    let tests = test_ranges(file);
    let is_production = |range: TextRange| !tests.iter().any(|test| test.contains_range(range));
    let mut patterns: Vec<_> = file
        .syntax()
        .descendants()
        .filter_map(ast::Pat::cast)
        .filter(|pat| is_production(pat.syntax().text_range()))
        .map(|pat| (pat.clone(), pat.syntax().clone()))
        .collect();
    for call in macro_invocations(file) {
        if call.qualified_name.rsplit("::").next() != Some("matches")
            || !is_production(call.token_tree.syntax().text_range())
        {
            continue;
        }
        let args = macro_args(&call.token_tree);
        let Some(arg) = args.get(1) else { continue };
        let (Some(first), Some(last)) = (arg.first(), arg.last()) else {
            continue;
        };
        let arm = &file.text[first.text_range().cover(last.text_range())];
        let expr = ast::Expr::parse(&format!("match x {{ {arm} => () }}"), Edition::CURRENT).tree();
        patterns.extend(
            expr.syntax()
                .descendants()
                .filter_map(ast::Pat::cast)
                .map(|pat| (pat, call.token_tree.syntax().clone())),
        );
    }

    for item in candidates {
        let (Some(name), Some(variants)) = (item.name(), item.variant_list()) else {
            continue;
        };
        let variants: Vec<_> = variants.variants().filter_map(|v| v.name()).collect();
        if !patterns
            .iter()
            .any(|(pat, context)| reads_variant(pat, context, name.text().as_str(), &variants))
        {
            diagnostics.push(Diagnostic::new(
                RULE.name,
                name.syntax().text_range().start(),
                format!("No production pattern handles a variant of `{name}` in this file. Consider the project's shared error type."),
            ));
        }
    }
}

fn derives_error(item: &ast::Enum) -> bool {
    item.attrs()
        .filter_map(|attr| attr.as_simple_call())
        .any(|(name, args)| {
            name == "derive"
                && macro_args(&args).iter().any(|arg| {
                    let path: String = arg.iter().map(ToString::to_string).collect();
                    match path.trim_start_matches("::") {
                        "thiserror::Error" => true,
                        "Error" => item.variant_list().is_some_and(|list| {
                            list.variants().any(|v| {
                                v.attrs()
                                    .any(|a| a.simple_name().as_deref() == Some("error"))
                            })
                        }),
                        _ => false,
                    }
                })
        })
}

fn reads_variant(pat: &ast::Pat, context: &SyntaxNode, name: &str, variants: &[ast::Name]) -> bool {
    let path = match pat {
        ast::Pat::PathPat(pat) => pat.path(),
        ast::Pat::RecordPat(pat) => pat.path(),
        ast::Pat::TupleStructPat(pat) => pat.path(),
        ast::Pat::IdentPat(pat) => {
            return pat
                .name()
                .is_some_and(|n| variants.iter().any(|v| v.text() == n.text()));
        }
        _ => return false,
    };
    let Some(path) = path else { return false };
    if !last_name(&path).is_some_and(|n| variants.iter().any(|v| v.text() == n.text())) {
        return false;
    }
    let Some(owner) = path.qualifier() else {
        return true;
    };
    if path_text(&owner) != "Self" {
        return last_name(&owner).is_some_and(|n| n.text() == name);
    }
    let Some(ast::Type::PathType(ty)) = context
        .ancestors()
        .find_map(ast::Impl::cast)
        .and_then(|item| item.self_ty())
    else {
        return false;
    };
    ty.path()
        .and_then(|p| last_name(&p))
        .is_some_and(|n| n.text() == name)
}

fn last_name(path: &ast::Path) -> Option<ast::NameRef> {
    path.segment()?.name_ref()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lint(src: &str) -> Vec<Diagnostic> {
        let file = SourceFile::parse("src/lib.rs".into(), src.to_owned());
        crate::rules::check_file(&file, &[&RULE])
    }

    #[test]
    fn ignores_test_only_reads() {
        let src = r#"
            #[derive(Debug, thiserror::Error)]
            enum Failure { #[error("bad")] Bad }
            fn f() -> Result<(), Failure> { Err(Failure::Bad) }
            fn handle(err: Failure) { match err { #[cfg(test)] Failure::Bad => (), _ => () } }
            #[cfg(test)] mod tests {
                fn f(err: Failure) { if let Failure::Bad = err {} }
                #[test] fn g() { assert!(matches!(f(), Err(Failure::Bad))); }
            }
        "#;
        assert_eq!(lint(src).len(), 1);
    }

    #[test]
    fn production_patterns() {
        let item = r#"#[derive(Debug, Error)] enum Failure { #[error("bad")] Bad(u8) }"#;
        for usage in [
            "fn f(err: Failure) { if let Failure::Bad(_) = err {} }",
            "impl Failure { fn f(&self) -> bool { matches!(self, Self::Bad(1)) } }",
            "fn f(err: Failure) { use Failure::Bad; match err { Bad(_) => () } }",
        ] {
            assert!(lint(&format!("{item}\n{usage}")).is_empty());
        }
        assert_eq!(
            lint(&format!(
                "{item}\nfn f(other: Other) {{ if let Other::Bad(_) = other {{}} }}"
            ))
            .len(),
            1
        );
    }

    #[test]
    fn excludes_public_non_error_and_test_enums() {
        assert!(lint("#[derive(thiserror::Error)] pub(crate) enum A {}\nenum B {}\n#[cfg(test)] #[derive(thiserror::Error)] enum C {}").is_empty());
    }
}
